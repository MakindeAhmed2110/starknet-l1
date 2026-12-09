use serde_json::json;

use super::*;

#[tokio::test]
async fn a_port_with_no_method_answers_method_not_found() {
    assert_eq!(
        NoMiningCalls
            .call("createauxblock", vec![json!("aa")])
            .await,
        Err(CallError::new(-32_601, "Method not found"))
    );
}

#[test]
fn an_answer_with_a_body_is_json_and_one_without_says_nothing_of_it() {
    let with_body = response(StatusCode::OK, b"{}".to_vec());
    assert_eq!(with_body.status(), StatusCode::OK);
    assert_eq!(
        with_body
            .headers()
            .get(CONTENT_TYPE)
            .map(HeaderValue::as_bytes),
        Some(&b"application/json"[..])
    );
    let without_body = response(StatusCode::PAYLOAD_TOO_LARGE, Vec::new());
    assert_eq!(without_body.status(), StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(without_body.headers().get(CONTENT_TYPE), None);
}

/// Calls that answer once the test lets them, and say when one has started.
#[derive(Default)]
struct WaitingCalls {
    started: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

impl MiningCalls for WaitingCalls {
    fn call<'a>(&'a self, _method: &'a str, _params: Vec<Value>) -> CallFuture<'a> {
        Box::pin(async move {
            self.started.notify_one();
            self.release.notified().await;
            Ok(Value::Bool(true))
        })
    }
}

fn request() -> HttpRequest {
    HttpRequest::new(HttpBody::from(r#"{"id":1,"method":"wait"}"#.to_string()))
}

async fn status_of(service: &mut MiningCallService) -> StatusCode {
    service.call(request()).await.unwrap().status()
}

#[tokio::test]
async fn a_connection_beyond_the_cap_is_answered_429_until_one_closes() {
    let layer = MiningCallLayer::new(Arc::new(NoMiningCalls), 2, 1_024);
    let mut first = layer.layer(());
    let mut second = layer.layer(());
    let mut third = layer.layer(());
    // The two within the cap are answered by the calls, which have no method.
    assert_eq!(status_of(&mut first).await, StatusCode::NOT_FOUND);
    assert_eq!(status_of(&mut second).await, StatusCode::NOT_FOUND);
    // The third has no slot, whatever it sends and however often.
    assert_eq!(status_of(&mut third).await, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(status_of(&mut third).await, StatusCode::TOO_MANY_REQUESTS);
    // A copy of a connection's service is the same connection: dropping one frees nothing.
    let first_again = first.clone();
    drop(first);
    assert_eq!(
        status_of(&mut layer.layer(())).await,
        StatusCode::TOO_MANY_REQUESTS
    );
    // Once the first connection is gone, a new one is served.
    drop(first_again);
    assert_eq!(status_of(&mut layer.layer(())).await, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_call_beyond_those_answered_at_once_is_answered_429() {
    let calls = Arc::new(WaitingCalls::default());
    let layer = MiningCallLayer::new(Arc::clone(&calls) as Arc<dyn MiningCalls>, 1, 1_024);
    // One connection that carries two calls at once, as HTTP/2 allows.
    let mut service = layer.layer(());
    let first = tokio::spawn(service.call(request()));
    calls.started.notified().await;
    assert_eq!(status_of(&mut service).await, StatusCode::TOO_MANY_REQUESTS);
    // The first is answered, and its slot is free again.
    calls.release.notify_one();
    assert_eq!(first.await.unwrap().unwrap().status(), StatusCode::OK);
    calls.release.notify_one();
    assert_eq!(status_of(&mut service).await, StatusCode::OK);
}
