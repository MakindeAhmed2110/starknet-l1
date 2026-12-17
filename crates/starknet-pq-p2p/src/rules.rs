//! What the design leaves out of scope, as a trait the node is given: the difficulty adjustment
//! and the chain ID of the merge-mined proof of work (design §6.1), the base-price rule and the
//! block reward (design §6.4). A transaction's signature and gas are the ledger crate's.

use std::fmt;

use crate::block::BlockHeader;
use crate::hash::BlockHash;
use crate::storage::StoredHeader;
use ledger_core::{Amount, GasAmount, GasPrice, NonZeroGasPrice};
use ruint::aliases::U256;
use starknet_pq_pow::aux_pow::ChainId;
use starknet_pq_pow::compact_target::CompactTarget;

/// Denominator of the base-price steps: a step of 1000 is a factor of 2 per block.
pub const PRICE_STEP_PER_MILLE: u64 = 1_000;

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

    /// The network rule for block prices and the minimum bid.
    fn base_price_rule(&self) -> &BasePriceRule;

    /// The base price a child of `parent` must carry (the Price rule).
    fn next_base_price(&self, parent: &BlockHeader) -> GasPrice {
        self.base_price_rule()
            .next(parent.gas_used, parent.base_price)
    }

    /// The reward minted into the header's reward address when the block is applied, on top of
    /// the priority fees of its transactions (design §6.4).
    fn block_reward(&self, header: &BlockHeader) -> Amount;
}

/// The base-price update (design §6.1): the price follows the gas of the parent block, up by at
/// most `step_up` when it exceeded `gas_target` and down by at most `step_down` when it fell
/// short, both in [`PRICE_STEP_PER_MILLE`]-ths and scaled by how far the gas went into the room
/// on each side of the target; never below `min_base_price`.
///
/// The formula is over the reals and a price is an integer, so the change is rounded
/// down, and is at least one unit whenever the gas is off the target and the step on that side
/// is not zero (design item 19). Without that unit a price below `1000 / step` would never move.
///
/// Built by [`BasePriceRule::new`], which refuses the parameters design item 19 lists.
/// [`BasePriceRule::next`] computes in 256 bits, so it is exact for every gas and every price.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BasePriceRule {
    block_gas_limit: GasAmount,
    /// The gas a block is expected to use, a fraction of the limit.
    gas_target: GasAmount,
    /// `c↑`, at least `c↓`, so that a surge is priced out faster than a lull is discounted.
    step_up_per_mille: u64,
    /// `c↓`, at most [`PRICE_STEP_PER_MILLE`].
    step_down_per_mille: u64,
    /// `base_price_min`, positive: a producer that fills its own block must lose by it.
    min_base_price: NonZeroGasPrice,
}

impl BasePriceRule {
    /// The rule with its parameters: the block gas limit, the gas target within
    /// it, the steps `c↑` and `c↓` in [`PRICE_STEP_PER_MILLE`]-ths, and the minimum base price.
    ///
    /// # Errors
    ///
    /// Refuses a target above the limit, a down-step above the whole price and an up-step below
    /// the down-step.
    pub fn new(
        block_gas_limit: GasAmount,
        gas_target: GasAmount,
        step_up_per_mille: u64,
        step_down_per_mille: u64,
        min_base_price: NonZeroGasPrice,
    ) -> Result<Self, BasePriceRuleError> {
        if gas_target > block_gas_limit {
            return Err(BasePriceRuleError::TargetAboveLimit {
                gas_target,
                block_gas_limit,
            });
        }
        if step_down_per_mille > PRICE_STEP_PER_MILLE {
            return Err(BasePriceRuleError::StepDownAboveWhole {
                step_down_per_mille,
            });
        }
        if step_up_per_mille < step_down_per_mille {
            return Err(BasePriceRuleError::StepUpBelowStepDown {
                step_up_per_mille,
                step_down_per_mille,
            });
        }
        Ok(Self {
            block_gas_limit,
            gas_target,
            step_up_per_mille,
            step_down_per_mille,
            min_base_price,
        })
    }

    /// A rule that never moves the price: a block carries its parent's base price, or `price`
    /// where the parent's is lower.
    pub const fn constant(price: NonZeroGasPrice) -> Self {
        Self {
            block_gas_limit: GasAmount(0),
            gas_target: GasAmount(0),
            step_up_per_mille: 0,
            step_down_per_mille: 0,
            min_base_price: price,
        }
    }

