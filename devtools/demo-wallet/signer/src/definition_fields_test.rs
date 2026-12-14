use ledger_core::{
    AccountDefinition, AccountDefinitionError, AccountDelays, AccountDelaysError, Address,
    BoundedVec, DefinitionChange, Digest, KeyHash, MAX_DELAY_BOUND_SECONDS, MAX_KEYS,
    MAX_WATCHTOWERS, RecoveryDelay,
};
use proptest::prelude::*;

use super::{DefinitionFieldError, change_from_view, definition_from_view};
use crate::hex_bytes::{HexError, to_hex};
use crate::transaction_view::{
    ChangeView, DefinitionView, GuardianChange, RecoveryChange, change_view, definition_view,
};

fn hex_of(byte: u8) -> String {
    to_hex(&[byte; 32])
}

/// A definition of keys 1 and 2, either signing, with a guardian and a watchtower.
fn view() -> DefinitionView {
    DefinitionView {
        key_hashes: vec![hex_of(1), hex_of(2)],
        threshold: 1,
        transfer_delay_seconds: 180,
        owner_delay_seconds: 600,
        recovery_delay_seconds: Some(3_600),
        watchtowers: vec![hex_of(7)],
        guardian: Some(hex_of(9)),
    }
}

#[test]
fn test_a_definition_view_gives_the_definition_it_shows() {
    let expected = AccountDefinition::new(
        vec![KeyHash(Digest([1; 32])), KeyHash(Digest([2; 32]))],
        1,
        AccountDelays::new(180, 600, RecoveryDelay::After(3_600)).unwrap(),
        vec![Address(Digest([7; 32]))],
        Some(Address(Digest([9; 32]))),
    )
    .unwrap();
    assert_eq!(definition_from_view(&view()), Ok(expected));
    // No recovery delay is "never", and no guardian is none.
    let plain = DefinitionView {
        recovery_delay_seconds: None,
        guardian: None,
        watchtowers: Vec::new(),
        ..view()
    };
    assert_eq!(
        definition_from_view(&plain)
            .map(|definition| (definition.recovery_delay(), definition.guardian())),
        Ok((RecoveryDelay::Never, None))
    );
}

#[test]
fn test_a_definition_view_that_gives_no_definition_names_why() {
    let malformed_key = DefinitionView {
        key_hashes: vec![hex_of(1), "0x12".to_owned()],
        ..view()
    };
    assert_eq!(
        definition_from_view(&malformed_key),
        Err(DefinitionFieldError::KeyHash {
            index: 1,
            error: HexError::WrongLength {
                expected: 32,
                found: 1
            }
        })
    );
    let too_many_keys = DefinitionView {
        key_hashes: (0..=MAX_KEYS)
            .map(|byte| hex_of(u8::try_from(byte).expect("the range ends at a bound below 256")))
            .collect(),
        ..view()
    };
    assert_eq!(
        definition_from_view(&too_many_keys),
        Err(DefinitionFieldError::TooManyKeyHashes {
            num_key_hashes: MAX_KEYS + 1
        })
    );
    let too_many_watchtowers = DefinitionView {
        watchtowers: (0..=MAX_WATCHTOWERS)
            .map(|byte| hex_of(u8::try_from(byte).expect("the range ends at a bound below 256")))
            .collect(),
        ..view()
    };
    assert_eq!(
        definition_from_view(&too_many_watchtowers),
        Err(DefinitionFieldError::TooManyWatchtowers {
            num_watchtowers: MAX_WATCHTOWERS + 1
        })
    );
    let delays_out_of_order = DefinitionView {
        transfer_delay_seconds: 601,
        ..view()
    };
    assert_eq!(
        definition_from_view(&delays_out_of_order),
        Err(DefinitionFieldError::Delays(
            AccountDelaysError::TransferDelayAboveOwnerDelay {
                transfer_delay_seconds: 601,
                owner_delay_seconds: 600
            }
        ))
    );
    let keys_out_of_order = DefinitionView {
        key_hashes: vec![hex_of(2), hex_of(1)],
        ..view()
    };
    assert_eq!(
        definition_from_view(&keys_out_of_order),
        Err(DefinitionFieldError::Definition(
            AccountDefinitionError::KeysNotSorted
        ))
    );
    let bad_guardian = DefinitionView {
        guardian: Some("0x".to_owned()),
        ..view()
    };
    assert_eq!(
        definition_from_view(&bad_guardian),
        Err(DefinitionFieldError::Guardian(HexError::WrongLength {
            expected: 32,
            found: 0
        }))
    );
}

