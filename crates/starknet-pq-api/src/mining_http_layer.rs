//! What stands in front of the mining calls on their port (design §6.8): the path, the HTTP
//! method and HTTP basic authentication, as Bitcoin Core's RPC port has them.
//!
//! - `POST /`: JSON-RPC, passed on once the caller is authenticated.
//! - Another path is 404, another method 405.
//! - A caller that presents no credential, or a wrong one, is answered 401 with a
//!   `WWW-Authenticate` header and no body. One that presented a wrong credential waits
//!   [`WRONG_CREDENTIAL_DELAY`] for that answer. The wait delays each guess and bounds none
//!   made in parallel: the port belongs where only the pool's own machines reach it.
//!
//! There are no CORS headers: the port takes credentials, so no web page calls it. The
//! `Authorization` header goes no further than this layer: the service behind it
//! gets the request without it, so that nothing there can log a credential.

use core::future::Future;
use core::pin::Pin;
use core::task::{Context, Poll};
use core::time::Duration;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use http::header::{ALLOW, AUTHORIZATION, WWW_AUTHENTICATE};
use http::{HeaderValue, Method, StatusCode};
use jsonrpsee::core::BoxError;
use jsonrpsee::server::{HttpBody, HttpRequest, HttpResponse};
use tower::{Layer, Service};
use zeroize::Zeroizing;

use crate::mining_counters::{MiningCounters, RequestRefusal};
use crate::mining_credential::{MAX_USER_COLON_PASSWORD_BYTES, MiningAuth};

/// The path of the mining calls: the root, where pool software sends them.
pub const MINING_RPC_PATH: &str = "/";
/// The challenge of a 401, with Bitcoin Core's realm.
pub const BASIC_CHALLENGE: &str = "Basic realm=\"jsonrpc\"";
/// How long a caller that presented a wrong credential waits for its 401.
pub const WRONG_CREDENTIAL_DELAY: Duration = Duration::from_millis(250);
/// The prefix of an `Authorization` header that carries HTTP basic authentication.
const BASIC_PREFIX: &[u8] = b"Basic ";
/// The longest `Authorization` header that is read, in bytes, prefix included: a longer one is
/// refused before anything of it is decoded or hashed. It holds every credential that can be
/// configured ([`MAX_USER_COLON_PASSWORD_BYTES`]).
pub const MAX_AUTHORIZATION_HEADER_BYTES: usize = 4_096;
// Base64 writes four bytes for every three, the last group padded.
const _: () = assert!(
    BASIC_PREFIX.len() + MAX_USER_COLON_PASSWORD_BYTES.div_ceil(3) * 4
        <= MAX_AUTHORIZATION_HEADER_BYTES
);

/// What a request's `Authorization` header presents. It may hold a password, so it is
/// formatted in tests alone and its bytes are wiped when it is dropped.
#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
enum Presented {
    /// There is no such header.
    Nothing,
    /// The header is not HTTP basic authentication, its base64 does not decode, or it is
    /// longer than [`MAX_AUTHORIZATION_HEADER_BYTES`].
    Unreadable,
    /// The decoded bytes: `user:password`, if the caller is honest.
    UserColonPassword(Zeroizing<Vec<u8>>),
}

/// Whether a request is served, and if not, whether its caller waits for the refusal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    Authorized,
    /// No credential was presented.
    Unauthorized,
    /// A credential was presented and is not one of `auth`'s.
    WrongCredential,
}

/// The layer that puts [`MiningHttp`] in front of the service that answers the calls.
#[derive(Clone)]
pub struct MiningHttpLayer {
    auth: Arc<MiningAuth>,
    counters: Arc<MiningCounters>,
}

impl MiningHttpLayer {
    /// A layer that serves the callers `auth` admits, and counts those it refuses in
    /// `counters`.
    pub fn new(auth: MiningAuth, counters: Arc<MiningCounters>) -> Self {
        Self {
            auth: Arc::new(auth),
            counters,
        }
    }
}

impl<S> Layer<S> for MiningHttpLayer {
    type Service = MiningHttp<S>;

