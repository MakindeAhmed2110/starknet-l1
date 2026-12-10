use ledger_core::{
    AccountConfig, AccountDelays, AccountRecord, AlertDelays, AlertLevel, Amount, BLOCK_GAS_LIMIT,
    BoundedVec, DelayBounds, DelayParams, Digest, KeyHash, PendingChange, TipCaps,
    WatchtowerWhitelist,
};
use serde_json::json;

use super::*;

const REQUESTED_AT: u64 = 1_764_750_000;
/// When the owner's change of [`row_with_change`] is due: the owner delay of a day after
/// [`REQUESTED_AT`], which is on the grid.
const OWN_DUE_TIME: u64 = 1_764_836_400;

#[test]
fn test_a_config_without_a_pending_change_is_in_force_as_stored() {
    let row = AccountConfig::from_parts(definition(), 5, None);
    let result = ConfigResult::from(&at(row, REQUESTED_AT));
    assert_eq!(
        serde_json::to_value(result).unwrap(),
        json!({
            "timestamp": REQUESTED_AT,
            "stored": definition_json(),
            "in_force": definition_json(),
            "cancel_count": 5,
            "pending_change": null,
            "transfers_blocked": false,
        })
    );
}

#[test]
fn test_a_change_that_is_not_due_shows_what_it_sets_and_blocks_transfers() {
    // A minute before the owner's change is due.
    let result = ConfigResult::from(&at(row_with_change(), OWN_DUE_TIME - 60));
    assert_eq!(
        serde_json::to_value(result).unwrap(),
        json!({
            "timestamp": OWN_DUE_TIME - 60,
            "stored": definition_json(),
            "in_force": definition_json(),
            "cancel_count": 1,
            "pending_change": pending_change_json(None, false),
            "transfers_blocked": true,
        })
    );
}

#[test]
fn test_an_alert_that_holds_a_change_past_its_own_due_time_shows_until_when() {
    // The watchtower raised a low alert of a day a minute before the change's own due time.
    let records = |_| AccountRecord {
        alert_level: AlertLevel::Low,
        alert_raised_at: OWN_DUE_TIME - 60,
        ..AccountRecord::default()
    };
    let result = ConfigResult::from(&at_with(row_with_change(), OWN_DUE_TIME, records));
    assert_eq!(
        serde_json::to_value(result).unwrap(),
        json!({
            "timestamp": OWN_DUE_TIME,
            "stored": definition_json(),
            "in_force": definition_json(),
            "cancel_count": 1,
            "pending_change": pending_change_json(Some(OWN_DUE_TIME - 60 + 86_400), false),
            "transfers_blocked": true,
        })
    );
}

#[test]
fn test_a_change_that_is_due_is_in_force_and_no_longer_pending() {
    let result = ConfigResult::from(&at(row_with_change(), OWN_DUE_TIME));
    assert_eq!(
        serde_json::to_value(result).unwrap(),
        json!({
            "timestamp": OWN_DUE_TIME,
            "stored": definition_json(),
            "in_force": {
                "key_hashes": [hex_of(0xc3)],
                "threshold": 1,
                "transfer_delay_seconds": 3_600,
                "owner_delay_seconds": 86_400,
                "recovery_delay_seconds": null,
                "watchtowers": [hex_of(0xd1)],
                "guardian": null,
            },
            "cancel_count": 1,
            "pending_change": pending_change_json(None, true),
            "transfers_blocked": false,
        })
    );
}

#[test]
fn test_a_change_names_a_guardian_it_sets_and_omits_every_field_it_keeps() {
    let change = DefinitionChange {
        guardian: Some(Some(address(0xe2))),
        recovery_delay: Some(RecoveryDelay::After(172_800)),
        ..DefinitionChange::default()
    };
    assert_eq!(
        serde_json::to_value(DefinitionChangeResult::from(&change)).unwrap(),
        json!({"recovery_delay_seconds": 172_800, "guardian": hex_of(0xe2)})
    );
    assert_eq!(
        serde_json::to_value(DefinitionChangeResult::from(&DefinitionChange::default())).unwrap(),
        json!({})
    );
}

#[test]
fn test_every_signer_set_has_its_name() {
    for (signer_set, name) in [
        (SignerSet::Owner, "owner"),
        (SignerSet::Both, "both"),
        (SignerSet::Guardian, "guardian"),
    ] {
        assert_eq!(
            serde_json::to_value(SignerSetName::from(signer_set)).unwrap(),
            json!(name)
        );
    }
}

