//! One call on the mining port and its answer (design §6.8), read and written as pool
//! software does: JSON-RPC as Bitcoin Core's port takes it, not JSON-RPC 2.0 alone.
//!
//! A request is one JSON object with a `method`, positional `params` (an array; absent or
//! `null` for none) and an `id` of any JSON type (absent for `null`). Its `jsonrpc` member
//! may be `"2.0"`, `"1.0"`, anything else or absent: pool software sends each. An answer
//! always has the three members `result`, `error` and `id`, one of the first two `null`,
//! and `"jsonrpc":"2.0"` beside them to a call that says it is JSON-RPC 2.0.
//!
//! An answer's HTTP status is Bitcoin Core's: 200 for a result; for an error 404 when the
//! method is not found, 400 when the request is invalid and 500 otherwise, but 200 for the
//! error of a call that says it is JSON-RPC 2.0. A request that is no call gets the status
//! of its error, 400 or 500, whatever its `jsonrpc` member says, as in Bitcoin Core.
//!
//! Where this departs from Bitcoin Core: a batch, which is a JSON array, is refused; a call
//! without an `id` is answered like any other, with `id` `null`, not left unanswered; of a
//! member written twice the last counts; an `id` that is a number beyond 64 bits comes
//! back as the nearest double; and a body with a number too large for a double, or nested
//! 128 deep or deeper, is not read as JSON (a number too small for one is read as zero).

use serde_json::{Map, Value, json};

/// The request is not JSON, is JSON that is neither an object nor an array, or is JSON the
/// reader does not take: with a number too large for a double, or nested 128 deep or deeper.
pub const PARSE_ERROR: i32 = -32_700;
/// The request is a JSON object that is no call, or a batch.
pub const INVALID_REQUEST: i32 = -32_600;
/// The method is not one the port serves.
pub const METHOD_NOT_FOUND: i32 = -32_601;

/// An error a call is answered with: Bitcoin Core's code and a message for a person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallError {
    pub code: i32,
    pub message: String,
}

impl CallError {
    pub fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

/// A call as it was read.
#[derive(Clone, Debug, PartialEq)]
pub struct MiningCall {
    pub method: String,
    /// The positional parameters; empty when the request has none.
    pub params: Vec<Value>,
    /// The request's `id`, to answer with; `null` when it has none.
    pub id: Value,
    /// Whether the request's `jsonrpc` member is `"2.0"`.
    pub is_json_rpc_2: bool,
}

/// A request that is not a call, with what is known of it for the answer.
#[derive(Clone, Debug, PartialEq)]
pub struct NotACall {
    pub error: CallError,
    /// The request's `id` if it could be read, else `null`.
    pub id: Value,
}

/// Reads `body`, the body of a request, as one call.
///
/// # Errors
///
/// [`PARSE_ERROR`] for a body that is not JSON, or is JSON that is neither an object nor an
/// array, as Bitcoin Core answers one; and, as this reader's own refusals, for a body that
/// holds a number too large for a double or is nested 128 deep or deeper.
/// [`INVALID_REQUEST`] for a batch, and for an object
/// that has no `method` or one that is not a string, or has `params` that are neither an
/// array nor `null`.
pub fn read_call(body: &[u8]) -> Result<MiningCall, NotACall> {
    let not_a_call = |code, message: &str, id: Value| NotACall {
        error: CallError::new(code, message),
        id,
    };
    let request: Value = serde_json::from_slice(body)
        .map_err(|_| not_a_call(PARSE_ERROR, "the request is not JSON", Value::Null))?;
    let mut request: Map<String, Value> = match request {
        Value::Object(request) => request,
        Value::Array(_) => {
            return Err(not_a_call(
                INVALID_REQUEST,
                "batches are not served: send one call in a request",
                Value::Null,
            ));
        }
        _ => {
            return Err(not_a_call(
                PARSE_ERROR,
                "the request is not a JSON object",
                Value::Null,
            ));
        }
    };
    let id = request.remove("id").unwrap_or(Value::Null);
    let is_json_rpc_2 = request.get("jsonrpc").and_then(Value::as_str) == Some("2.0");
    let method = match request.remove("method") {
        Some(Value::String(method)) => method,
        Some(_) => {
            return Err(not_a_call(
                INVALID_REQUEST,
                "the method is not a string",
                id,
            ));
        }
        None => {
            return Err(not_a_call(INVALID_REQUEST, "the request has no method", id));
        }
    };
    let params = match request.remove("params") {
        Some(Value::Array(params)) => params,
        Some(Value::Null) | None => Vec::new(),
        Some(_) => {
            return Err(not_a_call(
                INVALID_REQUEST,
                "the parameters are not an array: they are given by position",
                id,
            ));
        }
    };
    Ok(MiningCall {
        method,
        params,
        id,
        is_json_rpc_2,
    })
}

/// The HTTP status and the body of the answer to the request of `id`: `outcome` as its
/// `result`, or as its `error`. `is_json_rpc_2` is whether it is a call that says it is
/// JSON-RPC 2.0, which is answered 200 whatever the outcome, with the member that says so;
/// it is `false` for a request that is no call.
pub fn answer(id: Value, is_json_rpc_2: bool, outcome: Result<Value, CallError>) -> (u16, Vec<u8>) {
    let (status, result, error) = match outcome {
        Ok(result) => (200, result, Value::Null),
        Err(error) => {
            let status = match error.code {
                _ if is_json_rpc_2 => 200,
                METHOD_NOT_FOUND => 404,
                INVALID_REQUEST => 400,
                _ => 500,
            };
            (
                status,
                Value::Null,
                json!({ "code": error.code, "message": error.message }),
            )
        }
    };
    let mut body = json!({ "result": result, "error": error, "id": id });
    if is_json_rpc_2 {
        body["jsonrpc"] = json!("2.0");
    }
    (status, body.to_string().into_bytes())
}

#[cfg(test)]
#[path = "mining_call_test.rs"]
mod mining_call_test;