    /// Minimum price per unit of gas across all blocks.
    pub const fn minimum(&self) -> GasPrice {
        self.min_base_price.get()
    }

    /// The base price of a block whose parent used `parent_gas` at `parent_base_price`. Gas
    /// above the limit counts as the limit. A result above `u128::MAX` is `u128::MAX`.
    pub fn next(&self, parent_gas: GasAmount, parent_base_price: GasPrice) -> GasPrice {
        let price = U256::from(parent_base_price.0);
        let per_mille = U256::from(PRICE_STEP_PER_MILLE);
        let next = match parent_gas.checked_sub(self.gas_target) {
            Some(gas_past_target) => {
                let room = self
                    .block_gas_limit
                    .checked_sub(self.gas_target)
                    .expect("the rule is built with its target at most its limit");
                let gas_above_target = gas_past_target.min(room);
                if gas_above_target == GasAmount(0) || self.step_up_per_mille == 0 {
                    price
                } else {
                    let delta = scaled(parent_base_price, self.step_up_per_mille, gas_above_target)
                        / U256::from(room.0)
                        / per_mille;
                    price.checked_add(delta.max(U256::ONE)).expect(
                        "a change under 2^256 / 1000 and a price under 2^128 sum below 2^256",
                    )
                }
            }
            None if self.step_down_per_mille == 0 => price,
            None => {
                let gas_below_target = self
                    .gas_target
                    .checked_sub(parent_gas)
                    .expect("this arm is of gas below the target");
                let delta = scaled(
                    parent_base_price,
                    self.step_down_per_mille,
                    gas_below_target,
                ) / U256::from(self.gas_target.0)
                    / per_mille;
                // The rule's floor: a price of zero has nothing to lose, and the minimum is
                // applied below.
                price.saturating_sub(delta.max(U256::ONE))
            }
        };
        // The rule's ceiling (design item 19): a result above `u128::MAX` is `u128::MAX`.
        GasPrice(next.saturating_to::<u128>()).max(self.minimum())
    }
}

/// `price * step_per_mille * gas`, exact: a price is below 2^128 and a step and an amount of gas
/// are each below 2^64, so the product is below 2^256.
fn scaled(price: GasPrice, step_per_mille: u64, gas: GasAmount) -> U256 {
    U256::from(price.0)
        .checked_mul(U256::from(step_per_mille))
        .and_then(|product| product.checked_mul(U256::from(gas.0)))
        .expect("a product of a u128, a u64 and a u64 is below 2^256")
}

/// Why a set of base-price parameters is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BasePriceRuleError {
    /// `gas_target` is above `block_gas_limit`.
    TargetAboveLimit {
        gas_target: GasAmount,
        block_gas_limit: GasAmount,
    },
    /// `step_down_per_mille` is above [`PRICE_STEP_PER_MILLE`]: an empty block would take the
    /// price below zero.
    StepDownAboveWhole { step_down_per_mille: u64 },
    /// `step_up_per_mille` is below `step_down_per_mille`; the rule requires `c↑ ≥ c↓`.
    StepUpBelowStepDown {
        step_up_per_mille: u64,
        step_down_per_mille: u64,
    },
}

impl fmt::Display for BasePriceRuleError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TargetAboveLimit {
                gas_target,
                block_gas_limit,
            } => write!(
                formatter,
                "the gas target {gas_target} is above the block gas limit {block_gas_limit}"
            ),
            Self::StepDownAboveWhole {
                step_down_per_mille,
            } => write!(
                formatter,
                "the down-step {step_down_per_mille} is above {PRICE_STEP_PER_MILLE} per mille"
            ),
            Self::StepUpBelowStepDown {
                step_up_per_mille,
                step_down_per_mille,
            } => write!(
                formatter,
                "the up-step {step_up_per_mille} is below the down-step {step_down_per_mille}"
            ),
        }
    }
}

impl std::error::Error for BasePriceRuleError {}

/// A fixed difficulty target with the base-price rule and a constant block reward:
/// enough for a testnet whose difficulty adjustment is not decided yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FixedTargetRules {
    pub chain_id: ChainId,
    pub target: CompactTarget,
    pub base_price: BasePriceRule,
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

    fn base_price_rule(&self) -> &BasePriceRule {
        &self.base_price
    }

    fn block_reward(&self, _header: &BlockHeader) -> Amount {
        self.reward
    }
}

#[cfg(test)]
pub(crate) mod test_support {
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
}

#[cfg(test)]
#[path = "rules_test.rs"]
mod tests;
