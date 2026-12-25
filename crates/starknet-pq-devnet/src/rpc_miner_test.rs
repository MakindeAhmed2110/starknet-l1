use std::net::SocketAddr;
use std::sync::Mutex;
use std::time::Duration;

use serde_json::{Value, json};
use starknet_pq_miner::aux_rpc_endpoint::AuxRpcEndpoint;
use starknet_pq_p2p::hash::Address;
use starknet_pq_pow::compact_target::CompactTarget;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

use super::*;
use crate::rpc_miner_config::RpcMinerCredential;

/// How long a test waits for the miner before it fails.
const TEST_TIMEOUT: Duration = Duration::from_secs(30);
/// `__cookie__:ab12` in base64.
const COOKIE_AUTHORIZATION: &str = "Basic X19jb29raWVfXzphYjEy";

fn reward_address() -> Address {
    Address::from([0xa4; 32])
}

/// One call a stub producer read.
#[derive(Clone, Debug, PartialEq)]
struct ReceivedCall {
    method: String,
    params: Value,
    /// The `Authorization` header, if the call had one.
    authorization: Option<String>,
}

/// A stub of a producer's mining RPC. It reads one call per connection and records it. Its
/// answer to `createauxblock` is one block at the target of `bits`, and to `submitauxblock`
/// `true`.
struct StubProducer {
    host_and_port: String,
    calls: Arc<Mutex<Vec<ReceivedCall>>>,
}

impl StubProducer {
    async fn start(bits: CompactTarget) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let host_and_port = listener.local_addr().unwrap().to_string();
        let calls = Arc::new(Mutex::new(Vec::new()));
        let recorded_calls = Arc::clone(&calls);
        tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                let recorded_calls = Arc::clone(&recorded_calls);
                tokio::spawn(async move {
                    serve_one_call(stream, &recorded_calls, bits).await;
                });
            }
        });
        Self {
            host_and_port,
            calls,
        }
    }

    fn config(&self, credential: RpcMinerCredential) -> RpcMinerConfig {
        RpcMinerConfig {
            endpoint: AuxRpcEndpoint::from_url(&format!("http://{}", self.host_and_port)).unwrap(),
            credential,
            reward_address: reward_address(),
            num_threads: NonZeroU16::new(1),
            metrics_listen: None,
            status_interval: Duration::from_secs(3600),
            run_for: None,
            verbose: false,
        }
    }

    fn calls(&self) -> Vec<ReceivedCall> {
        self.calls.lock().unwrap().clone()
    }
}

async fn serve_one_call(
    mut stream: TcpStream,
    recorded_calls: &Mutex<Vec<ReceivedCall>>,
    bits: CompactTarget,
) {
    let mut received_bytes = Vec::new();
    let (head, body) = loop {
        let mut chunk = [0u8; 4096];
        let num_bytes = stream.read(&mut chunk).await.unwrap();
        if num_bytes == 0 {
            // The miner was stopped in the middle of a call.
            return;
        }
        received_bytes.extend_from_slice(&chunk[..num_bytes]);
        let received_text = String::from_utf8(received_bytes.clone()).unwrap();
        let Some((head, body)) = received_text.split_once("\r\n\r\n") else {
            continue;
        };
        let content_length: usize = header_of(head, "content-length").unwrap().parse().unwrap();
        if body.len() >= content_length {
            break (head.to_owned(), body.to_owned());
        }
    };
    let request: Value = serde_json::from_str(&body).unwrap();
    let call = ReceivedCall {
        method: request["method"].as_str().unwrap().to_owned(),
        params: request["params"].clone(),
        authorization: header_of(&head, "authorization"),
    };
    let result = match call.method.as_str() {
        "createauxblock" => json!({
            "hash": "11".repeat(32),
            "chainid": 0x5350,
            "previousblockhash": "00".repeat(32),
            "coinbasevalue": 5_000_000_000_u64,
            "bits": bits.to_string(),
            "height": 7,
            "target": "00".repeat(32),
        }),
        "submitauxblock" => json!(true),
        other => panic!("a call the miner does not make: {other}"),
    };
    recorded_calls.lock().unwrap().push(call);
    let response_body = json!({"jsonrpc": "2.0", "id": 1, "result": result}).to_string();
    let response = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{response_body}",
        response_body.len()
    );
    // A miner that was stopped may have closed first.
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
}

