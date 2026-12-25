use serde_json::json;
use starknet_pq_ledger_core::{BLOCK_GAS_LIMIT, DelayParams, FeeParams, GasPrice};

#[test]
fn prices_and_release_budget_are_separate_decimal_strings() {
    let fees = FeeParams::new(GasPrice(1_000), GasPrice(2_000)).unwrap();
    let delays = DelayParams::new(BLOCK_GAS_LIMIT).unwrap();
    assert_eq!(
        serde_json::to_value(fees).unwrap(),
        json!({"min_price":"1000","max_price":"2000"})
    );
    assert_eq!(
        serde_json::to_value(delays).unwrap(),
        json!({"block_release_gas_limit":BLOCK_GAS_LIMIT.0.to_string()})
    );
}
