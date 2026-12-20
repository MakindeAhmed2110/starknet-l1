use proptest::prelude::*;
use starknet_pq_ledger_core::{
    AccountPolicy, Delay, MAX_LOGICAL_KEYS, MAX_WATCHERS, PolicyError, PublicKey, SignatureScheme,
    TripletError,
};

use super::{PolicyFieldError, policy_from_view};
use crate::hex_bytes::{HexError, to_hex};
use crate::transaction_view::{PolicyView, TripletView, policy_view};

fn hex_of(byte: u8) -> String {
    to_hex(&[byte; 32])
}

fn policy(bytes: &[u8; 32]) -> AccountPolicy {
    AccountPolicy::single_key(PublicKey::new(SignatureScheme::SlhBlake2s128s, bytes).unwrap())
}

fn view() -> PolicyView {
    let mut view = policy_view(&policy(&[1; 32]));
    view.guardian = Some(hex_of(9));
    view.watchers = vec![hex_of(7)];
    view.change_policy_triplets.push(TripletView {
        guardian_required: true,
        owner_threshold: 0,
        delay: Delay::OneDay.tag(),
    });
    view
}

#[test]
fn test_a_policy_view_gives_the_policy_it_shows() {
    let view = view();
    let policy = policy_from_view(&view).unwrap();
    assert_eq!(policy_view(&policy), view);
    assert_eq!(view.threshold_as_watcher, None);
    assert_eq!(view.threshold_as_guardian, Some(1));
}

#[test]
fn test_a_policy_view_that_gives_no_policy_names_why() {
    let mut invalid = view();
    invalid.keys[0].slots[0].scheme_type = 255;
    assert_eq!(
        policy_from_view(&invalid),
        Err(PolicyFieldError::InvalidScheme(255))
    );
    let mut invalid = view();
    invalid.keys[0].slots[0].public_key = "0x11".to_owned();
    assert_eq!(
        policy_from_view(&invalid),
        Err(PolicyFieldError::InvalidHex(HexError::WrongLength {
            expected: 32,
            found: 1,
        }))
    );
    invalid.keys[0].slots.clear();
    assert_eq!(
        policy_from_view(&invalid),
        Err(PolicyFieldError::InvalidSlots)
    );
    invalid.keys = vec![view().keys[0].clone(); usize::from(MAX_LOGICAL_KEYS) + 1];
    assert_eq!(
        policy_from_view(&invalid),
        Err(PolicyFieldError::TooMany("keys"))
    );
    let mut invalid = view();
    invalid.watchers = vec![hex_of(1); usize::from(MAX_WATCHERS) + 1];
    assert_eq!(
        policy_from_view(&invalid),
        Err(PolicyFieldError::TooMany("watchers"))
    );
    invalid.watchers.clear();
    invalid.guardian = Some("0x".to_owned());
    assert_eq!(
        policy_from_view(&invalid),
        Err(PolicyFieldError::InvalidHex(HexError::WrongLength {
            expected: 32,
            found: 0
        }))
    );
    invalid.guardian = None;
    assert_eq!(
        policy_from_view(&invalid),
        Err(PolicyFieldError::Policy(PolicyError::MissingGuardian))
    );
    let mut invalid = view();
    invalid.transfer_triplets[0].delay = 255;
    assert_eq!(
        policy_from_view(&invalid),
        Err(PolicyFieldError::InvalidDelay(255))
    );
    invalid.transfer_triplets[0].delay = Delay::TwoWeeks.tag();
    assert_eq!(
        policy_from_view(&invalid),
        Err(PolicyFieldError::Policy(PolicyError::TransferDelay))
    );
}

#[test]
fn test_zero_owners_needs_a_guardian_and_zero_is_not_a_disabled_role() {
    let mut proposal = view();
    proposal.transfer_triplets[0].owner_threshold = 0;
    assert_eq!(
        policy_from_view(&proposal),
        Err(PolicyFieldError::InvalidTriplet(TripletError::NoSigner))
    );
    proposal.transfer_triplets[0].guardian_required = true;
    assert_eq!(policy_view(&policy_from_view(&proposal).unwrap()), proposal);
    proposal.threshold_as_guardian = Some(0);
    assert_eq!(
        policy_from_view(&proposal),
        Err(PolicyFieldError::Policy(PolicyError::RoleThreshold {
            threshold: 0,
            num_keys: 1,
        }))
    );
}

#[test]
fn test_change_requires_a_complete_policy() {
    let mut json = serde_json::to_value(view()).unwrap();
    json["thresholdAsWatcher"] = serde_json::json!(1);
    let proposed: PolicyView = serde_json::from_value(json.clone()).unwrap();
    assert_eq!(
        policy_view(&policy_from_view(&proposed).unwrap()).threshold_as_watcher,
        Some(1)
    );
    json.as_object_mut().unwrap().remove("keys");
    assert!(
        serde_json::from_value::<PolicyView>(json)
            .unwrap_err()
            .to_string()
            .contains("missing field `keys`")
    );
}

fn arb_policy() -> impl Strategy<Value = AccountPolicy> {
    (
        any::<[u8; 32]>(),
        0u8..=8,
        0u8..=11,
        any::<bool>(),
        proptest::collection::btree_set(any::<[u8; 32]>(), 0..=usize::from(MAX_WATCHERS)),
    )
        .prop_map(|(bytes, transfer, change, alerts, watchers)| {
            let mut view = policy_view(&policy(&bytes));
            view.transfer_triplets[0].delay = transfer;
            view.change_policy_triplets[0].delay = change;
            view.threshold_as_watcher = alerts.then_some(1);
            view.watchers = watchers.iter().map(|bytes| to_hex(bytes)).collect();
            policy_from_view(&view).unwrap()
        })
}

proptest! {
    #[test]
    fn test_a_change_reads_back_from_its_view_and_its_json(guardian in any::<[u8;32]>(), delay in 0u8..=11) {
        let mut proposal = view();
        proposal.guardian = Some(to_hex(&guardian));
        proposal.change_policy_triplets[1].delay = delay;
        let json = serde_json::to_string(&proposal).unwrap();
        let read: PolicyView = serde_json::from_str(&json).unwrap();
        prop_assert_eq!(policy_view(&policy_from_view(&read).unwrap()),proposal);
    }

    #[test]
    fn test_a_policy_reads_back_from_its_view_and_its_json(policy in arb_policy()) {
        let view = policy_view(&policy);
        let json = serde_json::to_string(&view).unwrap();
        let read: PolicyView = serde_json::from_str(&json).unwrap();
        prop_assert_eq!(policy_from_view(&read), Ok(policy));
    }
}

#[test]
fn test_the_views_name_recovery_and_guardian_changes_as_the_page_writes_them() {
    let json = serde_json::to_value(view()).unwrap();
    assert_eq!(json["guardian"], hex_of(9));
    assert_eq!(
        json["changePolicyTriplets"][1],
        serde_json::json!({"guardianRequired":true,"ownerThreshold":0,"delay":5})
    );
}
