//! The mining calls' port over localhost (design §6.8): who is served, and what the others
//! are answered.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use starknet_pq_api::api_server::{ApiLimits, ApiServer};
use starknet_pq_api::mining_call_service::{CallFuture, MiningCalls, method_not_found};
use starknet_pq_api::mining_credential::{MiningAuth, MiningCredentials, UserPassword};
use starknet_pq_api::mining_http_layer::WRONG_CREDENTIAL_DELAY;
use starknet_pq_api::mining_server::serve_mining;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// `pool:s3cret` in base64, from `printf 'pool:s3cret' | base64`.
const POOL_S3CRET: &str = "cG9vbDpzM2NyZXQ=";
/// `pool:wrong` in base64, from `printf 'pool:wrong' | base64`.
const POOL_WRONG: &str = "cG9vbDp3cm9uZw==";
/// How long a request may take to be answered in full before its test fails.
const ANSWER_DEADLINE: Duration = Duration::from_secs(20);
/// A call of a method the port does not serve.
const CALL: &str = r#"{"jsonrpc":"2.0","id":7,"method":"createauxblock","params":[]}"#;

/// The calls of the test's port: `echo` answers its parameters, `wait` answers once the test
/// lets it, and there is no other method.
#[derive(Default)]
struct TestCalls {
    release: tokio::sync::Notify,
    waiting: tokio::sync::Notify,
}

impl MiningCalls for TestCalls {
    fn call<'a>(&'a self, method: &'a str, params: Vec<Value>) -> CallFuture<'a> {
        Box::pin(async move {
            match method {
                "echo" => Ok(Value::Array(params)),
                "wait" => {
                    self.waiting.notify_one();
                    self.release.notified().await;
                    Ok(Value::Bool(true))
                }
                _ => Err(method_not_found()),
            }
        })
    }
}

async fn serve_with(auth: MiningAuth, calls: Arc<TestCalls>, limits: ApiLimits) -> ApiServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    serve_mining(listener, auth, calls, limits).unwrap()
}

async fn serve(auth: MiningAuth) -> ApiServer {
    serve_with(auth, Arc::new(TestCalls::default()), ApiLimits::default()).await
}

/// The JSON of an answer's body.
fn json_body(answer: &Answer) -> Value {
    serde_json::from_str(&answer.body).unwrap_or_else(|_| panic!("not JSON: {:?}", answer.body))
}

fn required() -> MiningAuth {
    MiningAuth::Required(
        MiningCredentials::new(vec![UserPassword::new("pool", "s3cret").unwrap()], vec![]).unwrap(),
    )
}

/// What the server answered: the status, the head's other lines in lowercase, and the body.
struct Answer {
    status: u16,
    headers: Vec<String>,
    body: String,
}

impl Answer {
    fn header(&self, name: &str) -> Option<&str> {
        let prefix = format!("{name}: ");
        self.headers
            .iter()
            .find_map(|line| line.strip_prefix(&prefix))
    }
}

