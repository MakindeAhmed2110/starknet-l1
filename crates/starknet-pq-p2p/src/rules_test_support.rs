use super::*;

pub(crate) const TEST_CHAIN_ID: ChainId = ChainId(0x5350);

/// Rules for tests: the easiest target, a reward of a million.
pub(crate) fn rules() -> FixedTargetRules {
    FixedTargetRules {
        chain_id: TEST_CHAIN_ID,
        target: CompactTarget::EASIEST,
        reward: Amount(1_000_000),
    }
}
