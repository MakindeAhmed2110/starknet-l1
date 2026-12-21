use super::test_support::rules;
use super::*;
use crate::block::test_support::header;
use crate::storage::BlockStatus;
use crate::units::Height;
use starknet_pq_pow::aux_pow::ChainId;
use starknet_pq_pow::compact_target::CompactTarget;
use starknet_pq_pow::work::Work;

use starknet_pq_ledger_core::GasAmount;

#[test]
fn fixed_target_rules_keep_the_target() {
    let rules = FixedTargetRules {
        target: CompactTarget::from_bits(0x1d00_ffff).unwrap(),
        ..rules()
    };
    let parent = StoredHeader {
        header: header(BlockHash::default(), 0),
        height: Height(0),
        total_work: Work::from(1),
        status: BlockStatus::Stored,
    };
    assert_eq!(
        rules.next_target(&parent, &|_| None),
        Some(CompactTarget::from_bits(0x1d00_ffff).unwrap())
    );
}

#[test]
fn the_reward_is_constant() {
    let rules = rules();
    let block = BlockHeader {
        gas_used: GasAmount(30),
        ..header(BlockHash::default(), 0)
    };
    assert_eq!(rules.block_reward(&block), Amount(1_000_000));
    assert_eq!(
        rules.block_reward(&header(BlockHash::default(), 0)),
        Amount(1_000_000)
    );
}

#[test]
fn fixed_target_rules_name_their_chain() {
    let rules = FixedTargetRules {
        chain_id: ChainId(7),
        ..rules()
    };
    assert_eq!(rules.chain_id(), ChainId(7));
}
