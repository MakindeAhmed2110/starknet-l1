//! The task that drives a [`Wallet`] against a running node: it reads the accounts from the
//! node's state, sends orders at a steady rate, and announces again what is not
//! included.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ledger_core::transaction_kinds::Transaction;
use ledger_core::{AccountRecord, Address, ConfigInForce, ConfigRowError, TxHash};
use starknet_pq_net::service::{NodeHandle, ServiceStopped};
use starknet_pq_p2p::hash::BlockHash;
use starknet_pq_p2p::node::{Placement, SubmitOutcome};
use starknet_pq_p2p::transfer_status::{DelayedStatus, DelayedStatusError};
use starknet_pq_p2p::units::PeerId;
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};

use crate::wallet::{Order, OrderError, TransferEnd, Wallet, WalletStats, WalletTimings};

/// What the wallet sends next from an account.
pub trait OrderSource: Send + 'static {
    /// The order of account `account` at `nonce`, the nonce its transaction will carry.
    fn next_order(&mut self, account: usize, nonce: u64) -> Order;

    /// Whether the order of account `account` at `nonce` is sent as soon as the account may
    /// send one, ahead of the accounts whose turn comes first: one that must reach a block soon
    /// after the account's previous transaction, such as a change that cancels the delayed
    /// transfer before it. None is, unless the source says so. An urgent order that was not
    /// sent at its nonce waits its turn there like any other.
    fn is_urgent(&self, _account: usize, _nonce: u64) -> bool {
        false
    }
}

impl<F, O> OrderSource for F
where
    F: FnMut(usize, u64) -> O + Send + 'static,
    O: Into<Order>,
{
    fn next_order(&mut self, account: usize, nonce: u64) -> Order {
        self(account, nonce).into()
    }
}

/// Which peers the wallet announces a transaction to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Routing {
    /// Every peer that keeps a pool.
    AllPeers,
    /// One peer per account: the accounts are dealt out over the connected pool peers, in
    /// address order, and an account's transactions are announced to its peer alone. The other
    /// peers learn them from that one. When a peer connects or goes away the accounts are
    /// dealt out again over the peers that are there.
    OnePeerPerAccount,
}

/// The peer account `account` announces to among `peers`, the connected pool peers in address
/// order.
fn peer_of(account: usize, peers: &[(PeerId, SocketAddr)]) -> Option<PeerId> {
    (!peers.is_empty()).then(|| peers[account % peers.len()].0)
}

/// Hands `transaction` of account `account` to the node and has it announced as `routing`
/// says, also if the peers were told before.
async fn announce(
    handle: &NodeHandle,
    routing: Routing,
    account: usize,
    transaction: Transaction,
) -> Result<SubmitOutcome, ServiceStopped> {
    if routing == Routing::OnePeerPerAccount
        && let Some(peer) = peer_of(account, &handle.pool_peers().await?)
    {
        return handle.submit_transaction_to(transaction, peer).await;
    }
    let tx_id = transaction.tx_hash();
    // The node may have dropped it; hand it over again, then announce it.
    let outcome = handle.submit_transaction(transaction).await?;
    handle.rebroadcast_transaction(tx_id).await?;
    Ok(outcome)
}

/// A wallet shared between its loop and whoever reads its figures.
pub type SharedWallet = Arc<Mutex<Wallet>>;

/// The figures of `wallet` now.
pub fn stats(wallet: &SharedWallet) -> WalletStats {
    lock(wallet).stats()
}

