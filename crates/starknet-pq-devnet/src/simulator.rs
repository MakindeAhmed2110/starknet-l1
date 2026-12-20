//! A devnet workload with stable per-instance accounts and live pacing.

use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Deserialize;
use starknet_pq_ledger_core::{Digest, Transfer};
use starknet_pq_net::service::{NodeHandle, ServiceStopped};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tracing::{info, warn};

use crate::chain_params::{ChainParams, FundedAccounts, SIMULATOR_SOURCE, WORKER_BALANCE};
use crate::devnet_producer::DevnetConfig;
use crate::fake_payments::{FakePayments, MIN_PAYMENT_INTERVAL, RECOVERY_NONCE};
use crate::simulator_funding::{Funding, missing_credit};
use crate::wallet::{Wallet, WalletConfig, WalletStats};
use crate::wallet_loop::{self, Routing, SharedWallet, WalletLoop};

/// A per-process bound on retained keys and wallet state.
pub const MAX_SIMULATOR_ACCOUNTS: u64 = 8_192;
const RELOAD_INTERVAL: Duration = Duration::from_secs(1);
const MAX_SIGNING_WORKERS: usize = 64;
const MAX_SETTINGS_BYTES: u64 = 1_024;
const REBROADCAST_AFTER_INTERVALS: u64 = 6;
const KEEP_NONCES: u64 = 16;

/// Simulator settings are local to one process and independent of genesis.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SimulatorConfig {
    /// Stable and unique among instances sharing this chain.
    pub id: u32,
    pub num_accounts: usize,
    /// A live load file overrides the startup count and pacing.
    pub settings: Option<PathBuf>,
}

impl Default for SimulatorConfig {
    fn default() -> Self {
        Self {
            id: 0,
            num_accounts: 256,
            settings: None,
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    #[serde(rename = "active_accounts")]
    num_active_accounts: usize,
    target_tps: f64,
    #[serde(default = "default_signing_workers")]
    signing_workers: usize,
}

const fn default_signing_workers() -> usize {
    1
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Load {
    signing_workers: usize,
    num_active_accounts: usize,
    interval: Duration,
}

impl Load {
    fn new(
        num_active_accounts: usize,
        interval: Duration,
        signing_workers: usize,
    ) -> io::Result<Self> {
        if !(1..=MAX_SIGNING_WORKERS).contains(&signing_workers) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("signing_workers must be 1 to {MAX_SIGNING_WORKERS}"),
            ));
        }
        if num_active_accounts == 1
            || !u64::try_from(num_active_accounts)
                .is_ok_and(|count| count <= MAX_SIMULATOR_ACCOUNTS)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("active_accounts must be 0 or 2 to {MAX_SIMULATOR_ACCOUNTS}"),
            ));
        }
        Ok(Self {
            signing_workers,
            num_active_accounts,
            interval: if interval.is_zero() {
                Duration::ZERO
            } else {
                interval.max(MIN_PAYMENT_INTERVAL)
            },
        })
    }

    fn read(path: &Path) -> io::Result<Self> {
        File::open(path).and_then(Self::from_file).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("simulator settings {}: {error}", path.display()),
            )
        })
    }

    fn from_file(file: File) -> io::Result<Self> {
        let mut bytes = Vec::new();
        file.take(MAX_SETTINGS_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() > usize::try_from(MAX_SETTINGS_BYTES).expect("settings fit in memory") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "simulator settings too large",
            ));
        }
        let Settings {
            num_active_accounts,
            target_tps,
            signing_workers,
        } = serde_json::from_slice(&bytes)?;
        // Only the local pacing timer uses fractional seconds.
        let interval = if target_tps == 0.0 {
            Duration::ZERO
        } else if (0.001..=100.0).contains(&target_tps) {
            Duration::from_secs_f64(target_tps.recip())
        } else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "target_tps must be 0 or 0.001 to 100",
            ));
        };
        Self::new(num_active_accounts, interval, signing_workers)
    }

    /// One turn of the signing loop. A full queue leaves the deadline due so
    /// the first completion can refill a slot without waiting another tick.
    fn start_if_due(
        self,
        next_send: &mut Instant,
        now: Instant,
        num_signing: usize,
        start: impl FnOnce() -> bool,
    ) {
        if now >= *next_send && num_signing < self.signing_workers {
            *next_send = self.next_send(*next_send, now, start());
        }
    }

    fn next_send(self, deadline: Instant, now: Instant, started: bool) -> Instant {
        if !started {
            return now + self.interval.min(RELOAD_INTERVAL);
        }
        // Keep the cadence across timer jitter, but never catch up a missed tick
        // with a second immediate start when several signing slots free up.
        let next = deadline + self.interval;
        if next <= now {
            return now + self.interval;
        }
        next
    }

    fn paused(self) -> bool {
        self.num_active_accounts == 0 || self.interval.is_zero()
    }
}

