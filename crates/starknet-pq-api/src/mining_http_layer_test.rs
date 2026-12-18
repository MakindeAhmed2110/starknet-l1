use std::sync::Mutex;

use http::HeaderMap;

use super::*;
use crate::mining_credential::{MiningCredentials, UserPassword};

/// A service behind the layer that keeps the headers of the request it was given.
#[derive(Clone, Default)]
struct KeepsHeaders {
    seen: Arc<Mutex<Option<HeaderMap>>>,
}

impl Service<HttpRequest> for KeepsHeaders {
    type Response = HttpResponse;
    type Error = BoxError;
    type Future = core::future::Ready<Result<HttpResponse, BoxError>>;

    fn poll_ready(&mut self, _context: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, request: HttpRequest) -> Self::Future {
        *self.seen.lock().unwrap() = Some(request.headers().clone());
        core::future::ready(Ok(empty_response(StatusCode::OK)))
    }
}

/// A `POST /` with these `Authorization` headers and one other header.
fn post(authorizations: &[HeaderValue]) -> HttpRequest {
    let mut request = HttpRequest::new(HttpBody::empty());
    *request.method_mut() = Method::POST;
    for authorization in authorizations {
        request
            .headers_mut()
            .append(AUTHORIZATION, authorization.clone());
    }
    request.headers_mut().insert(
        http::header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    request
}

fn required() -> MiningAuth {
    MiningAuth::Required(
        MiningCredentials::new(vec![UserPassword::new("pool", "s3cret").unwrap()], vec![]).unwrap(),
    )
}

/// The `Authorization` header that presents `user_colon_password`.
fn basic(user_colon_password: &[u8]) -> HeaderValue {
    HeaderValue::from_str(&format!("Basic {}", STANDARD.encode(user_colon_password))).unwrap()
}

#[test]
fn a_basic_header_presents_its_decoded_bytes() {
    // "pool:s3cret" in base64, from `printf 'pool:s3cret' | base64`.
    let header = HeaderValue::from_static("Basic cG9vbDpzM2NyZXQ=");
    assert_eq!(
        presented(Some(&header)),
        Presented::UserColonPassword(Zeroizing::new(b"pool:s3cret".to_vec()))
    );
    assert_eq!(basic(b"pool:s3cret"), header);
    // Spaces around the base64 are not part of it.
    let padded = HeaderValue::from_static("Basic   cG9vbDpzM2NyZXQ=  ");
    assert_eq!(
        presented(Some(&padded)),
        Presented::UserColonPassword(Zeroizing::new(b"pool:s3cret".to_vec()))
    );
    // Bytes that are no text are presented as they are.
    assert_eq!(
        presented(Some(&basic(&[0xff, b':', 0x00]))),
        Presented::UserColonPassword(Zeroizing::new(vec![0xff, b':', 0x00]))
    );
    assert_eq!(
        presented(Some(&HeaderValue::from_static("Basic "))),
        Presented::UserColonPassword(Zeroizing::new(vec![]))
    );
}

#[test]
fn a_header_that_is_not_basic_authentication_is_unreadable_and_none_presents_nothing() {
    assert_eq!(presented(None), Presented::Nothing);
    for header in [
        "",
        "Basic",
        "basic cG9vbDpzM2NyZXQ=",
        "Bearer cG9vbDpzM2NyZXQ=",
        "BasiccG9vbDpzM2NyZXQ=",
        // Not base64: a character outside the alphabet, and a length no padding gives.
        "Basic cG9vbDpzM2NyZXQ*",
        "Basic cG9vb",
    ] {
        assert_eq!(
            presented(Some(&HeaderValue::from_static(header))),
            Presented::Unreadable,
            "{header:?}"
        );
    }
}

#[test]
fn a_caller_is_authorized_by_a_credential_and_by_nothing_else() {
    let auth = required();
    assert_eq!(
        verdict(&auth, Some(&basic(b"pool:s3cret"))),
        Verdict::Authorized
    );
    assert_eq!(verdict(&auth, None), Verdict::Unauthorized);
    for header in [
        basic(b"pool:wrong"),
        basic(b"other:s3cret"),
        basic(b""),
        HeaderValue::from_static("Bearer cG9vbDpzM2NyZXQ="),
        HeaderValue::from_static("Basic cG9vb"),
    ] {
        assert_eq!(
            verdict(&auth, Some(&header)),
            Verdict::WrongCredential,
            "{header:?}"
        );
    }
}

#[test]
fn authentication_that_is_off_authorizes_every_caller() {
    assert_eq!(verdict(&MiningAuth::Off, None), Verdict::Authorized);
    assert_eq!(
        verdict(&MiningAuth::Off, Some(&basic(b"pool:wrong"))),
        Verdict::Authorized
    );
}

#[test]
fn a_refusal_carries_the_challenge_and_a_wrong_method_names_the_allowed_one() {
    let refused = unauthorized();
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        refused.headers().get(WWW_AUTHENTICATE).unwrap(),
        "Basic realm=\"jsonrpc\""
    );
    let wrong_method = method_not_allowed();
    assert_eq!(wrong_method.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(wrong_method.headers().get(ALLOW).unwrap(), "POST");
}

#[tokio::test]
async fn the_service_behind_the_layer_gets_an_authorized_request_without_its_credential() {
    for auth in [required(), MiningAuth::Off] {
        let inner = KeepsHeaders::default();
        let mut service = MiningHttpLayer::new(auth, Arc::default()).layer(inner.clone());
        // A second header too: the first decides, and neither is passed on.
        let request = post(&[basic(b"pool:s3cret"), basic(b"pool:other")]);
        let answer = service.call(request).await.unwrap();
        assert_eq!(answer.status(), StatusCode::OK);
        let seen = inner
            .seen
            .lock()
            .unwrap()
            .take()
            .expect("the call was passed on");
        assert_eq!(seen.get_all(AUTHORIZATION).iter().count(), 0);
        assert_eq!(
            seen.get(http::header::CONTENT_TYPE).unwrap(),
            "application/json"
        );
        assert_eq!(seen.len(), 1);
    }
}

#[tokio::test]
async fn a_request_that_is_not_authorized_is_not_passed_on() {
    let inner = KeepsHeaders::default();
    let counters = Arc::new(MiningCounters::default());
    let mut service = MiningHttpLayer::new(required(), Arc::clone(&counters)).layer(inner.clone());
    let answer = service.call(post(&[])).await.unwrap();
    assert_eq!(answer.status(), StatusCode::UNAUTHORIZED);
    // The first header decides: a wrong one refuses the call whatever follows it.
    let answer = service
        .call(post(&[basic(b"pool:wrong"), basic(b"pool:s3cret")]))
        .await
        .unwrap();
    assert_eq!(answer.status(), StatusCode::UNAUTHORIZED);
    assert!(inner.seen.lock().unwrap().is_none());
    // Both are counted, and nothing else is.
    assert_eq!(counters.counts().refusals, [2, 0, 0, 0, 0]);
    assert_eq!(counters.counts().calls, [0; 5]);
}

#[tokio::test]
async fn another_path_or_method_is_counted_as_malformed_and_an_admitted_call_is_not_counted() {
    let inner = KeepsHeaders::default();
    let counters = Arc::new(MiningCounters::default());
    let mut service = MiningHttpLayer::new(MiningAuth::Off, Arc::clone(&counters)).layer(inner);

    let mut other_path = post(&[]);
    *other_path.uri_mut() = "/v0".parse().unwrap();
    let answer = service.call(other_path).await.unwrap();
    assert_eq!(answer.status(), StatusCode::NOT_FOUND);
    let mut other_method = post(&[]);
    *other_method.method_mut() = Method::GET;
    let answer = service.call(other_method).await.unwrap();
    assert_eq!(answer.status(), StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(counters.counts().refusals, [0, 2, 0, 0, 0]);

    let answer = service.call(post(&[])).await.unwrap();
    assert_eq!(answer.status(), StatusCode::OK);
    assert_eq!(counters.counts().refusals, [0, 2, 0, 0, 0]);
}

#[test]
fn a_header_longer_than_the_cap_is_unreadable_whatever_it_holds() {
    // The longest header that is read: its base64 is a whole number of groups of four.
    let num_encoded_bytes = MAX_AUTHORIZATION_HEADER_BYTES - BASIC_PREFIX.len();
    assert_eq!(num_encoded_bytes % 4, 2);
    let user_colon_password = vec![b'a'; (num_encoded_bytes - 2) / 4 * 3];
    let mut longest = basic(&user_colon_password).as_bytes().to_vec();
    // Two spaces, which are no part of the base64, bring it to the cap exactly.
    longest.extend_from_slice(b"  ");
    assert_eq!(longest.len(), MAX_AUTHORIZATION_HEADER_BYTES);
    assert_eq!(
        presented(Some(&HeaderValue::from_bytes(&longest).unwrap())),
        Presented::UserColonPassword(Zeroizing::new(user_colon_password))
    );
    // One byte more is refused, though what it holds decodes as well.
    longest.push(b' ');
    assert_eq!(
        presented(Some(&HeaderValue::from_bytes(&longest).unwrap())),
        Presented::Unreadable
    );

    // The longest credential that can be configured fits in a header that is read.
    let password = "p".repeat(MAX_USER_COLON_PASSWORD_BYTES - 2);
    let auth = MiningAuth::Required(
        MiningCredentials::new(vec![UserPassword::new("u", &password).unwrap()], vec![]).unwrap(),
    );
    let longest_credential = basic(format!("u:{password}").as_bytes());
    assert_eq!(longest_credential.len(), MAX_AUTHORIZATION_HEADER_BYTES - 2);
    assert_eq!(
        verdict(&auth, Some(&longest_credential)),
        Verdict::Authorized
    );
}
