use hyper::body::{Body, Bytes, Frame};
use serde_json::json;
use tokio::time::Instant;

use super::*;
use crate::mining_server::REQUEST_TIMEOUT;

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

fn request() -> HttpRequest {
    HttpRequest::new(HttpBody::from(r#"{"id":1,"method":"wait"}"#.to_string()))
}

async fn status_of(service: &mut MiningCallService) -> StatusCode {
    service.call(request()).await.unwrap().status()
}

#[tokio::test]
async fn a_connection_beyond_the_cap_is_answered_429_until_one_closes() {
    let layer = MiningCallLayer::new(Arc::new(NoMiningCalls), 2, 1_024, REQUEST_TIMEOUT);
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

/// A request body whose bytes arrive `delay` after it is first read.
struct LateBody {
    arrival: Pin<Box<tokio::time::Sleep>>,
    bytes: Option<Bytes>,
}

impl LateBody {
    fn after(delay: Duration) -> HttpBody {
        HttpBody::new(Self {
            arrival: Box::pin(tokio::time::sleep(delay)),
            bytes: Some(Bytes::from_static(br#"{"id":1,"method":"none"}"#)),
        })
    }
}

impl Body for LateBody {
    type Data = Bytes;
    type Error = BoxError;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, BoxError>>> {
        if self.arrival.as_mut().poll(context).is_pending() {
            return Poll::Pending;
        }
        Poll::Ready(self.bytes.take().map(|bytes| Ok(Frame::data(bytes))))
    }
}

#[tokio::test(start_paused = true)]
async fn a_body_that_arrives_within_the_time_limit_is_read_and_a_later_one_is_an_error() {
    let layer = MiningCallLayer::new(Arc::new(NoMiningCalls), 2, 1_024, REQUEST_TIMEOUT);
    let mut service = layer.layer(());
    let last_millisecond = REQUEST_TIMEOUT - Duration::from_millis(1);

    let started = Instant::now();
    let in_time = service
        .call(HttpRequest::new(LateBody::after(last_millisecond)))
        .await
        .unwrap();
    assert_eq!(in_time.status(), StatusCode::NOT_FOUND);
    assert_eq!(started.elapsed(), last_millisecond);

    // One millisecond more, and the wait ends at the limit, with the error that closes
    // the connection.
    let started = Instant::now();
    let late = service
        .call(HttpRequest::new(LateBody::after(
            REQUEST_TIMEOUT + Duration::from_millis(1),
        )))
        .await;
    assert_eq!(
        late.err().map(|error| error.to_string()),
        Some("the request's body did not arrive in time".to_string())
    );
    assert_eq!(started.elapsed(), REQUEST_TIMEOUT);
}
