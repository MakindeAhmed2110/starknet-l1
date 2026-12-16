use super::test_support::rules;
use super::*;
use crate::block::test_support::header;
use crate::storage::BlockStatus;
use crate::units::Height;
use starknet_pq_pow::aux_pow::ChainId;
use starknet_pq_pow::compact_target::CompactTarget;
use starknet_pq_pow::work::Work;

fn price(value: u128) -> NonZeroGasPrice {
    NonZeroGasPrice::new(GasPrice(value)).expect("a positive price")
}

/// A limit of 1000 with the target at 800, up by a quarter, down by an eighth, never below 1.
fn rule() -> BasePriceRule {
    BasePriceRule::new(GasAmount(1_000), GasAmount(800), 250, 125, price(1))
        .expect("parameters the rule accepts")
}

#[test]
fn base_price_follows_the_parent_gas_with_asymmetric_steps() {
    // At the target: unchanged. Full block: the full up-step. Empty block: the full down-step.
    assert_eq!(
        rule().next(GasAmount(800), GasPrice(1_000)),
        GasPrice(1_000)
    );
    assert_eq!(
        rule().next(GasAmount(1_000), GasPrice(1_000)),
        GasPrice(1_250)
    );
    assert_eq!(rule().next(GasAmount(0), GasPrice(1_000)), GasPrice(875));
    // Half the room on each side moves half a step.
    assert_eq!(
        rule().next(GasAmount(900), GasPrice(1_000)),
        GasPrice(1_125)
    );
    assert_eq!(rule().next(GasAmount(400), GasPrice(1_000)), GasPrice(938));
    // Gas above the limit is clamped to the full step; the floor holds.
    assert_eq!(
        rule().next(GasAmount(5_000), GasPrice(1_000)),
        GasPrice(1_250)
    );
    assert_eq!(rule().next(GasAmount(0), GasPrice(1)), GasPrice(1));
    assert_eq!(rule().next(GasAmount(0), GasPrice(0)), GasPrice(1));
}

#[test]
fn a_price_too_small_for_its_step_still_moves_by_one_unit() {
    // A quarter of 1, 2 or 3 rounds down to nothing; the price moves by one unit all the same.
    assert_eq!(rule().next(GasAmount(1_000), GasPrice(1)), GasPrice(2));
    assert_eq!(rule().next(GasAmount(1_000), GasPrice(2)), GasPrice(3));
    assert_eq!(rule().next(GasAmount(1_000), GasPrice(3)), GasPrice(4));
    assert_eq!(rule().next(GasAmount(1_000), GasPrice(4)), GasPrice(5));
    // One unit of gas above the target is enough, and the target itself moves nothing.
    assert_eq!(rule().next(GasAmount(801), GasPrice(1)), GasPrice(2));
    assert_eq!(rule().next(GasAmount(800), GasPrice(1)), GasPrice(1));
    assert_eq!(rule().next(GasAmount(800), GasPrice(7)), GasPrice(7));
    // Going down: an eighth of 7 rounds down to nothing, and the price still falls.
    assert_eq!(rule().next(GasAmount(0), GasPrice(7)), GasPrice(6));
    assert_eq!(rule().next(GasAmount(799), GasPrice(7)), GasPrice(6));
    assert_eq!(rule().next(GasAmount(0), GasPrice(2)), GasPrice(1));
}

#[test]
fn full_blocks_raise_the_price_from_the_minimum_and_empty_ones_bring_it_back() {
    let mut base_price = GasPrice(1);
    let mut prices_going_up = vec![];
    for _ in 0..12 {
        base_price = rule().next(GasAmount(1_000), base_price);
        prices_going_up.push(base_price.0);
    }
    assert_eq!(prices_going_up, [2, 3, 4, 5, 6, 7, 8, 10, 12, 15, 18, 22]);
    let mut num_empty_blocks = 0;
    while base_price > GasPrice(1) {
        base_price = rule().next(GasAmount(0), base_price);
        num_empty_blocks += 1;
    }
    assert_eq!(num_empty_blocks, 17);
}