/// Two keys at threshold 2, a transfer delay of an hour, an owner delay of a day, a recovery
/// delay of two days, one watchtower and a guardian.
fn definition() -> AccountDefinition {
    let delays = AccountDelays::new(3_600, 86_400, RecoveryDelay::After(172_800))
        .expect("an hour, a day and two days are in order");
    AccountDefinition::new(
        vec![key_hash(0xc1), key_hash(0xc2)],
        2,
        delays,
        vec![address(0xd1)],
        Some(address(0xe1)),
    )
    .expect("two keys in order at threshold 2, a recovery delay with a guardian")
}

fn definition_json() -> serde_json::Value {
    json!({
        "key_hashes": [hex_of(0xc1), hex_of(0xc2)],
        "threshold": 2,
        "transfer_delay_seconds": 3_600,
        "owner_delay_seconds": 86_400,
        "recovery_delay_seconds": 172_800,
        "watchtowers": [hex_of(0xd1)],
        "guardian": hex_of(0xe1),
    })
}

/// The row of [`definition`] with a change the owner requested at [`REQUESTED_AT`]: one key,
/// and neither a guardian nor a recovery delay.
fn row_with_change() -> AccountConfig {
    let change = DefinitionChange {
        key_hashes: Some(BoundedVec::new(vec![key_hash(0xc3)]).expect("one key")),
        threshold: Some(1),
        recovery_delay: Some(RecoveryDelay::Never),
        guardian: Some(None),
        ..DefinitionChange::default()
    };
    AccountConfig::from_parts(
        definition(),
        1,
        Some(PendingChange {
            change,
            signer_set: SignerSet::Owner,
            requested_at: REQUESTED_AT,
        }),
    )
}

/// What [`row_with_change`] shows as its pending change, with `held_until` and `due`: only
/// the fields it sets, the guardian removed and the recovery delay never each as `null`.
fn pending_change_json(held_until: Option<u64>, due: bool) -> serde_json::Value {
    json!({
        "change": {
            "key_hashes": [hex_of(0xc3)],
            "threshold": 1,
            "recovery_delay_seconds": null,
            "guardian": null,
        },
        "signer_set": "owner",
        "requested_at": REQUESTED_AT,
        "own_due_time": OWN_DUE_TIME,
        "held_until": held_until,
        "due": due,
    })
}

/// `row` at a tip stamped `timestamp`, as the node reads it; no watchtower has an alert.
fn at(row: AccountConfig, timestamp: u64) -> ConfigAtTip {
    at_with(row, timestamp, |_| AccountRecord::default())
}

/// `row` at a tip stamped `timestamp`, where `records` gives each watchtower's record.
fn at_with(
    row: AccountConfig,
    timestamp: u64,
    records: impl Fn(Address) -> AccountRecord,
) -> ConfigAtTip {
    let params = delay_params();
    let in_force = row
        .in_force(timestamp, &params, &records)
        .expect("the rows of these tests give a config in force");
    let pending_change_timing = row
        .pending_change_timing_for_display(timestamp, &params, &records)
        .expect("the rows of these tests give a config in force");
    ConfigAtTip {
        row,
        timestamp,
        in_force,
        pending_change_timing,
    }
}

/// A transfer delay of a minute to 7 days, 365 days for the other two, on a grid of a minute,
/// and the requirements' alert delays.
fn delay_params() -> DelayParams {
    DelayParams::new(
        DelayBounds::new(60, 604_800, 31_536_000, 31_536_000, 60)
            .expect("the bounds are in order, and the grid is within the shortest delay"),
        AlertDelays::new(&[86_400, 172_800, 604_800])
            .expect("each step is at least a second and longer than the one before"),
        WatchtowerWhitelist::EMPTY,
        TipCaps {
            max_config_change_tip: Amount(1_000),
            max_alert_tip: Amount(1_000),
        },
        BLOCK_GAS_LIMIT,
    )
    .expect("alert delays within the longest transfer delay, a full block")
}

fn key_hash(byte: u8) -> KeyHash {
    KeyHash(Digest([byte; 32]))
}

fn address(byte: u8) -> Address {
    Address(Digest([byte; 32]))
}

fn hex_of(byte: u8) -> String {
    format!("0x{}", format!("{byte:02x}").repeat(32))
}
