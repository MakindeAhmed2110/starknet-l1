//! The miner `spq-devnet miner --mining-rpc URL` runs: the hashing threads and the task that
//! fetches their work from one producer's mining RPC and hands in their proofs (design §6.8,
//! `starknet-pq-miner`'s `aux_work_fetcher`), with status lines and, if asked, a metrics
//! endpoint. It runs no node: all it knows of the chain is the work the producer answers.

use core::fmt;
use core::num::{NonZeroU16, NonZeroU32};
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher as _, Hasher as _};
use std::io::{self, Write};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread::available_parallelism;
use std::time::{Duration, Instant};

use starknet_pq_miner::aux_rpc_client::AuxRpcClient;
use starknet_pq_miner::aux_work_fetcher::{self, FetcherConfig, FetcherConfigError, FetcherStats};
use starknet_pq_miner::hashing_pool::{HashingPool, HashingPoolConfig, HashingStats};
use starknet_pq_net::unix_clock::now_secs;
use tokio::net::TcpListener;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::Semaphore;
use tokio::task::JoinHandle;
use tracing::{info, warn};

use crate::metrics_endpoint::{
    ACCEPT_RETRY_DELAY, MAX_CONCURRENT_SCRAPES, MinerInfo, answer_scrape, next_scrape, render_miner,
};
use crate::rpc_miner_config::{CookieFileError, MAX_RUN_SECS, RpcMinerConfig};

/// Header nonces a thread hashes before it looks for other work: a few milliseconds of one
/// thread, so new work is taken up well within the second between two polls.
pub const HASHES_PER_BATCH: NonZeroU32 = NonZeroU32::new(1 << 16).expect("65,536 is not zero");

/// Why a miner did not start, or stopped.
#[derive(Debug)]
pub enum RpcMinerError {
    /// The cookie file gave no credentials.
    CookieFile(CookieFileError),
    /// `--threads` was not given and the operating system did not say how many cores the
    /// process has.
    NumCores(io::Error),
    /// The operating system refused a hashing thread.
    HashingThread(io::Error),
    /// The task that fetches work refused its config, which holds a zero duration.
    Fetcher(FetcherConfigError),
    /// The task that fetches work stopped before the run ended; the text says how.
    FetcherStopped(String),
    /// The config's `status_interval` is zero: the status lines would not be apart.
    ZeroStatusInterval,
    /// The config's `run_for` is longer than [`MAX_RUN_SECS`] seconds.
    RunTooLong,
    /// A line could not be written to `out`, the line that says what is mined on or a
    /// status line; the handler of a signal could not be installed; or the config's
    /// `metrics_listen` could not be bound.
    Io(io::Error),
}

impl fmt::Display for RpcMinerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CookieFile(error) => write!(formatter, "{error}"),
            Self::NumCores(error) => write!(
                formatter,
                "the number of cores is not known, give `--threads`: {error}"
            ),
            Self::HashingThread(error) => write!(formatter, "a hashing thread: {error}"),
            Self::Fetcher(error) => write!(formatter, "the task that fetches work: {error}"),
            Self::FetcherStopped(how) => {
                write!(formatter, "the task that fetches work stopped: {how}")
            }
            Self::ZeroStatusInterval => write!(formatter, "the time between status lines is zero"),
            Self::RunTooLong => write!(formatter, "the run is longer than {MAX_RUN_SECS} seconds"),
            Self::Io(error) => write!(formatter, "{error}"),
        }
    }
}

impl std::error::Error for RpcMinerError {}

impl From<io::Error> for RpcMinerError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// A miner's figures since it started. They are counters of the process, which wrap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RpcMinerStatus {
    /// PoW hashes computed, by all threads.
    pub hashes: u64,
    /// Proofs the producer answered `true` to.
    pub proofs_accepted: u64,
    /// Proofs the producer answered `false` to.
    pub proofs_refused: u64,
    /// Proofs that were not handed in, or whose call failed.
    pub submits_failed: u64,
    /// Calls for work that gave none.
    pub polls_failed: u64,
}