#[test]
fn constant_rule_and_degenerate_targets() {
    let constant = BasePriceRule::constant(price(7));
    assert_eq!(constant.next(GasAmount(0), GasPrice(7)), GasPrice(7));
    assert_eq!(constant.next(GasAmount(1_000), GasPrice(7)), GasPrice(7));
    assert_eq!(constant.next(GasAmount(0), GasPrice(3)), GasPrice(7));
    // It never lowers a price either: a parent above it is carried over.
    assert_eq!(constant.next(GasAmount(0), GasPrice(9)), GasPrice(9));
    assert_eq!(constant.next(GasAmount(1_000), GasPrice(9)), GasPrice(9));
    let target_is_limit =
        BasePriceRule::new(GasAmount(1_000), GasAmount(1_000), 250, 125, price(1)).unwrap();
    assert_eq!(
        target_is_limit.next(GasAmount(1_000), GasPrice(1_000)),
        GasPrice(1_000)
    );
    assert_eq!(
        target_is_limit.next(GasAmount(5_000), GasPrice(1_000)),
        GasPrice(1_000)
    );
    assert_eq!(
        target_is_limit.next(GasAmount(500), GasPrice(1_000)),
        GasPrice(938)
    );
    // No steps at all is a rule that holds any price above its minimum.
    let no_steps = BasePriceRule::new(GasAmount(1_000), GasAmount(800), 0, 0, price(5)).unwrap();
    assert_eq!(no_steps.next(GasAmount(1_000), GasPrice(9)), GasPrice(9));
    assert_eq!(no_steps.next(GasAmount(0), GasPrice(9)), GasPrice(9));
    assert_eq!(no_steps.next(GasAmount(0), GasPrice(2)), GasPrice(5));
}

#[test]
fn the_largest_steps_and_prices_are_computed_exactly() {
    // The whole price down in an empty block, and doubled in a full one.
    let whole_steps =
        BasePriceRule::new(GasAmount(1_000), GasAmount(800), 1_000, 1_000, price(1)).unwrap();
    assert_eq!(whole_steps.next(GasAmount(0), GasPrice(1_000)), GasPrice(1));
    assert_eq!(
        whole_steps.next(GasAmount(0), GasPrice(u128::MAX)),
        GasPrice(1)
    );
    assert_eq!(
        whole_steps.next(GasAmount(400), GasPrice(u128::MAX)),
        GasPrice(u128::MAX / 2 + 1)
    );
    assert_eq!(
        whole_steps.next(GasAmount(1_000), GasPrice(1_000)),
        GasPrice(2_000)
    );
    // A price past what a `u64` holds moves by its exact step.
    let past_u64 = u128::from(u64::MAX) + 1;
    assert_eq!(
        rule().next(GasAmount(1_000), GasPrice(past_u64)),
        GasPrice(past_u64 + past_u64 / 4)
    );
    assert_eq!(
        rule().next(GasAmount(0), GasPrice(past_u64)),
        GasPrice(past_u64 - past_u64 / 8)
    );
    // The largest gas there is on each side of the target, at a small price and at the largest.
    let all_room = BasePriceRule::new(GasAmount(u64::MAX), GasAmount(0), 250, 0, price(1)).unwrap();
    assert_eq!(
        all_room.next(GasAmount(u64::MAX), GasPrice(1_000)),
        GasPrice(1_250)
    );
    let all_target =
        BasePriceRule::new(GasAmount(u64::MAX), GasAmount(u64::MAX), 125, 125, price(1)).unwrap();
    assert_eq!(
        all_target.next(GasAmount(0), GasPrice(1_000)),
        GasPrice(875)
    );
    assert_eq!(
        all_target.next(GasAmount(0), GasPrice(u128::MAX)),
        GasPrice(u128::MAX - u128::MAX / 8)
    );
}

