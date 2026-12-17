//! The `waiting` cache (design §5.2): verified transactions that are valid on the head's state
//! but are not the pool's choice for their sender, which another producer may include. They
//! are the transaction a replacement pushed out of the pool, and a same-nonce transaction the
//! node verified for another reason (a pending block lists it, or it came back from a reverted
//! block) that did not replace the pool's. One that arrives on its own and misses the
//! replacement margin never gets here: it is refused before its authorization is verified.
//! Memory only, bounded, and short-lived; never a source for the block the node builds.

use std::collections::HashMap;

use crate::hash::{Address, TxHash};
use crate::transaction::Transaction;

/// The cache's bounds (design §4.9: values provisional).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WaitingLimits {
    pub max_txs: usize,
    /// An entry is dropped this long after it was received (`waiting_ttl`).
    pub ttl_secs: u64,
}

/// A waiting transaction, the account it is listed under, and when it was first received
/// (seconds since the Unix epoch).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WaitingTx {
    pub transaction: Transaction,
    /// The account whose transaction this is, as the caller of [`Waiting::insert`] gave it.
    pub sender: Address,
    pub received: u64,
}

/// The waiting transactions by hash, and the hashes of each sender's. Nothing reads them in nonce
/// order: the one caller that takes a sender's transactions sorts them itself.
#[derive(Debug)]
pub struct Waiting {
    limits: WaitingLimits,
    by_hash: HashMap<TxHash, WaitingTx>,
    /// Sender → the hashes of its waiting transactions. A sender with none has no entry.
    by_sender: HashMap<Address, Vec<TxHash>>,
}

impl Waiting {
    pub fn new(limits: WaitingLimits) -> Self {
        Self {
            limits,
            by_hash: HashMap::new(),
            by_sender: HashMap::new(),
        }
    }

    pub const fn limits(&self) -> WaitingLimits {
        self.limits
    }

    pub fn len(&self) -> usize {
        self.by_hash.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_hash.is_empty()
    }

    pub fn contains(&self, tx_hash: TxHash) -> bool {
        self.by_hash.contains_key(&tx_hash)
    }

    pub fn get(&self, tx_hash: TxHash) -> Option<&Transaction> {
        self.by_hash
            .get(&tx_hash)
            .map(|waiting| &waiting.transaction)
    }

    /// Whether `sender` has any waiting transaction.
    pub fn has_sender(&self, sender: Address) -> bool {
        self.by_sender.contains_key(&sender)
    }

    /// Every sender with a waiting transaction, in no particular order.
    pub fn senders(&self) -> impl Iterator<Item = Address> + '_ {
        self.by_sender.keys().copied()
    }

    /// Adds a transaction of account `sender` received at `received`. Returns false if it is
    /// already here or the cache is full. The cache lists it under `sender` and does not read
    /// the sender from the transaction.
    pub fn insert(
        &mut self,
        tx_hash: TxHash,
        transaction: Transaction,
        sender: Address,
        received: u64,
    ) -> bool {
        if self.by_hash.contains_key(&tx_hash) || self.by_hash.len() >= self.limits.max_txs {
            return false;
        }
        self.by_sender.entry(sender).or_default().push(tx_hash);
        self.by_hash.insert(
            tx_hash,
            WaitingTx {
                transaction,
                sender,
                received,
            },
        );
        true
    }

    pub fn remove(&mut self, tx_hash: TxHash) -> Option<WaitingTx> {
        let removed = self.by_hash.remove(&tx_hash)?;
        let sender = removed.sender;
        if let Some(tx_hashes) = self.by_sender.get_mut(&sender) {
            tx_hashes.retain(|waiting_hash| *waiting_hash != tx_hash);
            if tx_hashes.is_empty() {
                self.by_sender.remove(&sender);
            }
        }
        Some(removed)
    }

    /// Removes and returns every waiting transaction of `sender`, in no particular order.
    pub fn take_sender(&mut self, sender: Address) -> Vec<WaitingTx> {
        self.by_sender
            .remove(&sender)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|tx_hash| self.by_hash.remove(&tx_hash))
            .collect()
    }

    /// Drops every entry received before `cutoff` (design §5.3 E6, Age). Returns how many.
    pub fn drop_received_before(&mut self, cutoff: u64) -> usize {
        let old: Vec<TxHash> = self
            .by_hash
            .iter()
            .filter(|(_, waiting)| waiting.received < cutoff)
            .map(|(tx_hash, _)| *tx_hash)
            .collect();
        for tx_hash in &old {
            self.remove(*tx_hash);
        }
        old.len()
    }
}

#[cfg(test)]
#[path = "waiting_test.rs"]
mod tests;
