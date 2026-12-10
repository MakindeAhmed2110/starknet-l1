//! The HTTP service that answers the mining port's calls (design §6.8), behind
//! [`crate::mining_http_layer`], which admits the caller. It reads one call from a request's
//! body ([`crate::mining_call`]), hands it to the port's [`MiningCalls`] and writes the
//! answer.
//!
//! It bounds what callers cost: a body longer than the limit is answered 413 before it is
//! read whole, one that has not arrived whole within the time limit closes its connection
//! unanswered, and the calls of a connection beyond those open at once are answered 429.
//! A connection carries one call at a time, so that bounds the calls answered at once too.

use core::future::Future;
use core::pin::Pin;
use core::task::{Context, Poll};
use core::time::Duration;
use std::sync::Arc;

use http::header::CONTENT_TYPE;
use http::{HeaderValue, StatusCode};
use http_body_util::{BodyExt, Full, LengthLimitError, Limited};
use jsonrpsee::core::BoxError;
use jsonrpsee::server::{HttpBody, HttpRequest, HttpResponse};
use serde_json::Value;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tower::{Layer, Service};

use crate::mining_call::{CallError, METHOD_NOT_FOUND, answer, read_call};
use crate::mining_counters::{MiningCounters, RequestRefusal};

/// The future of a call's outcome.
pub type CallFuture<'a> = Pin<Box<dyn Future<Output = Result<Value, CallError>> + Send + 'a>>;

/// What answers the calls of a mining port.
pub trait MiningCalls: Send + Sync + 'static {
    /// The result of the call of `method` with the positional `params`, or its error.
    fn call<'a>(&'a self, method: &'a str, params: Vec<Value>) -> CallFuture<'a>;
}

/// A port with no method: every call is answered [`METHOD_NOT_FOUND`].
pub struct NoMiningCalls;

impl MiningCalls for NoMiningCalls {
    fn call<'a>(&'a self, _method: &'a str, _params: Vec<Value>) -> CallFuture<'a> {
        Box::pin(async { Err(method_not_found()) })
    }
}

/// The error of a method the port does not serve, in Bitcoin Core's words.
pub fn method_not_found() -> CallError {
    CallError::new(METHOD_NOT_FOUND, "Method not found")
}

/// The layer that makes the [`MiningCallService`] of each connection; what it is put in
/// front of is never reached.
#[derive(Clone)]
pub struct MiningCallLayer {
    calls: Arc<dyn MiningCalls>,
    connection_slots: Arc<Semaphore>,
    max_request_bytes: usize,
    request_timeout: Duration,
    counters: Arc<MiningCounters>,
}

impl MiningCallLayer {
    /// A layer that answers with `calls` on at most `max_connections` connections at a time,
    /// and reads bodies of `max_request_bytes` bytes at most, each within `request_timeout` of its request's
    /// head. It counts the requests it refuses in `counters`.
    pub fn new(
        calls: Arc<dyn MiningCalls>,
        max_connections: usize,
        max_request_bytes: usize,
        request_timeout: Duration,
        counters: Arc<MiningCounters>,
    ) -> Self {
        Self {
            calls,
            connection_slots: Arc::new(Semaphore::new(max_connections)),
            max_request_bytes,
            request_timeout,
            counters,
        }
    }
}

impl<S> Layer<S> for MiningCallLayer {
    type Service = MiningCallService;

    /// The service of one connection: the server makes one for each it accepts, and drops
    /// it with the connection. A closed semaphore is not a case: nothing closes it.
    fn layer(&self, _inner: S) -> Self::Service {
        let connection_slot = Arc::clone(&self.connection_slots)
            .try_acquire_owned()
            .ok()
            .map(Arc::new);
        MiningCallService {
            layer: self.clone(),
            connection_slot,
        }
    }
}

/// The HTTP service of the mining calls on one connection: see the module's documentation.
#[derive(Clone)]
pub struct MiningCallService {
    layer: MiningCallLayer,
    /// Held while the connection is open; `None` for a connection beyond the cap, whose
    /// calls are all answered 429.
    connection_slot: Option<Arc<OwnedSemaphorePermit>>,
}

fn response(status: StatusCode, body: Vec<u8>) -> HttpResponse {
    let is_empty = body.is_empty();
    let mut response = HttpResponse::new(HttpBody::new(Full::from(body)));
    *response.status_mut() = status;
    if !is_empty {
        response
            .headers_mut()
            .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    }
    response
}

impl Service<HttpRequest> for MiningCallService {
    type Response = HttpResponse;
    type Error = BoxError;
    type Future = Pin<Box<dyn Future<Output = Result<HttpResponse, BoxError>> + Send + 'static>>;

    fn poll_ready(&mut self, _context: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, request: HttpRequest) -> Self::Future {
        let MiningCallLayer {
            calls,
            max_request_bytes,
            request_timeout,
            counters,
            ..
        } = self.layer.clone();
        let has_connection_slot = self.connection_slot.is_some();
        Box::pin(async move {
            if !has_connection_slot {
                counters.count_refusal(RequestRefusal::OverCapacity);
                return Ok(response(StatusCode::TOO_MANY_REQUESTS, Vec::new()));
            }
            let body = Limited::new(request.into_body(), max_request_bytes).collect();
            let Ok(body) = tokio::time::timeout(request_timeout, body).await else {
                // An error closes the connection without an answer, as the server does
                // for a head that takes as long.
                counters.count_refusal(RequestRefusal::TimedOut);
                return Err(BoxError::from("the request's body did not arrive in time"));
            };
            let body = match body {
                Ok(body) => body.to_bytes(),
                Err(error) if error.is::<LengthLimitError>() => {
                    counters.count_refusal(RequestRefusal::TooLarge);
                    return Ok(response(StatusCode::PAYLOAD_TOO_LARGE, Vec::new()));
                }
                // The caller stopped sending, or sent what is not HTTP.
                Err(_) => {
                    counters.count_refusal(RequestRefusal::Malformed);
                    return Ok(response(StatusCode::BAD_REQUEST, Vec::new()));
                }
            };
            let (id, is_json_rpc_2, outcome) = match read_call(&body) {
                Ok(call) => (
                    call.id,
                    call.is_json_rpc_2,
                    calls.call(&call.method, call.params).await,
                ),
                Err(not_a_call) => {
                    counters.count_refusal(RequestRefusal::Malformed);
                    (
                        not_a_call.id,
                        // A request that is no call is answered as a legacy one.
                        false,
                        Err(not_a_call.error),
                    )
                }
            };
            let (status, body) = answer(id, is_json_rpc_2, outcome);
            let status = StatusCode::from_u16(status)
                .expect("an answer's status is one of 200, 400, 404 and 500");
            Ok(response(status, body))
        })
    }
}

#[cfg(test)]
#[path = "mining_call_service_test.rs"]
mod mining_call_service_test;