/// How long the transactions of `wallet` took so far.
pub fn timings(wallet: &SharedWallet) -> WalletTimings {
    lock(wallet).timings().clone()
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// Every `interval`, check the chain tip and refresh account records if it changed.
/// With peers connected, reannounce transactions that are due and send at most one
/// new order from an account that may send one ([`next_sender`]). `routing` selects the recipients
/// of each announcement.
///
/// An increase in peer count makes all pending transactions due for reannouncement.
/// The task ends when the node stops.
pub fn spawn(
    handle: NodeHandle,
    wallet: SharedWallet,
    mut orders: impl OrderSource,
    interval: Duration,
    routing: Routing,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        info!(
            target: "wallet",
            accounts = lock(&wallet).num_accounts(),
            interval_ms = u64::try_from(interval.as_millis()).unwrap_or(u64::MAX),
            "wallet started"
        );
        let mut ticker = tokio::time::interval(interval);
        let mut next_account = 0usize;
        let mut failed_at = vec![None; lock(&wallet).num_accounts()];
        let mut num_peers = 0usize;
        let mut refreshed_at_tip = None;
        loop {
            ticker.tick().await;
            if refresh(&handle, &wallet, &mut refreshed_at_tip)
                .await
                .is_err()
            {
                break;
            }
            let Ok(num_peers_now) = handle.num_peers().await else {
                break;
            };
            let more_peers = num_peers_now > num_peers;
            if num_peers_now == 0 && num_peers > 0 {
                warn!(target: "wallet", "no peer: payments paused");
            } else if num_peers_now > 0 && num_peers == 0 {
                info!(target: "wallet", peers = num_peers_now, "connected: payments running");
            }
            num_peers = num_peers_now;
            if num_peers == 0 {
                continue;
            }
            if more_peers {
                lock(&wallet).announce_pending_again();
            }
            let now = now_secs();
            let due = lock(&wallet).due_rebroadcasts(now);
            for (account, transaction) in due {
                let tx_id = transaction.tx_hash();
                if announce(&handle, routing, account, transaction)
                    .await
                    .is_err()
                {
                    return;
                }
                info!(target: "wallet", tx_id = %short(tx_id), "transaction announced again");
            }

            // One order per round.
            let sender = next_sender(&lock(&wallet), &orders, next_account, &failed_at);
            let Some(sender) = sender else {
                continue;
            };
            let account = sender.account;
            if !sender.urgent {
                next_account = (account + 1) % lock(&wallet).num_accounts();
            }
            let nonce = *lock(&wallet).record(account).nonce;
            let order = orders.next_order(account, nonce);
            let unsigned = match lock(&wallet).prepare(account, order) {
                Ok(unsigned) => unsigned,
                Err(OrderError::Busy) => continue,
                Err(error) => {
                    failed_at[account] = Some(nonce);
                    warn!(target: "wallet", account, %error, "order not sent");
                    continue;
                }
            };
            // Signing takes long enough under the hash-based schemes to keep it off the async
            // workers, and outside the wallet's lock, which the status reads take.
            let signed = tokio::task::spawn_blocking(move || {
                let started = Instant::now();
                let signed = unsigned.sign();
                (signed, started.elapsed())
            });
            let signed = match signed.await {
                Ok((Ok(signed), signing_time)) => {
                    lock(&wallet).record_signing(signing_time);
                    signed
                }
                Ok((Err(error), _)) => {
                    failed_at[account] = Some(nonce);
                    warn!(target: "wallet", account, %error, "order not sent");
                    continue;
                }
                Err(_) => break,
            };
            let transaction = signed.transaction.clone();
            let tx_id = transaction.tx_hash();
            let tx_nonce = signed.nonce;
            // Sent now, not at the start of the round: signing and the announcements before
            // it took time that is not this transaction's wait for a block.
            lock(&wallet).record_sent(account, signed, now_secs());
            match announce(&handle, routing, account, transaction).await {
                Ok(outcome) if node_holds(outcome) => {
                    debug!(target: "wallet", account, %tx_id, ?outcome, "transaction sent");
                }
                Ok(outcome) => {
                    failed_at[account] = Some(nonce);
                    lock(&wallet).forget(account, tx_nonce);
                    warn!(target: "wallet", account, %tx_id, ?outcome, "the node did not take the transaction");
                }
                Err(_) => break,
            }
        }
        info!(target: "wallet", "wallet stopped");
    })
}

