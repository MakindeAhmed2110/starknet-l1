use ledger_core::{
    AccountPolicy, AccountPolicyState, Address, BoundedVec, Delay, LogicalKey, SignatureScheme,
    TripletIndex, WatcherState,
};
use serde_json::json;

use super::*;

const REQUESTED_AT: u64 = 1_764_750_000;
const OWN_DUE_TIME: u64 = 1_764_836_400;

#[test]
fn test_initial_policy_has_no_published_key_or_watcher_authority() {
    let result = ConfigResult::from(&ConfigAtTip::default());
    assert_eq!(result.in_force.keys, None);
    assert_eq!(result.in_force.threshold_as_guardian, Some(1));
    assert_eq!(result.in_force.threshold_as_watcher, None);
    assert_eq!(result.cancel_count, 0);
    assert_eq!(result.pending_change, None);
}

#[test]
fn test_pending_change_reports_the_authorizing_row_and_both_deadlines() {
    let result = at(OWN_DUE_TIME - 1, &WatcherState::default());
    let pending = result.pending_change.unwrap();
    assert_eq!(pending.triplet_index, 0);
    assert_eq!(pending.requested_at, REQUESTED_AT);
    assert_eq!(pending.own_due_time, OWN_DUE_TIME);
    assert_eq!(pending.expected_activation_at, OWN_DUE_TIME);
    assert_eq!(result.cancel_count, 2);
    assert_eq!(result.in_force.change_config_triplets[0].delay, 5);
    assert_eq!(pending.proposed_config.change_config_triplets[0].delay, 0);
}

#[test]
fn test_an_alert_that_holds_a_change_past_its_own_due_time_shows_until_when() {
    let mut watcher = WatcherState::default();
    watcher
        .transition(Delay::TwoDays, OWN_DUE_TIME - 1)
        .unwrap();
    let result = at(OWN_DUE_TIME, &watcher);
    let pending = result.pending_change.unwrap();
    assert_eq!(pending.own_due_time, OWN_DUE_TIME);
    assert_eq!(pending.expected_activation_at, REQUESTED_AT + 172_800);
}

#[test]
fn test_a_change_that_is_due_is_in_force_and_no_longer_pending() {
    let result = at(OWN_DUE_TIME, &WatcherState::default());
    assert_eq!(result.pending_change, None);
    assert_eq!(
        result.in_force,
        PolicyResult::from(PolicyRef::Stored(&proposal()))
    );
    assert_eq!(result.cancel_count, 2);
}

#[test]
fn test_proposal_reports_the_entire_policy_including_cleared_fields() {
    let result = at(REQUESTED_AT, &WatcherState::default());
    let value = serde_json::to_value(result).unwrap();
    assert_eq!(value["in_force"]["guardian"], to_hex(&[3; 32]));
    assert_eq!(value["in_force"]["watchers"], json!([to_hex(&[4; 32])]));
    let initial = json!([{"guardian_required":false,"owner_threshold":1,"delay":0}]);
    assert_eq!(
        value["pending_change"]["proposed_config"],
        json!({
           "keys":[{"slots":[{"scheme_type":2,"public_key":to_hex(&[2;32])}]}],
           "transfer_triplets":initial,"change_config_triplets":initial,"guardian":null,
           "watchers":[],"threshold_as_guardian":1,"threshold_as_watcher":null
        })
    );
}

#[test]
fn test_slots_keep_the_configured_priority_order() {
    let first = key(1);
    let second = PublicKey::new(SignatureScheme::SlhDsaSha2_128s, &[9; 32]).unwrap();
    let stored = policy(LogicalKey::new(first.clone(), Some(second.clone())).unwrap());
    let result = PolicyResult::from(PolicyRef::Stored(&stored));
    assert_eq!(
        result.keys.unwrap()[0].slots,
        [KeyResult::from(&first), KeyResult::from(&second)]
    );
}

fn key(byte: u8) -> PublicKey {
    PublicKey::new(SignatureScheme::SlhBlake2s128s, &[byte; 32]).unwrap()
}

fn proposal() -> AccountPolicy {
    AccountPolicy::single_key(key(2))
}

fn policy(owner: LogicalKey) -> AccountPolicy {
    AccountPolicy::new(
        BoundedVec::new(vec![owner]).unwrap(),
        BoundedVec::new(vec![Triplet::new(true, 1, Delay::TenMinutes).unwrap()]).unwrap(),
        BoundedVec::new(vec![Triplet::new(false, 1, Delay::OneDay).unwrap()]).unwrap(),
        Some(Address::from([3; 32])),
        BoundedVec::new(vec![Address::from([4; 32])]).unwrap(),
        Some(1),
        None,
    )
    .unwrap()
}

fn at(timestamp: u64, watcher: &WatcherState) -> ConfigResult {
    let index = TripletIndex::new(0).unwrap();
    let idle = WatcherState::default();
    let active = policy(LogicalKey::new(key(1), None).unwrap());
    let row =
        AccountPolicyState::request(None, active, index, REQUESTED_AT - 1, |_| &idle).unwrap();
    let changed =
        AccountPolicyState::request(Some(&row), proposal(), index, REQUESTED_AT, |_| &idle)
            .unwrap();
    let view = changed.in_force(timestamp, |_| watcher.history());
    ConfigResult::from(&ConfigAtTip {
        active: Some(view.active.clone()),
        cancel_count: changed.cancel_count(),
        pending: view
            .pending
            .map(|(change, deadline)| (change.clone(), deadline)),
        ..ConfigAtTip::default()
    })
}