#[test]
fn test_reads_a_change_the_page_sends_and_leaves_out_what_it_does_not_name() {
    let only_delay: ChangeView = serde_json::from_str(r#"{"transferDelaySeconds":300}"#).unwrap();
    assert_eq!(
        change_from_view(&only_delay),
        Ok(DefinitionChange {
            transfer_delay_seconds: Some(300),
            ..DefinitionChange::default()
        })
    );
    let clears: ChangeView =
        serde_json::from_str(r#"{"recoveryDelay":"never","guardian":"clear"}"#).unwrap();
    assert_eq!(
        change_from_view(&clears),
        Ok(DefinitionChange {
            recovery_delay: Some(RecoveryDelay::Never),
            guardian: Some(None),
            ..DefinitionChange::default()
        })
    );
    let sets: ChangeView = serde_json::from_str(&format!(
        r#"{{"recoveryDelay":{{"after":60}},"guardian":{{"set":"{}"}},"keyHashes":["{}"],"watchtowers":[]}}"#,
        hex_of(9),
        hex_of(3)
    ))
    .unwrap();
    assert_eq!(
        change_from_view(&sets),
        Ok(DefinitionChange {
            key_hashes: Some(BoundedVec::new(vec![KeyHash(Digest([3; 32]))]).unwrap()),
            recovery_delay: Some(RecoveryDelay::After(60)),
            watchtowers: Some(BoundedVec::new(Vec::new()).unwrap()),
            guardian: Some(Some(Address(Digest([9; 32])))),
            ..DefinitionChange::default()
        })
    );
    // A field the change does not have is refused, not ignored: a misspelt field would
    // otherwise change nothing without a word.
    assert!(
        serde_json::from_str::<ChangeView>(r#"{"transferDelay":300}"#)
            .unwrap_err()
            .to_string()
            .contains("unknown field `transferDelay`")
    );
    let bad_watchtower = ChangeView {
        watchtowers: Some(vec!["0x1".to_owned()]),
        ..serde_json::from_str("{}").unwrap()
    };
    assert_eq!(
        change_from_view(&bad_watchtower),
        Err(DefinitionFieldError::Watchtower {
            index: 0,
            error: HexError::OddLength { num_digits: 1 }
        })
    );
}

fn digest() -> impl Strategy<Value = Digest> {
    any::<[u8; 32]>().prop_map(Digest)
}

fn change() -> impl Strategy<Value = DefinitionChange> {
    (
        proptest::option::of(proptest::collection::vec(
            digest().prop_map(KeyHash),
            0..=MAX_KEYS,
        )),
        proptest::option::of(any::<u8>()),
        proptest::option::of(any::<u64>()),
        proptest::option::of(any::<u64>()),
        proptest::option::of(proptest::option::of(any::<u64>())),
        proptest::option::of(proptest::collection::vec(
            digest().prop_map(Address),
            0..=MAX_WATCHTOWERS,
        )),
        proptest::option::of(proptest::option::of(digest().prop_map(Address))),
    )
        .prop_map(
            |(key_hashes, threshold, transfer, owner, recovery, watchtowers, guardian)| {
                DefinitionChange {
                    key_hashes: key_hashes.map(|keys| BoundedVec::new(keys).unwrap()),
                    threshold,
                    transfer_delay_seconds: transfer,
                    owner_delay_seconds: owner,
                    recovery_delay: recovery
                        .map(|seconds| seconds.map_or(RecoveryDelay::Never, RecoveryDelay::After)),
                    watchtowers: watchtowers.map(|towers| BoundedVec::new(towers).unwrap()),
                    guardian,
                }
            },
        )
}

/// Any definition the node takes: one to eight sorted keys and a threshold within them,
/// delays in order and within 365 days, sorted watchtowers, and a recovery delay only beside a
/// guardian.
fn definition() -> impl Strategy<Value = AccountDefinition> {
    let delays = (0..=MAX_DELAY_BOUND_SECONDS)
        .prop_flat_map(|transfer| (Just(transfer), transfer..=MAX_DELAY_BOUND_SECONDS))
        .prop_flat_map(|(transfer, owner)| {
            (Just(transfer), Just(owner), owner..=MAX_DELAY_BOUND_SECONDS)
        });
    let keys =
        proptest::collection::btree_set(any::<[u8; 32]>(), 1..=MAX_KEYS).prop_flat_map(|keys| {
            let num_keys = u8::try_from(keys.len()).unwrap();
            (Just(keys), 1..=num_keys)
        });
    (
        keys,
        delays,
        proptest::collection::btree_set(any::<[u8; 32]>(), 0..=MAX_WATCHTOWERS),
        proptest::option::of(any::<[u8; 32]>()),
        any::<bool>(),
    )
        .prop_map(
            |((keys, threshold), (transfer, owner, recovery), watchtowers, guardian, recovers)| {
                let recovery_delay = if guardian.is_some() && recovers {
                    RecoveryDelay::After(recovery)
                } else {
                    RecoveryDelay::Never
                };
                AccountDefinition::new(
                    keys.into_iter().map(|key| KeyHash(Digest(key))).collect(),
                    threshold,
                    AccountDelays::new(transfer, owner, recovery_delay)
                        .expect("delays in order and within 365 days"),
                    watchtowers
                        .into_iter()
                        .map(|tower| Address(Digest(tower)))
                        .collect(),
                    guardian.map(|guardian| Address(Digest(guardian))),
                )
                .expect("fields built to give a definition")
            },
        )
}

proptest! {
    /// What the wallet shows of a change, sent back as JSON, is the change itself.
    #[test]
    fn test_a_change_reads_back_from_its_view_and_its_json(change in change()) {
        let view = change_view(&change);
        let json = serde_json::to_string(&view).unwrap();
        let read: ChangeView = serde_json::from_str(&json).unwrap();
        prop_assert_eq!(&read, &view);
        prop_assert_eq!(change_from_view(&read), Ok(change));
    }

    /// What the wallet shows of a definition, sent back as JSON, is the definition itself.
    #[test]
    fn test_a_definition_reads_back_from_its_view_and_its_json(definition in definition()) {
        let view = definition_view(&definition);
        let json = serde_json::to_string(&view).unwrap();
        let read: DefinitionView = serde_json::from_str(&json).unwrap();
        prop_assert_eq!(definition_from_view(&read), Ok(definition));
    }
}

#[test]
fn test_the_views_name_recovery_and_guardian_changes_as_the_page_writes_them() {
    assert_eq!(
        serde_json::to_value(RecoveryChange::After(60)).unwrap(),
        serde_json::json!({"after": 60})
    );
    assert_eq!(
        serde_json::to_value(GuardianChange::Clear).unwrap(),
        serde_json::json!("clear")
    );
}