    fn layer(&self, inner: S) -> Self::Service {
        MiningHttp {
            inner,
            auth: Arc::clone(&self.auth),
            counters: Arc::clone(&self.counters),
        }
    }
}

/// The HTTP service of the mining port: see the module's documentation.
#[derive(Clone)]
pub struct MiningHttp<S> {
    inner: S,
    auth: Arc<MiningAuth>,
    counters: Arc<MiningCounters>,
}

impl<S> Service<HttpRequest> for MiningHttp<S>
where
    S: Service<HttpRequest, Response = HttpResponse, Error = BoxError>,
    S::Future: Send + 'static,
{
    type Response = HttpResponse;
    type Error = BoxError;
    type Future = Pin<Box<dyn Future<Output = Result<HttpResponse, BoxError>> + Send + 'static>>;

    fn poll_ready(&mut self, context: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(context)
    }

    fn call(&mut self, mut request: HttpRequest) -> Self::Future {
        if request.uri().path() != MINING_RPC_PATH {
            self.counters.count_refusal(RequestRefusal::Malformed);
            return Box::pin(async move { Ok(empty_response(StatusCode::NOT_FOUND)) });
        }
        if request.method() != Method::POST {
            self.counters.count_refusal(RequestRefusal::Malformed);
            return Box::pin(async move { Ok(method_not_allowed()) });
        }
        match verdict(&self.auth, request.headers().get(AUTHORIZATION)) {
            Verdict::Authorized => {
                // Every `Authorization` header, not the first alone.
                request.headers_mut().remove(AUTHORIZATION);
                Box::pin(self.inner.call(request))
            }
            Verdict::Unauthorized => {
                self.counters.count_refusal(RequestRefusal::Authentication);
                Box::pin(async move { Ok(unauthorized()) })
            }
            Verdict::WrongCredential => {
                self.counters.count_refusal(RequestRefusal::Authentication);
                Box::pin(async move {
                    tokio::time::sleep(WRONG_CREDENTIAL_DELAY).await;
                    Ok(unauthorized())
                })
            }
        }
    }
}

fn verdict(auth: &MiningAuth, authorization: Option<&HeaderValue>) -> Verdict {
    let MiningAuth::Required(credentials) = auth else {
        return Verdict::Authorized;
    };
    match presented(authorization) {
        Presented::Nothing => Verdict::Unauthorized,
        Presented::Unreadable => Verdict::WrongCredential,
        Presented::UserColonPassword(user_colon_password) => {
            if credentials.accept(&user_colon_password) {
                Verdict::Authorized
            } else {
                Verdict::WrongCredential
            }
        }
    }
}

/// What `authorization`, a request's `Authorization` header, presents.
fn presented(authorization: Option<&HeaderValue>) -> Presented {
    let Some(authorization) = authorization else {
        return Presented::Nothing;
    };
    if authorization.len() > MAX_AUTHORIZATION_HEADER_BYTES {
        return Presented::Unreadable;
    }
    let Some(encoded) = authorization.as_bytes().strip_prefix(BASIC_PREFIX) else {
        return Presented::Unreadable;
    };
    STANDARD
        .decode(encoded.trim_ascii())
        .map_or(Presented::Unreadable, |user_colon_password| {
            Presented::UserColonPassword(Zeroizing::new(user_colon_password))
        })
}

fn empty_response(status: StatusCode) -> HttpResponse {
    let mut response = HttpResponse::new(HttpBody::empty());
    *response.status_mut() = status;
    response
}

fn unauthorized() -> HttpResponse {
    let mut response = empty_response(StatusCode::UNAUTHORIZED);
    response
        .headers_mut()
        .insert(WWW_AUTHENTICATE, HeaderValue::from_static(BASIC_CHALLENGE));
    response
}

fn method_not_allowed() -> HttpResponse {
    let mut response = empty_response(StatusCode::METHOD_NOT_ALLOWED);
    response
        .headers_mut()
        .insert(ALLOW, HeaderValue::from_static("POST"));
    response
}

#[cfg(test)]
#[path = "mining_http_layer_test.rs"]
mod mining_http_layer_test;
