use proptest::prelude::*;

use super::*;
use crate::delay_bounds::MAX_DELAY_BOUND_SECONDS;
use crate::gas::BLOCK_GAS_LIMIT;
use crate::hash::Digest;
use crate::transaction::Address;

fn alert_delays() -> AlertDelays {
    AlertDelays::new(&[86_400, 172_800, 604_800]).unwrap()
}

/// The bounds of a production network: 30 minutes to 2 days, 365 days twice, a minute.
fn delay_bounds() -> DelayBounds {
    DelayBounds::new(1_800, 172_800, 31_536_000, 31_536_000, 60).unwrap()
}

fn watchtower_whitelist() -> WatchtowerWhitelist {
    WatchtowerWhitelist::new(&[Address(Digest([7; 32]))]).unwrap()
}

const TIP_CAPS: TipCaps = TipCaps {
    max_config_change_tip: GasPrice(5),
    max_alert_tip: GasPrice(9),
};

/// The parameters of the tests.
fn sample_params() -> DelayParams {
    DelayParams::new(
        delay_bounds(),
        alert_delays(),
        watchtower_whitelist(),
        TIP_CAPS,
        BLOCK_GAS_LIMIT,
    )
    .unwrap()
}

#[test]
fn the_parameters_are_read_back() {
    let params = sample_params();
    assert_eq!(params.delay_bounds(), &delay_bounds());
    assert_eq!(params.alert_delays(), &alert_delays());
    assert_eq!(params.watchtower_whitelist(), &watchtower_whitelist());
    assert_eq!(params.tip_caps(), TIP_CAPS);
    assert_eq!(params.block_release_gas_limit(), GasAmount(30_000_000));
}

#[test]
fn test_the_alert_steps_may_be_longer_than_the_longest_transfer_delay() {
    // Production's steps of 6 hours, 1 day and 7 days over its transfer delays of 30 minutes
    // to 2 days: the longest step caps how long an alert holds a transfer, not what an owner
    // sets.
    let steps = [6 * 3_600, 86_400, 604_800];
    let params = DelayParams::new(
        delay_bounds(),
        AlertDelays::new(&steps).unwrap(),
        watchtower_whitelist(),
        TIP_CAPS,
        BLOCK_GAS_LIMIT,
    )
    .unwrap();
    assert_eq!(params.delay_bounds().max_transfer_delay_seconds(), 172_800);
    assert_eq!(params.alert_delays().steps(), &steps);
    assert_eq!(params.alert_delays().longest_step_seconds(), 604_800);
}

#[test]
fn test_the_release_limit_is_at_least_the_weight_of_the_heaviest_transfer() {
    let with_release_limit = |block_release_gas_limit: u64| {
        DelayParams::new(
            delay_bounds(),
            alert_delays(),
            watchtower_whitelist(),
            TIP_CAPS,
            GasAmount(block_release_gas_limit),
        )
    };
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
        alert_delay_seconds in 3u64..=MAX_DELAY_BOUND_SECONDS,
        block_release_gas_limit in 347_900u64..348_100,
    ) {
        // Any step a table allows, longer than the longest transfer delay or not.
        let params = DelayParams::new(
            delay_bounds(),
            AlertDelays::new(&[1, 2, alert_delay_seconds]).unwrap(),
            watchtower_whitelist(),
            TIP_CAPS,
            GasAmount(block_release_gas_limit),
        );
        prop_assert_eq!(
            params.is_ok(),
            block_release_gas_limit >= 348_000
        );
    }
}

#[test]
fn test_the_encoding_holds_every_parameter_in_order() {
    let mut expected_bytes = Vec::new();
    // The delay bounds: four delays in seconds, then the time grid.
    for seconds in [1_800_u64, 172_800, 31_536_000, 31_536_000, 60] {
        expected_bytes.extend_from_slice(&seconds.to_le_bytes());
    }
    // The alert steps: a count, then each step in seconds.
    expected_bytes.extend_from_slice(&3_u32.to_le_bytes());
    for seconds in [86_400_u64, 172_800, 604_800] {
        expected_bytes.extend_from_slice(&seconds.to_le_bytes());
    }
    // The whitelisted watchtowers: a count, then each address.
    expected_bytes.extend_from_slice(&1_u32.to_le_bytes());
    expected_bytes.extend_from_slice(&[7; 32]);
    // The tip caps of a config change and of an alert.
    expected_bytes.extend_from_slice(&5_u128.to_le_bytes());
    expected_bytes.extend_from_slice(&9_u128.to_le_bytes());
    // The release gas limit of a block.
    expected_bytes.extend_from_slice(&30_000_000_u64.to_le_bytes());

    assert_eq!(sample_params().encode(), expected_bytes);
}

#[test]
fn test_the_encoding_of_no_alert_step_and_no_watchtower_is_two_empty_lists() {
    let params = DelayParams::new(
        delay_bounds(),
        AlertDelays::NO_STEPS,
        WatchtowerWhitelist::EMPTY,
        TIP_CAPS,
        BLOCK_GAS_LIMIT,
    )
    .unwrap();

    let encoded_bytes = params.encode();

    // Five bound values of 8 bytes, two counts of 4, two caps of 16 and a limit of 8.
    assert_eq!(encoded_bytes.len(), 40 + 4 + 4 + 32 + 8);
    assert_eq!(encoded_bytes[40..48], [0; 8]);
}