pub(crate) struct Simulator {
    pub(crate) wallet: SharedWallet,
    pub(crate) task: JoinHandle<()>,
    load: Arc<Mutex<Load>>,
}

impl Simulator {
    pub(crate) fn stats(&self) -> WalletStats {
        let mut stats = wallet_loop::stats(&self.wallet);
        stats.num_accounts = self
            .load
            .lock()
            .expect("the load lock is never poisoned")
            .num_active_accounts;
        stats
    }

    pub(crate) fn payment_interval(&self) -> Duration {
        let load = *self.load.lock().expect("the load lock is never poisoned");
        if load.paused() {
            Duration::ZERO
        } else {
            load.interval
        }
    }
}

pub(crate) struct Workload {
    params: ChainParams,
    config: SimulatorConfig,
    load: Load,
    payments: FakePayments,
    funding: Funding,
    routing: Routing,
}

impl Workload {
    pub(crate) fn new(
        config: &DevnetConfig,
        interval: Duration,
        accounts: &FundedAccounts,
    ) -> io::Result<Self> {
        let load = match &config.simulator.settings {
            Some(path) => Load::read(path)?,
            None => Load::new(
                config.simulator.num_accounts,
                interval,
                default_signing_workers(),
            )?,
        };
        let payments = FakePayments::new(config.seed, config.params.min_price).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "the worker balance cannot cover the first simulator cycle at this minimum price",
            )
        })?;
        Ok(Self {
            params: config.params,
            config: config.simulator.clone(),
            load,
            payments,
            funding: Funding::new(
                accounts.shared_key(SIMULATOR_SOURCE),
                config.params,
                config.simulator.id,
            ),
            routing: if config.split_accounts {
                Routing::OnePeerPerAccount
            } else {
                Routing::AllPeers
            },
        })
    }

    pub(crate) fn spawn(self, handle: NodeHandle) -> Simulator {
        let wallet = Arc::new(Mutex::new(Wallet::new(
            [],
            WalletConfig {
                network: self.params.network,
                // The local rebroadcast timer need never fire on overflow.
                rebroadcast_after_secs: REBROADCAST_AFTER_INTERVALS
                    .saturating_mul(self.params.block_interval_secs),
                keep_nonces: KEEP_NONCES,
            },
        )));
        let load = Arc::new(Mutex::new(self.load));
        let task = tokio::spawn({
            let wallet = Arc::clone(&wallet);
            let load = Arc::clone(&load);
            async move {
                if let Err(error) = self.run(&handle, wallet, load).await {
                    warn!(target: "devnet::tx_simulator", %error, "simulator stopped");
                }
            }
        });
        Simulator { wallet, task, load }
    }

    async fn run(
        mut self,
        handle: &NodeHandle,
        wallet: SharedWallet,
        load: Arc<Mutex<Load>>,
    ) -> Result<(), ServiceStopped> {
        let mut driver = WalletLoop::new(Arc::clone(&wallet), self.routing);
        let mut workers = FundedAccounts::default();
        let mut growth = None;
        let mut next_reload = Instant::now() + RELOAD_INTERVAL;
        let mut next_send = Instant::now();
        let mut reconciled = None;
        loop {
            // At capacity, wake on completion or reload. A past send deadline must not spin.
            let deadline = if driver.num_signing() >= self.load.signing_workers {
                next_reload
            } else {
                next_send.min(next_reload)
            };
            let completion = tokio::select! {
                result = driver.next_signature(), if driver.num_signing() > 0 => result?,
                () = tokio::time::sleep_until(deadline) => None,
            };
            if Instant::now() >= next_reload {
                next_reload = Instant::now() + RELOAD_INTERVAL;
                if let Some(path) = &self.config.settings {
                    match Load::read(path) {
                        Ok(updated) if updated != self.load => {
                            self.load = updated;
                            *load.lock().expect("the load lock is never poisoned") = updated;
                            info!(target: "devnet::tx_simulator", ?updated, "simulator load changed");
                            reconciled = None;
                            next_send = Instant::now();
                        }
                        Ok(_) => {}
                        Err(error) => {
                            warn!(target: "devnet::tx_simulator", %error, "keeping previous simulator load")
                        }
                    }
                }
            }
            if growth.as_ref().is_some_and(JoinHandle::is_finished) {
                let task = growth.take().expect("the derivation just finished");
                let (expanded, additions) = task.await.map_err(|_| ServiceStopped)?;
                workers = expanded;
                wallet
                    .lock()
                    .expect("the wallet lock is never poisoned")
                    .extend(additions);
                reconciled = None;
            }
            if !self.load.paused()
                && growth.is_none()
                && self.load.num_active_accounts > workers.len()
            {
                let params = self.params;
                let instance = self.config.id;
                let count = self.load.num_active_accounts;
                let mut deriving = std::mem::take(&mut workers);
                growth = Some(tokio::task::spawn_blocking(move || {
                    let first = deriving.len();
                    deriving.extend_workers(&params, instance, count);
                    let additions = deriving.wallet_accounts_from(first);
                    for (account, payer) in (first..count).zip(&additions) {
                        if let Some(recovery_key) = payer.recovery_key() {
                            info!(target: "devnet::tx_simulator", account, address = %payer.address(),
                                recovery_public_key = %Digest(recovery_key.public_key().as_bytes().try_into().expect("32-byte public key")),
                                nonce = *RECOVERY_NONCE, "the transaction simulator recovers this account by its guardian");
                        }
                    }
                    (deriving, additions)
                }));
            }
            if self.load.paused() {
                next_send = next_reload;
            }
            let Some(head) = driver.refresh(handle).await? else {
                if completion.is_some() {
                    warn!(target: "devnet::tx_simulator", "discarding signing result: node not ready");
                }
                next_send = Instant::now() + RELOAD_INTERVAL;
                reconciled = None;
                continue;
            };
            if self.load.paused() {
                if completion.is_some() {
                    info!(target: "devnet::tx_simulator", "discarding signing result: simulator paused");
                }
                continue;
            }
            if reconciled != Some(head) {
                let missing_credits = {
                    let wallet = wallet.lock().expect("the wallet lock is never poisoned");
                    let num_active_accounts =
                        self.load.num_active_accounts.min(wallet.num_accounts());
                    let missing_credits: Vec<_> = (0..num_active_accounts)
                        .filter_map(|index| {
                            let amount = missing_credit(wallet.record(index), WORKER_BALANCE)?;
                            Some((
                                index,
                                Transfer {
                                    recipient: wallet.address(index),
                                    amount,
                                },
                            ))
                        })
                        .collect();
                    let num_ready_accounts = missing_credits
                        .first()
                        .map_or(num_active_accounts, |(index, _)| *index);
                    self.payments.recipients = (0..num_ready_accounts)
                        .map(|index| wallet.address(index))
                        .collect();
                    missing_credits
                };
                if !missing_credits.is_empty() {
                    self.funding.submit(handle, head, &missing_credits).await?;
                }
                reconciled = Some(head);
            }
            let num_ready_accounts = self.payments.recipients.len();
            if let Some(completion) = completion {
                driver
                    .submit(handle, completion, num_ready_accounts)
                    .await?;
            }
            self.load
                .start_if_due(&mut next_send, Instant::now(), driver.num_signing(), || {
                    num_ready_accounts >= 2
                        && driver.start_signing(&mut self.payments, num_ready_accounts)
                });
        }
    }
}

#[cfg(test)]
#[path = "simulator_test.rs"]
mod simulator_test;