/// Sends one request and reads the whole answer.
async fn send(
    addr: SocketAddr,
    method: &str,
    path: &str,
    authorization: Option<&str>,
    body: &str,
) -> Answer {
    let mut request = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n",
        body.len()
    );
    if let Some(authorization) = authorization {
        request.push_str(&format!("Authorization: {authorization}\r\n"));
    }
    request.push_str("\r\n");
    request.push_str(body);
    let answer = tokio::time::timeout(ANSWER_DEADLINE, async {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut answer = Vec::new();
        stream.read_to_end(&mut answer).await.unwrap();
        answer
    })
    .await
    .unwrap_or_else(|_| panic!("no answer to {method} {path} within {ANSWER_DEADLINE:?}"));
    let answer = String::from_utf8(answer).unwrap();
    let (head, body) = answer
        .split_once("\r\n\r\n")
        .unwrap_or_else(|| panic!("no end of head in {answer:?}"));
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|status_line| status_line.split(' ').nth(1))
        .and_then(|status| status.parse().ok())
        .unwrap_or_else(|| panic!("no status in {head:?}"));
    Answer {
        status,
        headers: lines.map(str::to_ascii_lowercase).collect(),
        body: body.to_string(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_caller_with_the_credential_reaches_the_calls_and_one_without_is_challenged() {
    let server = serve(required()).await;
    let addr = server.local_addr();

    // With the credential the call reaches the port's calls, which have no such method.
    let basic = format!("Basic {POOL_S3CRET}");
    let served = send(addr, "POST", "/", Some(&basic), CALL).await;
    assert_eq!(served.status, 200);
    assert_eq!(
        json_body(&served),
        json!({
            "result": null,
            "error": {"code": -32601, "message": "Method not found"},
            "id": 7,
            "jsonrpc": "2.0",
        })
    );
    assert_eq!(served.header("content-type"), Some("application/json"));
    assert_eq!(served.header("access-control-allow-origin"), None);

    // Without one: a challenge and no body.
    let challenged = send(addr, "POST", "/", None, CALL).await;
    assert_eq!(challenged.status, 401);
    assert_eq!(
        challenged.header("www-authenticate"),
        Some("basic realm=\"jsonrpc\"")
    );
    assert_eq!(challenged.body, "");
    assert_eq!(challenged.header("access-control-allow-origin"), None);

    // With a wrong one, or a header that is no basic authentication: the same answer, after
    // the delay.
    for authorization in [
        format!("Basic {POOL_WRONG}"),
        format!("Bearer {POOL_S3CRET}"),
    ] {
        let started = Instant::now();
        let refused = send(addr, "POST", "/", Some(&authorization), CALL).await;
        assert!(
            started.elapsed() >= WRONG_CREDENTIAL_DELAY,
            "{authorization}: refused after {:?}",
            started.elapsed()
        );
        assert_eq!(refused.status, 401, "{authorization}");
        assert_eq!(
            refused.header("www-authenticate"),
            Some("basic realm=\"jsonrpc\"")
        );
        assert_eq!(refused.body, "");
    }
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_post_to_the_root_is_a_call() {
    let server = serve(required()).await;
    let addr = server.local_addr();
    let basic = format!("Basic {POOL_S3CRET}");

    // The API's path is not served here, with or without the credential.
    for authorization in [None, Some(basic.as_str())] {
        for path in ["/v0", "/health", "/x"] {
            let answer = send(addr, "POST", path, authorization, CALL).await;
            assert_eq!(answer.status, 404, "{path}");
            assert_eq!(answer.body, "");
        }
    }
    for method in ["GET", "OPTIONS", "PUT"] {
        let answer = send(addr, method, "/", Some(&basic), "").await;
        assert_eq!(answer.status, 405, "{method}");
        assert_eq!(answer.header("allow"), Some("post"));
        assert_eq!(answer.header("access-control-allow-origin"), None);
    }
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn authentication_that_is_off_serves_every_caller() {
    let server = serve(MiningAuth::Off).await;
    let addr = server.local_addr();
    for authorization in [None, Some(format!("Basic {POOL_WRONG}"))] {
        let served = send(addr, "POST", "/", authorization.as_deref(), CALL).await;
        assert_eq!(served.status, 200);
        assert_eq!(json_body(&served)["error"]["code"], -32601);
    }
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_call_is_answered_in_the_form_it_was_sent_in() {
    let server = serve(MiningAuth::Off).await;
    let addr = server.local_addr();

    // As Bitcoin Core's own clients send it, and with no version at all.
    for call in [
        r#"{"jsonrpc":"1.0","id":"pool","method":"echo","params":["aa",2]}"#,
        r#"{"id":"pool","method":"echo","params":["aa",2]}"#,
    ] {
        let served = send(addr, "POST", "/", None, call).await;
        assert_eq!(served.status, 200, "{call}");
        assert_eq!(
            json_body(&served),
            json!({"result": ["aa", 2], "error": null, "id": "pool"}),
            "{call}"
        );
    }

    // A call that says it is JSON-RPC 2.0 is told so, and its error is answered 200.
    let call = r#"{"jsonrpc":"2.0","id":"pool","method":"echo","params":["aa",2]}"#;
    assert_eq!(
        json_body(&send(addr, "POST", "/", None, call).await),
        json!({"result": ["aa", 2], "error": null, "id": "pool", "jsonrpc": "2.0"})
    );
    let call = r#"{"jsonrpc":"2.0","id":1,"method":"getinfo"}"#;
    let not_found = send(addr, "POST", "/", None, call).await;
    assert_eq!(not_found.status, 200);
    assert_eq!(json_body(&not_found)["error"]["code"], -32601);
    // A request that says so and is no call is answered as a legacy one.
    let no_method = send(addr, "POST", "/", None, r#"{"jsonrpc":"2.0","id":1}"#).await;
    assert_eq!(no_method.status, 400);
    assert_eq!(
        json_body(&no_method),
        json!({"result": null, "error": {"code": -32600, "message": "the request has no method"}, "id": 1})
    );

    // An error of a legacy call has Bitcoin Core's status.
    let not_found = send(addr, "POST", "/", None, r#"{"id":1,"method":"getinfo"}"#).await;
    assert_eq!(not_found.status, 404);
    assert_eq!(
        json_body(&not_found),
        json!({"result": null, "error": {"code": -32601, "message": "Method not found"}, "id": 1})
    );
    let not_json = send(addr, "POST", "/", None, "createauxblock").await;
    assert_eq!(not_json.status, 500);
    assert_eq!(json_body(&not_json)["error"]["code"], -32700);
    let not_an_object = send(addr, "POST", "/", None, "7").await;
    assert_eq!(not_an_object.status, 500);
    assert_eq!(json_body(&not_an_object)["error"]["code"], -32700);
    let batch = send(addr, "POST", "/", None, r#"[{"id":1,"method":"echo"}]"#).await;
    assert_eq!(batch.status, 400);
    assert_eq!(json_body(&batch)["error"]["code"], -32600);
    let no_body = send(addr, "POST", "/", None, "").await;
    assert_eq!(no_body.status, 500);
    assert_eq!(json_body(&no_body)["error"]["code"], -32700);
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_body_longer_than_the_limit_is_refused_unread() {
    let limits = ApiLimits {
        max_request_bytes: 64,
        ..ApiLimits::default()
    };
    let server = serve_with(MiningAuth::Off, Arc::new(TestCalls::default()), limits).await;
    let addr = server.local_addr();

    // The longest body that is read, and one byte more.
    let call_of = |num_bytes: usize| {
        let empty = r#"{"id":1,"method":"echo","params":[""]}"#;
        format!(
            r#"{{"id":1,"method":"echo","params":["{}"]}}"#,
            "a".repeat(num_bytes - empty.len())
        )
    };
    let longest = send(addr, "POST", "/", None, &call_of(64)).await;
    assert_eq!(longest.status, 200);
    assert_eq!(json_body(&longest)["result"], json!(["a".repeat(26)]));
    let too_long = send(addr, "POST", "/", None, &call_of(65)).await;
    assert_eq!(too_long.status, 413);
    assert_eq!(too_long.body, "");
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_connection_beyond_those_served_at_once_is_refused() {
    let limits = ApiLimits {
        max_connections: 1,
        ..ApiLimits::default()
    };
    let calls = Arc::new(TestCalls::default());
    let server = serve_with(MiningAuth::Off, Arc::clone(&calls), limits).await;
    let addr = server.local_addr();
    let started = Instant::now();

    let waiting =
        tokio::spawn(
            async move { send(addr, "POST", "/", None, r#"{"id":1,"method":"wait"}"#).await },
        );
    // While the first connection is open, a second has no slot.
    tokio::time::timeout(ANSWER_DEADLINE, calls.waiting.notified())
        .await
        .expect("the first call reaches the port's calls");
    let refused = send(addr, "POST", "/", None, r#"{"id":2,"method":"echo"}"#).await;
    assert_eq!(refused.status, 429);
    assert_eq!(refused.body, "");
    // An open connection that sends nothing holds a slot as well.
    calls.release.notify_one();
    assert_eq!(json_body(&waiting.await.unwrap())["result"], json!(true));
    let idle = loop {
        // The server frees the first connection's slot when it has closed it, which the
        // client does not see: polled until the deadline.
        let idle = TcpStream::connect(addr).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        let refused = send(addr, "POST", "/", None, r#"{"id":3,"method":"echo"}"#).await;
        if refused.status == 429 {
            break idle;
        }
        assert!(
            started.elapsed() < ANSWER_DEADLINE,
            "an idle connection held no slot"
        );
    };
    // Closed, its slot is free again.
    drop(idle);
    loop {
        let served = send(addr, "POST", "/", None, r#"{"id":4,"method":"echo"}"#).await;
        if served.status == 200 {
            break;
        }
        assert_eq!(served.status, 429);
        assert!(
            started.elapsed() < ANSWER_DEADLINE,
            "a closed connection kept its slot"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    server.stop().await;
}
