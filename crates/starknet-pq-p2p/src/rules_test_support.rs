use super::*;

pub(crate) const TEST_CHAIN_ID: ChainId = ChainId(0x5350);

/// Rules for tests: the easiest target, a constant base price of 1, a reward of a million.
pub(crate) fn rules() -> FixedTargetRules {
    FixedTargetRules {
        chain_id: TEST_CHAIN_ID,
        target: CompactTarget::EASIEST,
        base_price: BasePriceRule::constant(NonZeroGasPrice::MIN),
        reward: Amount(1_000_000),
    }
}
