//! The mining calls' port over localhost (design §6.8): who is served, and what the others
//! are answered.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use starknet_pq_api::api_server::{ApiLimits, ApiServer};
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

async fn serve(auth: MiningAuth) -> ApiServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    serve_mining(listener, auth, ApiLimits::default()).unwrap()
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

    // With the credential the call reaches JSON-RPC, which serves no method yet.
    let basic = format!("Basic {POOL_S3CRET}");
    let served = send(addr, "POST", "/", Some(&basic), CALL).await;
    assert_eq!(served.status, 200);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&served.body).unwrap(),
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 7,
            "error": {"code": -32601, "message": "Method not found"},
        })
    );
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
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&served.body).unwrap()["error"]["code"],
            -32601
        );
    }
    server.stop().await;
}
