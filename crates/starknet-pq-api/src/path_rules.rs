//! Which methods each JSON-RPC path serves. The HTTP layer ([`crate::http_layer`]) tags every
//! request it passes on with its [`RpcPath`], and [`PathRules`] answers a call on the wrong one
//! with an error, before it reaches its method:
//!
//! - `POST /v0/submit` takes one `spq_submitTransaction` call and nothing else: no other method
//!   and no batch, not even a batch of one.
//! - `POST /v0` takes every other method, alone or in a batch, and refuses
//!   `spq_submitTransaction`.
//!
//! A submission costs a signature check, and the reads cost a turn of the node's service loop.
//! With submissions on a path of their own, where one request is one submission, a load balancer
//! in front of the node can limit them per client apart from the reads.

use std::future::Future;

use jsonrpsee::MethodResponse;
use jsonrpsee::core::middleware::{Batch, BatchEntry, BatchEntryErr, Notification, RpcServiceT};
use jsonrpsee::types::{ErrorObjectOwned, Request};
use tower::Layer;

use crate::api_error::ApiError;
use crate::rpc_methods::SUBMIT_TRANSACTION;

/// The path of every JSON-RPC method but the submission. Its number is the API's major version.
pub(crate) const RPC_PATH: &str = "/v0";
/// The path of `spq_submitTransaction`, one call per request.
pub(crate) const SUBMIT_PATH: &str = "/v0/submit";

/// The JSON-RPC path a request came on, which the HTTP layer puts in its extensions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RpcPath {
    /// `POST /v0`, every method but the submission.
    Methods,
    /// `POST /v0/submit`, `spq_submitTransaction` alone.
    Submit,
}

impl RpcPath {
    /// The path, as a client writes it.
    pub const fn path(self) -> &'static str {
        match self {
            Self::Methods => RPC_PATH,
            Self::Submit => SUBMIT_PATH,
        }
    }

    /// The path that serves `method`.
    fn serving(method: &str) -> Self {
        if method == SUBMIT_TRANSACTION {
            Self::Submit
        } else {
            Self::Methods
        }
    }
}

/// The layer that puts [`PathRules`] in front of the methods.
#[derive(Clone, Copy, Debug, Default)]
pub struct PathRulesLayer;

impl<S> Layer<S> for PathRulesLayer {
    type Service = PathRules<S>;

    fn layer(&self, inner: S) -> Self::Service {
        PathRules { inner }
    }
}

/// The JSON-RPC service of the methods behind the rules of the module's documentation.
#[derive(Clone, Debug)]
pub struct PathRules<S> {
    inner: S,
}

impl<S> RpcServiceT for PathRules<S>
where
    S: RpcServiceT<
            MethodResponse = MethodResponse,
            BatchResponse = MethodResponse,
            NotificationResponse = MethodResponse,
        > + Send
        + Sync
        + Clone
        + 'static,
{
    type MethodResponse = MethodResponse;
    type NotificationResponse = MethodResponse;
    type BatchResponse = MethodResponse;

    fn call<'a>(&self, request: Request<'a>) -> impl Future<Output = MethodResponse> + Send + 'a {
        let refusal = call_refusal(&request);
        let inner = self.inner.clone();
        async move {
            match refusal {
                Some(error) => MethodResponse::error(request.id, error),
                None => inner.call(request).await,
            }
        }
    }

    fn batch<'a>(&self, mut batch: Batch<'a>) -> impl Future<Output = MethodResponse> + Send + 'a {
        for entry in batch.iter_mut() {
            let Ok(BatchEntry::Call(request)) = entry else {
                continue;
            };
            let refusal = match path_of(request) {
                Ok(RpcPath::Submit) => Some(ApiError::SubmissionBatch.into()),
                Ok(RpcPath::Methods) => call_refusal(request),
                Err(error) => Some(error),
            };
            if let Some(error) = refusal {
                *entry = Err(BatchEntryErr::new(request.id.clone(), error));
            }
        }
        let inner = self.inner.clone();
        async move { inner.batch(batch).await }
    }

    fn notification<'a>(
        &self,
        notification: Notification<'a>,
    ) -> impl Future<Output = MethodResponse> + Send + 'a {
        // A notification is never answered, and runs no method.
        let inner = self.inner.clone();
        async move { inner.notification(notification).await }
    }
}

/// The error for a single call of `request` on its path, or `None` when that path serves it.
fn call_refusal(request: &Request<'_>) -> Option<ErrorObjectOwned> {
    let came_on = match path_of(request) {
        Ok(path) => path,
        Err(error) => return Some(error),
    };
    let serving = RpcPath::serving(request.method_name());
    (came_on != serving).then(|| {
        ApiError::WrongPath {
            path: serving.path(),
        }
        .into()
    })
}

/// The path the HTTP layer tagged `request` with. It tags every request it passes on, so a
/// request without one is a broken invariant.
fn path_of(request: &Request<'_>) -> Result<RpcPath, ErrorObjectOwned> {
    request
        .extensions()
        .get::<RpcPath>()
        .copied()
        .ok_or_else(|| {
            ApiError::Internal {
                reason: "a JSON-RPC request reached the methods without the path the HTTP layer \
                         tags it with"
                    .to_owned(),
            }
            .into()
        })
}

#[cfg(test)]
#[path = "path_rules_test.rs"]
mod path_rules_test;