/// The account a round sends an order from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Sender {
    account: usize,
    /// Whether its order is urgent ([`OrderSource::is_urgent`]): it does not take the turn of
    /// the round robin.
    urgent: bool,
}

/// The account that sends the next order, of those that may send one ([`Wallet::may_send`]): the
/// first, by number, whose order is urgent, or else the first from `next_account` on, in
/// turn, wrapping around. `None` when none may send one.
///
/// `failed_at[account]` is the nonce at which the last order of account `account` was not
/// sent, if one was not: the wallet or the node refused it. At that nonce its order is not
/// urgent and waits its turn, so an urgent order that keeps failing does not take every
/// round from the other accounts.
fn next_sender(
    wallet: &Wallet,
    orders: &impl OrderSource,
    next_account: usize,
    failed_at: &[Option<u64>],
) -> Option<Sender> {
    let num_accounts = wallet.num_accounts();
    let may_send = |account: &usize| wallet.may_send(*account);
    let urgent = (0..num_accounts).filter(may_send).find(|account| {
        let nonce = *wallet.record(*account).nonce;
        failed_at[*account] != Some(nonce) && orders.is_urgent(*account, nonce)
    });
    if let Some(account) = urgent {
        return Some(Sender {
            account,
            urgent: true,
        });
    }
    (0..num_accounts)
        .map(|offset| (next_account + offset) % num_accounts)
        .find(may_send)
        .map(|account| Sender {
            account,
            urgent: false,
        })
}

/// Whether the node has the transaction after this answer to its submission: in the pool,
/// waiting behind another transaction of the account at the same nonce, or already in a block.
/// It is then still the account's live transaction, which the wallet tracks until its nonce
/// is used.
fn node_holds(outcome: SubmitOutcome) -> bool {
    match outcome {
        SubmitOutcome::Placed(Placement::Pool | Placement::Waiting)
        | SubmitOutcome::AlreadyIncluded => true,
        SubmitOutcome::Placed(Placement::Refused(_))
        | SubmitOutcome::InvalidSignature
        | SubmitOutcome::NeverIncludable => false,
    }
}

/// The first 12 hex digits of a transaction ID.
fn short(tx_id: impl core::fmt::Display) -> String {
    let mut text = tx_id.to_string();
    text.truncate(12);
    text
}

fn lock(wallet: &SharedWallet) -> std::sync::MutexGuard<'_, Wallet> {
    wallet.lock().expect("the wallet lock is never poisoned")
}

/// Reads the account records of `wallet` from `node`, each with its config in force, if its
/// tip changed since `refreshed_at_tip`, then follows the wallet's delayed transfers. A record
/// and its config are read in one turn of the node, so a change the record shows included is
/// in the config, pending while it is not due, and holds the account
/// ([`Wallet::observe_config`]). The tip's hash is read before the records: if the tip moves
/// during the reads, the next round sees a different hash and refreshes the records again. An
/// account whose config in force the node cannot give, because its row breaks its own rules,
/// keeps the config the wallet last saw, and a warning says why.
async fn refresh(
    node: &impl NodeReads,
    wallet: &SharedWallet,
    refreshed_at_tip: &mut Option<BlockHash>,
) -> Result<(), ServiceStopped> {
    let tip = node.tip_hash().await?;
    if *refreshed_at_tip == Some(tip) {
        return Ok(());
    }
    let addresses: Vec<_> = {
        let wallet = lock(wallet);
        (0..wallet.num_accounts())
            .map(|account| wallet.address(account))
            .collect()
    };
    let mut readings = Vec::with_capacity(addresses.len());
    for address in addresses {
        readings.push(node.account(address).await?);
    }
    {
        let mut wallet = lock(wallet);
        let now = now_secs();
        for (account, reading) in readings.into_iter().enumerate() {
            wallet.observe(account, reading.record, now);
            match reading.config_in_force {
                Ok(config_in_force) => wallet.observe_config(account, config_in_force),
                Err(error) => {
                    warn!(target: "wallet", account, %error, "no config in force of an account");
                }
            }
        }
    }
    follow_releases(node, wallet).await?;
    *refreshed_at_tip = Some(tip);
    Ok(())
}

