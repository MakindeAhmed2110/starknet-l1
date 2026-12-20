use serde_json::json;
use starknet_pq_ledger_core::{BLOCK_GAS_LIMIT, DelayParams, GasPrice, TipCaps};

use super::DelayParamsInfo;

#[test]
fn test_network_reports_fee_caps_and_release_budget() {
    let params = DelayParams::new(
        TipCaps {
            max_policy_change_tip: GasPrice(1_000),
            max_alert_tip: GasPrice(2_000),
        },
        BLOCK_GAS_LIMIT,
    )
    .expect("a full block covers the heaviest delayed transfer");
    assert_eq!(
        serde_json::to_value(DelayParamsInfo::new(&params)).unwrap(),
        json!({
            "max_policy_change_tip": "1000",
            "max_alert_tip": "2000",
            "block_release_gas_limit": BLOCK_GAS_LIMIT.0.to_string(),
        })
    );
}