/// The value of the header `name`, in lower case, in the head of a request.
fn header_of(head: &str, name: &str) -> Option<String> {
    head.lines().find_map(|line| {
        let (line_name, value) = line.split_once(": ")?;
        (line_name.to_lowercase() == name).then(|| value.to_owned())
    })
}

/// The value `condition` gives, once it gives one.
async fn eventually<T>(waited_for: &str, condition: impl Fn() -> Option<T>) -> T {
    tokio::time::timeout(TEST_TIMEOUT, async {
        loop {
            if let Some(value) = condition() {
                return value;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("{waited_for}: not within {TEST_TIMEOUT:?}"))
}

#[tokio::test]
async fn a_miner_asks_for_work_with_its_address_and_cookie_and_hands_in_a_proof() {
    // One hash in two meets the easiest target.
    let producer = StubProducer::start(CompactTarget::EASIEST).await;
    let mut cookie_file = tempfile::NamedTempFile::new().unwrap();
    writeln!(cookie_file, "__cookie__:ab12").unwrap();
    let credential = RpcMinerCredential::CookieFile(cookie_file.path().to_owned());

    let miner = RpcMiner::launch(producer.config(credential)).unwrap();
    assert_eq!(miner.num_threads(), NonZeroU16::MIN);

    let status = eventually("a proof the producer accepted", || {
        let status = miner.status();
        (status.proofs_accepted >= 1).then_some(status)
    })
    .await;
    assert!(status.hashes >= 1, "{status}");
    assert_eq!(
        (
            status.proofs_refused,
            status.submits_failed,
            status.polls_failed
        ),
        (0, 0, 0),
        "{status}"
    );

    let calls = producer.calls();
    assert_eq!(
        calls[0],
        ReceivedCall {
            method: "createauxblock".to_owned(),
            params: json!([format!("0x{}", "a4".repeat(32))]),
            authorization: Some(COOKIE_AUTHORIZATION.to_owned()),
        }
    );
    let submit = calls
        .iter()
        .find(|call| call.method == "submitauxblock")
        .expect("an accepted proof was handed in");
    assert_eq!(submit.params[0], json!("11".repeat(32)));
    assert_eq!(submit.authorization.as_deref(), Some(COOKIE_AUTHORIZATION));
}

#[tokio::test]
async fn a_miner_without_a_credential_sends_none() {
    let producer = StubProducer::start(CompactTarget::HARDEST).await;
    let _miner = RpcMiner::launch(producer.config(RpcMinerCredential::None)).unwrap();
    let first_call = eventually("a call for work", || producer.calls().first().cloned()).await;
    assert_eq!(first_call.method, "createauxblock");
    assert_eq!(first_call.authorization, None);
}

/// A miner may start before its producer writes the cookie: it fails its polls until the file
/// is there, and then asks for work with it.
#[tokio::test]
async fn a_miner_started_before_its_cookie_file_asks_for_work_once_it_is_written() {
    let producer = StubProducer::start(CompactTarget::HARDEST).await;
    let directory = tempfile::tempdir().unwrap();
    let cookie_path = directory.path().join(".cookie");
    let credential = RpcMinerCredential::CookieFile(cookie_path.clone());
    let miner = RpcMiner::launch(producer.config(credential)).unwrap();

    eventually("a failed poll", || {
        (miner.status().polls_failed >= 1).then_some(())
    })
    .await;
    assert_eq!(producer.calls(), []);

    std::fs::write(&cookie_path, "__cookie__:ab12").unwrap();
    let first_call = eventually("a call for work", || producer.calls().first().cloned()).await;
    assert_eq!(first_call.method, "createauxblock");
    assert_eq!(
        first_call.authorization.as_deref(),
        Some(COOKIE_AUTHORIZATION)
    );
}

#[tokio::test]
async fn a_dropped_miner_stops_asking_for_work() {
    let producer = StubProducer::start(CompactTarget::HARDEST).await;
    let miner = RpcMiner::launch(producer.config(RpcMinerCredential::None)).unwrap();
    eventually("a call for work", || producer.calls().first().cloned()).await;
    let num_calls_at_drop = producer.calls().len();
    drop(miner);
    // Shows that nothing happens: two poll intervals with no call but one that was in flight
    // when the miner was dropped.
    tokio::time::sleep(2 * aux_work_fetcher::POLL_INTERVAL + Duration::from_millis(200)).await;
    let num_calls = producer.calls().len();
    assert!(
        num_calls <= num_calls_at_drop + 1,
        "{num_calls_at_drop} calls at the drop, {num_calls} after it"
    );
}

#[tokio::test]
async fn without_a_number_of_threads_a_miner_hashes_on_every_core() {
    let producer = StubProducer::start(CompactTarget::HARDEST).await;
    let mut config = producer.config(RpcMinerCredential::None);
    config.num_threads = None;
    let miner = RpcMiner::launch(config).unwrap();
    let num_cores = available_parallelism().unwrap().get();
    assert_eq!(usize::from(miner.num_threads().get()), num_cores);
}

#[tokio::test]
async fn a_run_writes_what_it_mines_on_and_its_last_status_and_ends_at_its_time() {
    let producer = StubProducer::start(CompactTarget::HARDEST).await;
    let mut config = producer.config(RpcMinerCredential::None);
    config.run_for = Some(Duration::from_millis(100));
    let mut out = Vec::new();

    let last_status = run(config, &mut out).await.unwrap();

    let out = String::from_utf8(out).unwrap();
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(
        lines[0],
        format!("mining the work of {} on 1 threads", producer.host_and_port)
    );
    // No status line by the clock within the run: the one line after the first is the last.
    assert_eq!(lines[1..], [last_status.to_string()]);
    assert_eq!(last_status.proofs_accepted, 0);
}

#[tokio::test]
async fn a_run_writes_a_status_line_at_every_interval() {
    let producer = StubProducer::start(CompactTarget::HARDEST).await;
    let mut config = producer.config(RpcMinerCredential::None);
    // Fifty intervals in the run: a first status line by the clock is long due at its end.
    config.status_interval = Duration::from_millis(10);
    config.run_for = Some(Duration::from_millis(500));
    let mut out = Vec::new();

    let last_status = run(config, &mut out).await.unwrap();

    let out = String::from_utf8(out).unwrap();
    let lines: Vec<&str> = out.lines().collect();
    // Ten status lines before the last, a fifth of what the clock gives: a ticker that
    // stopped after a line or two shows.
    assert!(lines.len() >= 12, "{} lines:\n{out}", lines.len());
    assert!(
        lines[1..]
            .iter()
            .all(|line| line.starts_with("miner: hashes ")),
        "{out}"
    );
    assert_eq!(
        lines.last().copied(),
        Some(last_status.to_string().as_str())
    );
}

/// A writer whose lines a test reads while a run writes them.
#[derive(Clone, Default)]
struct SharedOut(Arc<Mutex<Vec<u8>>>);

impl SharedOut {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

impl Write for SharedOut {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The whole answer to `GET /metrics` at `metrics_addr`.
async fn scrape(metrics_addr: &str) -> String {
    let mut stream = TcpStream::connect(metrics_addr).await.unwrap();
    stream
        .write_all(b"GET /metrics HTTP/1.1\r\nHost: miner\r\n\r\n")
        .await
        .unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.unwrap();
    answer
}

/// The value of the sample `series` in the answer to a scrape.
fn sample_value(answer: &str, series: &str) -> u64 {
    answer
        .lines()
        .find_map(|line| line.strip_prefix(series)?.strip_prefix(' '))
        .unwrap_or_else(|| panic!("no sample {series}:\n{answer}"))
        .parse()
        .unwrap()
}

#[tokio::test]
async fn a_run_with_a_metrics_address_answers_scrapes_with_its_figures() {
    // One hash in two meets the easiest target.
    let producer = StubProducer::start(CompactTarget::EASIEST).await;
    let mut config = producer.config(RpcMinerCredential::None);
    config.metrics_listen = Some(SocketAddr::from(([127, 0, 0, 1], 0)));
    config.run_for = Some(TEST_TIMEOUT);
    let out = SharedOut::default();
    let mut run_out = out.clone();
    let running = tokio::spawn(async move { run(config, &mut run_out).await });

    let metrics_addr = eventually("the line that says where the metrics are", || {
        out.text()
            .lines()
            .find_map(|line| line.strip_prefix("metrics on ").map(str::to_owned))
    })
    .await;
    let accepted = "spq_miner_proofs_total{outcome=\"accepted\"}";
    // Scraped again until the producer accepted a proof: then the counts have moved.
    let answer = tokio::time::timeout(TEST_TIMEOUT, async {
        loop {
            let answer = scrape(&metrics_addr).await;
            if sample_value(&answer, accepted) >= 1 {
                return answer;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("a scrape that counts an accepted proof");
    running.abort();

    assert!(answer.starts_with("HTTP/1.1 200 OK\r\n"), "{answer}");
    assert!(
        answer.contains("\nspq_info{role=\"miner\"} 1\n"),
        "{answer}"
    );
    assert_eq!(sample_value(&answer, "spq_miner_threads"), 1);
    assert!(
        sample_value(&answer, "spq_miner_hashes_total") >= 1,
        "{answer}"
    );
    assert_eq!(
        sample_value(&answer, "spq_miner_proofs_total{outcome=\"refused\"}"),
        0
    );
    assert_eq!(sample_value(&answer, "spq_miner_polls_failed_total"), 0);
    assert_eq!(
        out.text().lines().next(),
        Some(format!("mining the work of {} on 1 threads", producer.host_and_port).as_str())
    );
}

#[tokio::test]
async fn a_run_whose_metrics_address_is_taken_starts_nothing() {
    let producer = StubProducer::start(CompactTarget::HARDEST).await;
    let taken = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut config = producer.config(RpcMinerCredential::None);
    config.metrics_listen = Some(taken.local_addr().unwrap());
    let mut out = Vec::new();

    let error = run(config, &mut out).await.unwrap_err();

    assert!(
        matches!(&error, RpcMinerError::Io(io_error) if io_error.kind() == io::ErrorKind::AddrInUse),
        "{error}"
    );
    assert_eq!(out, b"");
    // The port is bound before the miner starts: it never called.
    assert_eq!(producer.calls(), []);
}

#[tokio::test]
async fn a_run_with_a_zero_status_interval_or_longer_than_a_year_starts_nothing() {
    let producer = StubProducer::start(CompactTarget::HARDEST).await;
    let mut out = Vec::new();

    let mut config = producer.config(RpcMinerCredential::None);
    config.status_interval = Duration::ZERO;
    let error = run(config, &mut out).await.unwrap_err();
    assert!(
        matches!(error, RpcMinerError::ZeroStatusInterval),
        "{error}"
    );

    let mut config = producer.config(RpcMinerCredential::None);
    config.run_for = Some(Duration::from_secs(MAX_RUN_SECS) + Duration::from_nanos(1));
    let error = run(config, &mut out).await.unwrap_err();
    assert!(matches!(error, RpcMinerError::RunTooLong), "{error}");
    assert_eq!(error.to_string(), "the run is longer than 31536000 seconds");

    assert_eq!(out, b"");
    assert_eq!(producer.calls(), []);
}

#[test]
fn a_status_line_names_every_figure() {
    let status = RpcMinerStatus {
        hashes: 9_000_000,
        proofs_accepted: 4,
        proofs_refused: 3,
        submits_failed: 2,
        polls_failed: 1,
    };
    assert_eq!(
        status.to_string(),
        "miner: hashes 9000000 | proofs accepted 4 refused 3 failed 2 | polls failed 1"
    );
}

#[test]
fn errors_display_their_cause() {
    assert_eq!(
        RpcMinerError::FetcherStopped("task 7 panicked".to_owned()).to_string(),
        "the task that fetches work stopped: task 7 panicked"
    );
    assert_eq!(
        RpcMinerError::Fetcher(FetcherConfigError::ZeroPollInterval).to_string(),
        "the task that fetches work: the poll interval is zero"
    );
}
