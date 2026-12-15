//! Block templates (design §6): the header a miner mines, and how its
//! transactions are chosen.

use core::cmp::Reverse;
use ledger_core::{GasAmount, GasPrice};

use crate::block::BlockHeader;
use crate::hash::{Address, BlockHash, Digest, TxHash};
use crate::storage::ChainTip;
use crate::tx_list_entry::TxListEntry;
use crate::units::Height;
use starknet_pq_pow::compact_target::CompactTarget;

/// The next block a producer wants mined: the header, and the transaction list the header's
/// commitment covers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Template {
    pub height: Height,
    pub header: BlockHeader,
    /// Each transaction's ID with the key hashes of the copy the block holds.
    pub tx_list: Vec<TxListEntry>,
}

/// The part of a template that takes work to find: the commitment to the outcomes of the
/// block's release phase, the block's gas and its priority fees, all found by running the
/// phase and then the ordered transactions from the parent's state at the block's timestamp,
/// and the root of the transaction list. A template for the same parent, the same transactions and a
/// timestamp in the same cell of the time grid has the same content, whoever it pays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockContent {
    pub gas: GasAmount,
    pub tx_list_commitment: Digest,
    pub release_commitment: Digest,
    /// What the block's transactions pay its reward address above the block reward (design
    /// §6.4): the sum over them of gas times priority fee. A selection whose sum would pass
    /// `u128::MAX` is not a block: the transaction that would take it there is left out
    /// ([`crate::executor::Executor::block_fields`]).
    pub priority_fees: u128,
}

impl Template {
    /// Whether `other` is the same block up to its `timestamp`.
    pub fn same_block(&self, other: &Self) -> bool {
        self.tx_list == other.tx_list
            && Self::fixed_fields(&self.header) == Self::fixed_fields(&other.header)
    }

    fn fixed_fields(header: &BlockHeader) -> BlockHeader {
        BlockHeader {
            timestamp: 0,
            ..*header
        }
    }
}

/// The last block a producer worked out, kept so that the same block is not executed again
/// (`docs/agents/ACCOUNT_TX_DESIGN.md`, 4.5): what the block holds and what its header
/// carries, and none of the state. Two blocks on the same parent, from the same selection,
/// stamped after the parent and in the same cell of the network's time grid hold the same
/// transactions, have the same gas and commit to the same release outcomes. Each time a rule
/// compares a block's timestamp against is the start of a cell (a due time with a delay,
/// which [`ledger_core::TimeGrid::due`] rounds up to the grid), at most the parent's timestamp
/// (a due time with no delay, of a request in an earlier block: that block's time, not
/// rounded), or the block's own timestamp (a due time with no delay, of a request in the block
/// itself, in force at once), so both timestamps fall on the same side of each.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuiltBlock {
    /// The tip the block extends.
    pub parent: BlockHash,
    /// The pool transactions the block was selected from, in the order of selection, without
    /// those that failed in it.
    pub selection: Vec<TxHash>,
    /// The cell of the time grid the block was stamped in ([`ledger_core::TimeGrid::cell`]).
    pub grid_cell: u64,
    /// The transactions of `selection` the block holds, in order: all but those left out
    /// without failing, which are the first that did not fit its gas with every one after it,
    /// and any whose priority fee would overflow the block's sum of priority fees. Each is
    /// listed with the key hashes of the copy the block was worked out with.
    pub tx_list: Vec<TxListEntry>,
    pub content: BlockContent,
}

impl BuiltBlock {
    /// The transaction list and the content of a block on `parent` selected from `selection`,
    /// in this order, and stamped in `grid_cell`, if this is that block; `None` for any other.
    pub fn block_for(
        &self,
        parent: BlockHash,
        selection: &[TxHash],
        grid_cell: u64,
    ) -> Option<(&[TxListEntry], BlockContent)> {
        (self.parent == parent && self.selection == selection && self.grid_cell == grid_cell)
            .then_some((self.tx_list.as_slice(), self.content))
    }
}

