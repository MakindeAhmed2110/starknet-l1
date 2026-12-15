use ledger_core::{
    AlertDelays, BLOCK_GAS_LIMIT, DelayBounds, DelayParams, GasPrice, TipCaps, WatchtowerWhitelist,
};
use serde_json::json;
use starknet_pq_p2p::hash::Address;

use super::DelayParamsInfo;

#[test]
fn gives_every_parameter_of_the_rules_of_delays_in_seconds_hex_and_decimal_strings() {
    let watchtowers = [Address::from([0x02; 32]), Address::from([0x0b; 32])];
    let params = DelayParams::new(
        DelayBounds::new(60, 604_800, 2_592_000, 5_184_000, 60)
            .expect("the bounds are in order, and the grid is within the shortest delay"),
        AlertDelays::new(&[86_400, 172_800, 604_800]).expect("three steps in increasing order"),
        WatchtowerWhitelist::new(&watchtowers).expect("two addresses in increasing order"),
        TipCaps {
            max_config_change_tip: GasPrice(1_000),
            max_alert_tip: GasPrice(2_000),
        },
        BLOCK_GAS_LIMIT,
    )
    .expect("a full block covers the heaviest delayed transfer");
    assert_eq!(
        serde_json::to_value(DelayParamsInfo::new(&params)).unwrap(),
        json!({
            "min_transfer_delay_seconds": 60,
            "max_transfer_delay_seconds": 604_800,
            "max_owner_delay_seconds": 2_592_000,
            "max_recovery_delay_seconds": 5_184_000,
            "time_grid_seconds": 60,
            "alert_delays_seconds": [86_400, 172_800, 604_800],
            "watchtowers": [
                format!("0x{}", "02".repeat(32)),
                format!("0x{}", "0b".repeat(32)),
            ],
            "max_config_change_tip": "1000",
            "max_alert_tip": "2000",
            "block_release_gas_limit": BLOCK_GAS_LIMIT.0,
        })
    );
}

#[test]
fn gives_an_empty_list_for_a_network_with_no_watchtower() {
    let params = DelayParams::new(
        DelayBounds::new(2, 604_800, 31_536_000, 31_536_000, 1)
            .expect("the bounds are in order, and the grid is within the shortest delay"),
        AlertDelays::new(&[4, 6, 8]).expect("three steps in increasing order"),
        WatchtowerWhitelist::EMPTY,
        TipCaps {
            max_config_change_tip: GasPrice(1),
            max_alert_tip: GasPrice(1),
        },
        BLOCK_GAS_LIMIT,
    )
    .expect("a full block covers the heaviest delayed transfer");
    assert_eq!(
        DelayParamsInfo::new(&params).watchtowers,
        Vec::<String>::new()
    );
}
