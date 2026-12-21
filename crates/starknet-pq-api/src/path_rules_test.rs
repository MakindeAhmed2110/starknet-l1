use jsonrpsee::types::Id;

use super::*;
use crate::rpc_methods::{GET_ACCOUNT, GET_BLOCK, GET_HEAD, GET_NETWORK, GET_TRANSACTION_STATUS};

/// A call of `method` that came on `path`, or untagged with `None`.
fn request(method: &'static str, path: Option<RpcPath>) -> Request<'static> {
    let mut request = Request::borrowed(method, None, Id::Number(1));
    if let Some(path) = path {
        request.extensions_mut().insert(path);
    }
    request
}

fn wrong_path(path: &'static str) -> Option<ErrorObjectOwned> {
    Some(ApiError::WrongPath { path }.into())
}

#[test]
fn the_submission_is_served_on_its_own_path_and_nowhere_else() {
    assert_eq!(
        call_refusal(&request(SUBMIT_TRANSACTION, Some(RpcPath::Submit))),
        None
    );
    assert_eq!(
        call_refusal(&request(SUBMIT_TRANSACTION, Some(RpcPath::Methods))),
        wrong_path(SUBMIT_PATH)
    );
}

#[test]
fn every_other_method_is_served_on_the_methods_path_and_not_the_submission_path() {
    for method in [
        GET_NETWORK,
        GET_HEAD,
        GET_ACCOUNT,
        GET_TRANSACTION_STATUS,
        GET_BLOCK,
        "no_such_method",
    ] {
        assert_eq!(
            call_refusal(&request(method, Some(RpcPath::Methods))),
            None,
            "{method}"
        );
        assert_eq!(
            call_refusal(&request(method, Some(RpcPath::Submit))),
            wrong_path(RPC_PATH),
            "{method}"
        );
    }
}

#[test]
fn a_call_without_the_path_the_http_layer_tags_is_an_internal_error() {
    let refusal = call_refusal(&request(GET_HEAD, None)).unwrap();
    assert_eq!(refusal.code(), -32603);
}

#[test]
fn each_path_is_written_as_a_client_sends_it() {
    assert_eq!(RpcPath::Methods.path(), "/v0");
    assert_eq!(RpcPath::Submit.path(), "/v0/submit");
}