/// A mature pool transaction that is eligible for the block (its `price` is at least the
/// block's base price), offered to the template (design §6.2). The pool holds one transaction
/// per sender, each valid on the tip's state, so any selection of candidates passes the Nonce
/// and Balance rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TemplateCandidate {
    pub tx_id: TxHash,
    /// Its gas at the tip's state, which bounds the selection. Its gas inside the block is
    /// found by executing the selection.
    pub gas: GasAmount,
    /// What it pays the producer per unit of gas in this block.
    pub priority_fee: GasPrice,
    /// Seconds since the Unix epoch.
    pub first_seen: u64,
}

/// What every block candidate of one template shares (design §6.1): the block up to whom it
/// pays. A candidate is this with a reward address ([`SharedTemplate::header`]), so a candidate
/// for another address costs one header hash: the transactions are neither chosen nor executed
/// again. The timestamp is shared too: which delayed transfers a block releases, and what its
/// transactions do, depend on the block's time, so a block stamped at another time would need
/// them executed again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SharedTemplate {
    /// The height of the block: one above its parent's.
    pub height: Height,
    /// The tip the block extends.
    pub parent_hash: BlockHash,
    /// When the block is stamped, in seconds since the Unix epoch.
    pub timestamp: u64,
    /// The block's transactions, in the order `content` was found for, each with the key
    /// hashes of the block's copy.
    pub tx_list: Vec<TxListEntry>,
    /// The release commitment, the gas and the priority fees of the block's release phase and
    /// then `tx_list`, run in order on the parent's state at `timestamp`, and the root of the
    /// list.
    pub content: BlockContent,
    /// The base price of the parent's child, per unit of gas.
    pub base_price: u64,
    /// The target of the parent's child.
    pub difficulty_target: CompactTarget,
}

impl SharedTemplate {
    /// The shared part of the templates on `parent` stamped `timestamp`, in seconds since the
    /// Unix epoch, that hold `tx_list`, in this order, whose `content` is that of `parent`,
    /// `tx_list` and `timestamp`: computed, or taken from the block last worked out for the
    /// same parent and selection in the same cell of the time grid ([`BuiltBlock::block_for`]).
    pub fn new(
        parent: ChainTip,
        base_price: u64,
        difficulty_target: CompactTarget,
        timestamp: u64,
        tx_list: Vec<TxListEntry>,
        content: BlockContent,
    ) -> Self {
        Self {
            height: parent.height + 1,
            parent_hash: parent.hash,
            timestamp,
            tx_list,
            content,
            base_price,
            difficulty_target,
        }
    }

    /// The header of the candidate that pays `reward_address`.
    pub fn header(&self, reward_address: Address) -> BlockHeader {
        BlockHeader {
            parent_hash: self.parent_hash,
            tx_list_commitment: self.content.tx_list_commitment,
            release_commitment: self.content.release_commitment,
            gas: self.content.gas,
            base_price: self.base_price,
            reward_address,
            timestamp: self.timestamp,
            difficulty_target: self.difficulty_target,
        }
    }

    /// The template of the candidate that pays `reward_address`.
    pub fn into_template(self, reward_address: Address) -> Template {
        Template {
            height: self.height,
            header: self.header(reward_address),
            tx_list: self.tx_list,
        }
    }
}

/// Picks transactions for a block: highest priority fee first (the priority fees are the
/// producer's income beyond the constant reward), then earliest `first_seen` (design §6.2,
/// *policy*), each at most once, skipping any that would exceed `block_gas_limit` or `max_txs`.
/// Returns the transactions in selection order and the sum of their gas at the tip's state,
/// which the selection is bounded by: the block's own is found by executing them in this order.
pub fn select_transactions(
    mut candidates: Vec<TemplateCandidate>,
    block_gas_limit: GasAmount,
    max_txs: usize,
) -> (Vec<TxHash>, GasAmount) {
    candidates.sort_by_key(|candidate| {
        (
            Reverse(candidate.priority_fee),
            candidate.first_seen,
            candidate.tx_id,
        )
    });
    candidates.dedup_by_key(|candidate| candidate.tx_id);
    let mut selected = Vec::new();
    let mut gas = GasAmount(0);
    for candidate in candidates {
        if selected.len() >= max_txs {
            break;
        }
        let Some(gas_with) = gas.checked_add(candidate.gas) else {
            continue;
        };
        if gas_with > block_gas_limit {
            continue;
        }
        gas = gas_with;
        selected.push(candidate.tx_id);
    }
    (selected, gas)
}

#[cfg(test)]
#[path = "producer_test.rs"]
mod tests;