impl fmt::Display for RpcMinerStatus {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "miner: hashes {} | proofs accepted {} refused {} failed {} | polls failed {}",
            self.hashes,
            self.proofs_accepted,
            self.proofs_refused,
            self.submits_failed,
            self.polls_failed
        )
    }
}

/// A running miner. Dropping it stops the task and, with it, the hashing threads.
pub struct RpcMiner {
    fetcher: JoinHandle<()>,
    num_threads: NonZeroU16,
    hashing_stats: Arc<HashingStats>,
    fetcher_stats: Arc<FetcherStats>,
}

impl RpcMiner {
    /// Starts the miner of `config`: its threads, idle until the producer answers work, and
    /// the task that asks for it. Must be called on a tokio runtime, which the task runs on.
    ///
    /// # Errors
    ///
    /// See [`RpcMinerError`]. Nothing is left running.
    pub fn launch(config: RpcMinerConfig) -> Result<Self, RpcMinerError> {
        let credentials = config
            .credential
            .into_credentials()
            .map_err(RpcMinerError::CookieFile)?;
        let num_threads = match config.num_threads {
            Some(num_threads) => num_threads,
            None => one_thread_per_core()?,
        };
        let hashing_stats = Arc::new(HashingStats::default());
        let fetcher_stats = Arc::new(FetcherStats::default());
        let (hashing_pool, found_proofs) = HashingPool::spawn(
            HashingPoolConfig {
                num_threads,
                process_start: random_extra_nonce_start(),
                batch_size: HASHES_PER_BATCH,
            },
            &hashing_stats,
        )
        .map_err(RpcMinerError::HashingThread)?;
        let fetcher = aux_work_fetcher::spawn(
            AuxRpcClient::new(config.endpoint, credentials),
            FetcherConfig::new(config.reward_address),
            hashing_pool,
            found_proofs,
            Arc::clone(&fetcher_stats),
        )
        .map_err(RpcMinerError::Fetcher)?;
        info!(target: "devnet::miner", %num_threads, "miner started on a mining RPC");
        Ok(Self {
            fetcher,
            num_threads,
            hashing_stats,
            fetcher_stats,
        })
    }

    /// How many threads hash.
    pub const fn num_threads(&self) -> NonZeroU16 {
        self.num_threads
    }

    /// The figures at this moment.
    pub fn status(&self) -> RpcMinerStatus {
        let fetcher_stats = &self.fetcher_stats;
        RpcMinerStatus {
            hashes: self.hashing_stats.hashes.load(Ordering::Relaxed),
            proofs_accepted: fetcher_stats.proofs_accepted.load(Ordering::Relaxed),
            proofs_refused: fetcher_stats.proofs_refused.load(Ordering::Relaxed),
            submits_failed: fetcher_stats.submits_failed.load(Ordering::Relaxed),
            polls_failed: fetcher_stats.polls_failed.load(Ordering::Relaxed),
        }
    }

    /// Waits for the task to end, which it does only by a panic or by being aborted, and
    /// says how it did.
    async fn fetcher_stopped(&mut self) -> String {
        match (&mut self.fetcher).await {
            Ok(()) => "it returned".to_owned(),
            Err(error) => error.to_string(),
        }
    }
}

impl Drop for RpcMiner {
    fn drop(&mut self) {
        self.fetcher.abort();
    }
}

/// One thread per core the operating system gives the process.
fn one_thread_per_core() -> Result<NonZeroU16, RpcMinerError> {
    let num_cores = available_parallelism().map_err(RpcMinerError::NumCores)?;
    // A local bound on threads: a machine of more cores than a pool takes gets a full pool.
    Ok(NonZeroU16::try_from(num_cores).unwrap_or(NonZeroU16::MAX))
}

/// Where this process's extra nonces start: a draw that two processes are unlikely to share,
/// from the random keys the standard library takes from the operating system for its hash
/// maps. It keeps two miners off the same hashes and is no secret.
fn random_extra_nonce_start() -> u64 {
    RandomState::new().build_hasher().finish()
}

