use proptest::prelude::*;

use super::*;
use crate::gas::BLOCK_GAS_LIMIT;

/// The parameters of the tests.
fn sample_params() -> DelayParams {
    DelayParams::new(BLOCK_GAS_LIMIT).unwrap()
}

#[test]
fn the_parameters_are_read_back() {
    let params = sample_params();
    assert_eq!(params.block_release_gas_limit(), GasAmount(30_000_000));
}

#[test]
fn test_the_release_limit_is_at_least_the_weight_of_the_heaviest_transfer() {
    let with_release_limit =
        |block_release_gas_limit: u64| DelayParams::new(GasAmount(block_release_gas_limit));
    assert_eq!(MAX_DELAYED_TRANSFER_WEIGHT, GasAmount(348_000));
    assert_eq!(
        with_release_limit(348_000)
            .unwrap()
            .block_release_gas_limit(),
        GasAmount(348_000)
    );
    for block_release_gas_limit in [0, 347_999] {
        assert_eq!(
            with_release_limit(block_release_gas_limit),
            Err(DelayParamsError::ReleaseGasLimitBelowHeaviestTransfer {
                block_release_gas_limit: GasAmount(block_release_gas_limit)
            })
        );
    }
    assert_eq!(
        with_release_limit(u64::MAX)
            .unwrap()
            .block_release_gas_limit(),
        GasAmount(u64::MAX)
    );
}

#[test]
fn the_errors_say_which_bound_broke() {
    assert_eq!(
        DelayParamsError::ReleaseGasLimitBelowHeaviestTransfer {
            block_release_gas_limit: GasAmount(347_999)
        }
        .to_string(),
        "a block release gas limit of 347999: the heaviest delayed transfer weighs 348000"
    );
}

proptest! {
    #[test]
    fn parameters_are_accepted_exactly_within_their_bounds(
        block_release_gas_limit in 347_900u64..348_100,
    ) {
        let params = DelayParams::new(
            GasAmount(block_release_gas_limit),
        );
        prop_assert_eq!(
            params.is_ok(),
            block_release_gas_limit >= 348_000
        );
    }
}

#[test]
fn test_delay_parameters_commit_the_release_budget() {
    let expected = 30_000_000_u64.to_le_bytes();
    assert_eq!(sample_params().encode(), expected);
}