/// What the node's state says of an account at its tip.
pub(crate) struct AccountReading {
    pub record: AccountRecord,
    /// The account's config in force at the tip's timestamp, with its pending change while
    /// that change is not due there: `None` for an account that set no definition, and an
    /// error for a row that gives no config in force.
    pub config_in_force: Result<Option<ConfigInForce>, ConfigRowError>,
}

/// What the wallet reads from its node: the tip and the accounts' records with their configs
/// in force, and what became of its delayed transfers.
pub(crate) trait NodeReads {
    /// The hash of the node's tip ([`NodeHandle::tip`]).
    async fn tip_hash(&self) -> Result<BlockHash, ServiceStopped>;

    /// The record of `address` at the node's tip, with its config in force there, both read
    /// in one turn of the node ([`NodeHandle::account_at_tip`]).
    async fn account(&self, address: Address) -> Result<AccountReading, ServiceStopped>;

    /// [`NodeHandle::delayed_statuses`]: where the delayed transfer requested by each of
    /// `tx_ids` stands, in their order, in one round trip.
    async fn delayed_statuses(
        &self,
        tx_ids: Vec<TxHash>,
    ) -> Result<Vec<Result<Option<DelayedStatus>, DelayedStatusError>>, ServiceStopped>;
}

impl NodeReads for NodeHandle {
    async fn tip_hash(&self) -> Result<BlockHash, ServiceStopped> {
        Ok(self.tip().await?.hash)
    }

    async fn account(&self, address: Address) -> Result<AccountReading, ServiceStopped> {
        let at_tip = self.account_at_tip(address).await?;
        Ok(AccountReading {
            record: at_tip.record,
            config_in_force: at_tip
                .config
                .map(|config| config.map(|config| config.in_force)),
        })
    }

    async fn delayed_statuses(
        &self,
        tx_ids: Vec<TxHash>,
    ) -> Result<Vec<Result<Option<DelayedStatus>, DelayedStatusError>>, ServiceStopped> {
        NodeHandle::delayed_statuses(self, tx_ids).await
    }
}

/// Asks `node` what became of every delayed transfer `wallet` follows, and has the wallet take
/// the answers in: one round trip a refresh, however many it follows. A transfer whose status
/// the node cannot give, because its status index breaks its own rules, stays as the wallet
/// last saw it, and a warning says why.
async fn follow_releases(
    node: &impl NodeReads,
    wallet: &SharedWallet,
) -> Result<(), ServiceStopped> {
    let followed = lock(wallet).followed_transfers();
    if followed.is_empty() {
        return Ok(());
    }
    let tx_ids = followed.iter().map(|(_, _, tx_id)| *tx_id).collect();
    let statuses = node.delayed_statuses(tx_ids).await?;
    assert_eq!(
        statuses.len(),
        followed.len(),
        "the node answers for every transfer it is asked about"
    );
    for ((account, nonce, tx_id), status) in followed.into_iter().zip(statuses) {
        let status = match status {
            Ok(status) => status,
            Err(error) => {
                warn!(target: "wallet", account, tx = %tx_id, %error, "no status of a delayed transfer");
                continue;
            }
        };
        match lock(wallet).observe_release(account, nonce, status) {
            Some(TransferEnd::Released) => {
                debug!(target: "wallet", account, tx = %tx_id, "delayed transfer released");
            }
            Some(TransferEnd::Dropped) => {
                let state = status.map(|status| status.state);
                info!(target: "wallet", account, tx = %tx_id, state = ?state, "delayed transfer dropped");
            }
            None => {}
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "wallet_loop_test.rs"]
mod tests;