/// Runs the miner of `config`: writes what it mines on to `out`, and where its metrics are if
/// `config.metrics_listen` is set, then a status line every `config.status_interval`, for
/// `config.run_for` or until Ctrl-C or SIGTERM, and returns the last status. Meanwhile it
/// answers scrapes of `GET /metrics` at `config.metrics_listen` with [`render_miner`]'s
/// figures. The miner is stopped however the run ends.
///
/// # Errors
///
/// See [`RpcMinerError`]. A config with a zero `status_interval`, a `run_for` past
/// [`MAX_RUN_SECS`] seconds, or a `metrics_listen` that cannot be bound starts nothing.
pub async fn run(
    config: RpcMinerConfig,
    out: &mut (impl Write + ?Sized),
) -> Result<RpcMinerStatus, RpcMinerError> {
    let (status_interval, run_for) = (config.status_interval, config.run_for);
    // Checked before anything starts. The command line gives neither value.
    if status_interval.is_zero() {
        return Err(RpcMinerError::ZeroStatusInterval);
    }
    if run_for.is_some_and(|run_for| run_for > Duration::from_secs(MAX_RUN_SECS)) {
        return Err(RpcMinerError::RunTooLong);
    }
    // Bound before the launch, so a taken metrics port fails before any call is made.
    let metrics_listener = match config.metrics_listen {
        Some(metrics_listen) => Some(TcpListener::bind(metrics_listen).await?),
        None => None,
    };
    let mining_rpc = config.endpoint.host_and_port().to_owned();
    let mut miner = RpcMiner::launch(config)?;
    writeln!(
        out,
        "mining the work of {mining_rpc} on {} threads",
        miner.num_threads()
    )?;
    if let Some(metrics_listener) = &metrics_listener {
        writeln!(out, "metrics on {}", metrics_listener.local_addr()?)?;
    }
    let info = MinerInfo {
        num_threads: miner.num_threads(),
        start_time_secs: now_secs(),
    };
    let scrape_slots = Arc::new(Semaphore::new(MAX_CONCURRENT_SCRAPES));
    let deadline = run_for.map(|run_for| {
        Instant::now()
            .checked_add(run_for)
            .expect("a run of at most `MAX_RUN_SECS` ends within what a clock holds")
    });
    let until_deadline = async move {
        match deadline {
            Some(deadline) => tokio::time::sleep_until(deadline.into()).await,
            None => std::future::pending().await,
        }
    };
    // Ctrl-C.
    let mut interrupt = signal(SignalKind::interrupt())?;
    // What a service manager or Kubernetes sends to stop a process.
    let mut terminate = signal(SignalKind::terminate())?;
    tokio::pin!(until_deadline);
    let mut ticker = tokio::time::interval(status_interval);
    ticker.tick().await;
    loop {
        tokio::select! {
            _ = ticker.tick() => writeln!(out, "{}", miner.status())?,
            scrape = next_scrape(metrics_listener.as_ref()) => match scrape {
                Ok(stream) => {
                    // Beyond the slots the connection is dropped: the scraper asks again.
                    if let Ok(slot) = Arc::clone(&scrape_slots).try_acquire_owned() {
                        let metrics = render_miner(&info, &miner.status());
                        tokio::spawn(async move {
                            answer_scrape(stream, metrics).await;
                            drop(slot);
                        });
                    }
                }
                Err(error) => {
                    warn!(target: "devnet::metrics", %error, "metrics connection not accepted");
                    tokio::time::sleep(ACCEPT_RETRY_DELAY).await;
                }
            },
            how = miner.fetcher_stopped() => return Err(RpcMinerError::FetcherStopped(how)),
            () = &mut until_deadline => break,
            _ = interrupt.recv() => break,
            _ = terminate.recv() => break,
        }
    }
    let status = miner.status();
    writeln!(out, "{status}")?;
    Ok(status)
}

#[cfg(test)]
#[path = "rpc_miner_test.rs"]
mod rpc_miner_test;
