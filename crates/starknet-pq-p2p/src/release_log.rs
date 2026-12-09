//! The release outcomes of the top blocks of the current chain, by the transfer each is of: what
//! a wallet on the node reads to follow a delayed transfer from its inclusion to its release or
//! its drop (`docs/agents/ACCOUNT_TX_DESIGN.md`, 5.3, stage 5).
//!
//! Kept in memory, for the top [`RELEASE_LOG_BLOCKS`] blocks of the current chain that the node
//! connected: a restart starts it empty, and the outcomes of a deeper block are forgotten. Up
//! to [`RELEASE_LOG_BLOCKS`] blocks below those are set aside, and a block that leaves the chain
//! brings the last of them back, so that a reorg, or one the node undid when a block of the new
//! branch failed, leaves the log answering for the top blocks it answered for. It decides
//! nothing; a persistent index of outcomes is the API's (stage 6).

use std::collections::{HashMap, VecDeque};

use crate::hash::{BlockHash, TxHash};
use crate::release_outcome::{ReleaseEffect, ReleaseOutcome};

/// How many blocks at the top of the current chain the log answers for, and how many more
/// below them it sets aside. A local bound on a cache: a transfer whose outcome is deeper reads
/// as having none.
pub const RELEASE_LOG_BLOCKS: usize = 1_024;

/// One outcome of a delayed transfer: what the release phase of `block_hash` did with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoggedRelease {
    pub block_hash: BlockHash,
    pub effect: ReleaseEffect,
}

/// The outcomes of a top segment of the current chain: up to [`RELEASE_LOG_BLOCKS`] of the
/// blocks the node connected, each still on the chain, and below them up to as many set aside.
#[derive(Debug, Default)]
pub struct ReleaseLog {
    /// The blocks the log answers for, oldest first.
    blocks: VecDeque<LoggedBlock>,
    /// The blocks right below `blocks` on the current chain, oldest first: the ones the bound
    /// took out of `blocks`, up to [`RELEASE_LOG_BLOCKS`] of them. Empty whenever `blocks` is
    /// short of the bound: a block set aside comes back before `blocks` gets shorter.
    set_aside: VecDeque<LoggedBlock>,
    /// The outcomes of each transfer in `blocks`, oldest first.
    by_transfer: HashMap<TxHash, Vec<LoggedRelease>>,
}

/// A block of the log, with the outcomes its release phase gave.
#[derive(Debug)]
struct LoggedBlock {
    block_hash: BlockHash,
    outcomes: Vec<ReleaseOutcome>,
}

impl ReleaseLog {
    /// `block_hash` joined the current chain as its tip, and its release phase gave
    /// `outcomes`. Once the log answers for more than [`RELEASE_LOG_BLOCKS`] blocks, the
    /// oldest is set aside, and the oldest set aside past that many is forgotten.
    pub fn connected(&mut self, block_hash: BlockHash, outcomes: &[ReleaseOutcome]) {
        let block = LoggedBlock {
            block_hash,
            outcomes: outcomes.to_vec(),
        };
        self.answer_for_newest(block);
        if self.blocks.len() > RELEASE_LOG_BLOCKS {
            let oldest = self
                .blocks
                .pop_front()
                .expect("the log holds more blocks than its bound");
            self.forget(&oldest);
            self.set_aside.push_back(oldest);
            if self.set_aside.len() > RELEASE_LOG_BLOCKS {
                // A local bound on a cache: a reorg deeper than the blocks set aside leaves the
                // log answering for fewer blocks, which reads as outcomes it never logged.
                self.set_aside.pop_front();
            }
        }
    }

    /// `block_hash`, the tip, left the current chain: its outcomes are forgotten, and the last
    /// block set aside, the one right below the oldest the log answers for, is answered for
    /// again. A block the log does not keep leaves it as it is: one connected before the node
    /// started, or one forgotten below the blocks set aside, which a reorg that deep reaches
    /// once every block the log kept has left the chain.
    ///
    /// # Panics
    ///
    /// If the log keeps blocks and `block_hash` is not the last one connected: every block
    /// leaves the chain as its tip, so the log's last block is the tip whenever it keeps one.
    pub fn disconnected(&mut self, block_hash: BlockHash) {
        let Some(newest) = self.blocks.back() else {
            return;
        };
        assert_eq!(
            newest.block_hash, block_hash,
            "the release log's last block is the tip that leaves the chain"
        );
        let newest = self.blocks.pop_back().expect("the log keeps a block");
        self.forget(&newest);
        if let Some(restored) = self.set_aside.pop_back() {
            self.answer_for_oldest(restored);
        }
    }

    /// The outcomes of the delayed transfer requested by `tx_id` in the blocks the log answers
    /// for, oldest first: empty when none of them examined it. Only the last can be a release
    /// or a drop.
    pub fn outcomes(&self, tx_id: TxHash) -> &[LoggedRelease] {
        self.by_transfer.get(&tx_id).map_or(&[], Vec::as_slice)
    }

    /// The number of blocks the log answers for.
    pub fn num_blocks(&self) -> usize {
        self.blocks.len()
    }

    /// Answers for `block`, newer than every block the log answers for.
    fn answer_for_newest(&mut self, block: LoggedBlock) {
        for outcome in &block.outcomes {
            self.by_transfer
                .entry(outcome.tx_id)
                .or_default()
                .push(logged(block.block_hash, outcome));
        }
        self.blocks.push_back(block);
    }

    /// Answers for `block`, older than every block the log answers for.
    fn answer_for_oldest(&mut self, block: LoggedBlock) {
        for outcome in block.outcomes.iter().rev() {
            self.by_transfer
                .entry(outcome.tx_id)
                .or_default()
                .insert(0, logged(block.block_hash, outcome));
        }
        self.blocks.push_front(block);
    }

    /// Removes the outcomes of `block` from the ones the log answers with.
    fn forget(&mut self, block: &LoggedBlock) {
        for outcome in &block.outcomes {
            let outcomes = self
                .by_transfer
                .get_mut(&outcome.tx_id)
                .expect("every transfer of a block the log answers for has its outcomes");
            outcomes.retain(|logged| logged.block_hash != block.block_hash);
            if outcomes.is_empty() {
                self.by_transfer.remove(&outcome.tx_id);
            }
        }
    }
}

fn logged(block_hash: BlockHash, outcome: &ReleaseOutcome) -> LoggedRelease {
    LoggedRelease {
        block_hash,
        effect: outcome.effect,
    }
}

#[cfg(test)]
#[path = "release_log_test.rs"]
mod release_log_test;
