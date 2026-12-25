//! The consensus rules of a development network: the devnet's chain ID, a target that is
//! fixed or adjusted and a constant block reward.

use starknet_pq_ledger_core::Amount;
use starknet_pq_p2p::block::BlockHeader;
use starknet_pq_p2p::hash::BlockHash;
use starknet_pq_p2p::rules::ConsensusRules;
use starknet_pq_p2p::storage::StoredHeader;
use starknet_pq_pow::aux_pow::ChainId;
use starknet_pq_pow::compact_target::CompactTarget;

use crate::difficulty_adjustment::DifficultyAdjustment;

/// What the peer protocol defers to on a devnet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DevnetRules {
    pub chain_id: ChainId,
    /// The genesis block's target.
    pub start_target: CompactTarget,
    /// How the target follows the block times; `None` keeps every block at `start_target`.
    pub difficulty_adjustment: Option<DifficultyAdjustment>,
    /// The reward minted per block: constant.
    pub reward: Amount,
}

impl ConsensusRules for DevnetRules {
    fn chain_id(&self) -> ChainId {
        self.chain_id
    }

    fn next_target(
        &self,
        parent: &StoredHeader,
        ancestor: &dyn Fn(BlockHash) -> Option<StoredHeader>,
    ) -> Option<CompactTarget> {
        match &self.difficulty_adjustment {
            Some(difficulty_adjustment) => difficulty_adjustment.next_target(parent, ancestor),
            None => Some(self.start_target),
        }
    }

    fn block_reward(&self, _header: &BlockHeader) -> Amount {
        self.reward
    }
}

#[cfg(test)]
#[path = "devnet_rules_test.rs"]
mod devnet_rules_test;