#[test]
fn a_price_that_would_pass_the_largest_u128_is_the_largest_u128() {
    // A quarter up: four fifths of the largest price is the last that rises by its exact step.
    let last_exact = u128::MAX / 5 * 4;
    assert_eq!(u128::MAX % 5, 0);
    assert_eq!(
        rule().next(GasAmount(1_000), GasPrice(last_exact - 4)),
        GasPrice(u128::MAX - 5)
    );
    assert_eq!(
        rule().next(GasAmount(1_000), GasPrice(last_exact)),
        GasPrice(u128::MAX)
    );
    assert_eq!(
        rule().next(GasAmount(1_000), GasPrice(last_exact + 1)),
        GasPrice(u128::MAX)
    );
    assert_eq!(
        rule().next(GasAmount(1_000), GasPrice(u128::MAX)),
        GasPrice(u128::MAX)
    );
    // The largest price, step and gas together: the product still fits the arithmetic.
    let largest_step =
        BasePriceRule::new(GasAmount(u64::MAX), GasAmount(0), u64::MAX, 0, price(1)).unwrap();
    assert_eq!(
        largest_step.next(GasAmount(u64::MAX), GasPrice(u128::MAX)),
        GasPrice(u128::MAX)
    );
    assert_eq!(
        largest_step.next(GasAmount(u64::MAX), GasPrice(1)),
        GasPrice(1 + u128::from(u64::MAX) / 1_000)
    );
}

#[test]
fn parameters_the_rule_excludes_are_refused() {
    assert_eq!(
        BasePriceRule::new(GasAmount(1_000), GasAmount(1_001), 250, 125, price(1)),
        Err(BasePriceRuleError::TargetAboveLimit {
            gas_target: GasAmount(1_001),
            block_gas_limit: GasAmount(1_000)
        })
    );
    assert_eq!(
        BasePriceRule::new(GasAmount(1_000), GasAmount(800), 1_500, 1_001, price(1)),
        Err(BasePriceRuleError::StepDownAboveWhole {
            step_down_per_mille: 1_001
        })
    );
    assert_eq!(
        BasePriceRule::new(GasAmount(1_000), GasAmount(800), 124, 125, price(1)),
        Err(BasePriceRuleError::StepUpBelowStepDown {
            step_up_per_mille: 124,
            step_down_per_mille: 125
        })
    );
    // The boundaries themselves are accepted.
    BasePriceRule::new(GasAmount(1_000), GasAmount(1_000), 125, 125, price(1)).unwrap();
    BasePriceRule::new(GasAmount(1_000), GasAmount(0), 1_000, 1_000, price(1)).unwrap();
}

#[test]
fn errors_say_which_parameter_is_wrong() {
    assert_eq!(
        BasePriceRuleError::TargetAboveLimit {
            gas_target: GasAmount(9),
            block_gas_limit: GasAmount(8)
        }
        .to_string(),
        "the gas target 9 is above the block gas limit 8"
    );
    assert_eq!(
        BasePriceRuleError::StepDownAboveWhole {
            step_down_per_mille: 1_001
        }
        .to_string(),
        "the down-step 1001 is above 1000 per mille"
    );
    assert_eq!(
        BasePriceRuleError::StepUpBelowStepDown {
            step_up_per_mille: 1,
            step_down_per_mille: 2
        }
        .to_string(),
        "the up-step 1 is below the down-step 2"
    );
}

#[test]
fn fixed_target_rules_read_the_parent_header() {
    let rules = FixedTargetRules {
        target: CompactTarget::from_bits(0x1d00_ffff).unwrap(),
        base_price: rule(),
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
    assert_eq!(
        rules.next_base_price(&BlockHeader {
            gas_used: GasAmount(1_000),
            base_price: GasPrice(1_000),
            ..parent.header
        }),
        GasPrice(1_250)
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
