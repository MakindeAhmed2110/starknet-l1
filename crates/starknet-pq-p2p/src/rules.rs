//! Difficulty, merge-mining chain identity and block subsidy.

use crate::block::BlockHeader;
use crate::hash::BlockHash;
use crate::storage::StoredHeader;
use starknet_pq_ledger_core::Amount;
use starknet_pq_pow::aux_pow::ChainId;
use starknet_pq_pow::compact_target::CompactTarget;

/// The consensus rules the peer protocol defers to.
pub trait ConsensusRules {
    /// The ID that fixes this chain's slot in a miner's aux Merkle tree: an AuxPoW is checked
    /// against it ([`starknet_pq_pow::aux_pow::AuxPow::check`]).
    fn chain_id(&self) -> ChainId;

    /// The target a child of `parent` must carry (the Work rule). `ancestor` resolves the
    /// parent's ancestors, for adjustments that look at several blocks. `None` when `ancestor`
    /// does not know a header the rule reads: the target is then unknown, and a header cannot
    /// be judged by it.
    fn next_target(
        &self,
        parent: &StoredHeader,
        ancestor: &dyn Fn(BlockHash) -> Option<StoredHeader>,
    ) -> Option<CompactTarget>;

    /// The reward minted into the header's reward address when the block is applied, on top of
    /// the fees of its transactions (design §6.4).
    fn block_reward(&self, header: &BlockHeader) -> Amount;
}

/// Constant difficulty target and block subsidy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FixedTargetRules {
    pub chain_id: ChainId,
    pub target: CompactTarget,
    /// The reward minted per block (design §6.4): constant.
    pub reward: Amount,
}

impl ConsensusRules for FixedTargetRules {
    fn chain_id(&self) -> ChainId {
        self.chain_id
    }

    fn next_target(
        &self,
        _parent: &StoredHeader,
        _ancestor: &dyn Fn(BlockHash) -> Option<StoredHeader>,
    ) -> Option<CompactTarget> {
        Some(self.target)
    }

    fn block_reward(&self, _header: &BlockHeader) -> Amount {
        self.reward
    }
}

#[cfg(test)]
#[path = "rules_test_support.rs"]
pub(crate) mod test_support;

#[cfg(test)]
#[path = "rules_test.rs"]
mod rules_test;
