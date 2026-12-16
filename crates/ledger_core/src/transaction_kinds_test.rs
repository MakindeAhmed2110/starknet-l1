use proptest::prelude::{any, prop_assert, prop_assert_eq, proptest};
use proptest::{collection, option, sample};

use super::*;
use crate::{
    Amount, BoundedVec, LogicalKey, PublicKey, RoleListError, Signature, SignaturePosition,
    SignatureScheme, SigningKey, Transfer, Triplet, decode_exact,
};

proptest! {
    #[test]
    fn test_transaction_and_body_round_trip_with_exact_sizes(
        sender in any::<[u8; 32]>(),
        nonce in any::<u64>(),
        price in any::<u128>(),
        priority in any::<u128>(),
        metadata in option::of(any::<[u8; 32]>()),
        kind in 0..3_u8,
        index in 0..6_u8,
        recipients in collection::vec((any::<[u8; 32]>(), any::<u128>()), 0..=16),
        level in 0..=11_u8,
        scheme in sample::select(SignatureScheme::ALL.to_vec()),
        owner_count in 0..=12_u8,
        guardian_count in 0..=12_u8,
    ) {
        let key = |byte| PublicKey::new(scheme, &[byte; 32]).unwrap();
        let index = TripletIndex::new(index).unwrap();
        let payload = match kind {
            0 => Action::Transfer(index, list(recipients.into_iter().map(|(address, amount)| {
                Transfer { recipient: address.into(), amount: Amount(amount) }
            }).collect())),
            1 => Action::ChangeConfig(index, AccountPolicy::single_key(key(sender[0]))),
            _ => Action::Alert(decode_exact(&[level]).unwrap()),
        };
        let body = ActionBody {
            version: TransactionVersion::V1,
            sender: sender.into(),
            nonce: Nonce(nonce),
            price: GasPrice(price),
            priority: GasPrice(priority),
            payload,
            metadata: metadata.map(Metadata),
        };
        let bytes = body.encode();
        prop_assert_eq!(body.encoded_len(), bytes.len());
        prop_assert!(bytes.len() <= ActionBody::MAX_ENCODED_BYTES);
        prop_assert_eq!(decode_exact::<ActionBody>(&bytes), Ok(body.clone()));

        let role = |count| list((0..count).map(|byte| {
            let signature = Signature::new(scheme, &vec![byte; scheme.signature_bytes()]).unwrap();
            Authorization::new(key(byte), signature).unwrap()
        }).collect());
        let transaction = Transaction {
            body,
            authorization: RoleLists::new(role(owner_count), role(guardian_count)).unwrap(),
        };
        let bytes = transaction.encode();
        prop_assert_eq!(transaction.encoded_len(), bytes.len());
        prop_assert!(bytes.len() <= Transaction::MAX_ENCODED_BYTES);
        prop_assert_eq!(decode_exact::<Transaction>(&bytes), Ok(transaction));
    }
}

#[test]
fn test_transfer_id_binds_the_network_and_triplet_but_the_body_omits_the_network() {
    let transfers = Transfers::new(vec![Transfer {
        recipient: Address::from([0x33; 32]),
        amount: Amount(1000),
    }])
    .unwrap();
    let index = TripletIndex::new(2).unwrap();
    let payment = body(Action::Transfer(index, transfers.clone()));
    assert_eq!(
        payment.check(SchemeSet::single(SignatureScheme::SlhBlake2s128f)),
        Ok(())
    );
    assert_eq!(payment.payload.action(), PolicyAction::Transfer(index));
    let bytes = payment.encode();
    let mut expected_bytes = vec![1];
    expected_bytes.extend([0x11; 32]);
    expected_bytes.extend(7_u64.to_le_bytes());
    expected_bytes.extend(5_u128.to_le_bytes());
    expected_bytes.extend(3_u128.to_le_bytes());
    expected_bytes.extend([0, 2, 1]); // Transfer, third row, one recipient.
    expected_bytes.extend([0x33; 32]);
    expected_bytes.extend(1000_u128.to_le_bytes());
    expected_bytes.push(0); // No metadata.
    assert_eq!(bytes, expected_bytes);
    let id = payment.action_hash(NetworkId(42));
    assert_eq!(
        id.0.to_string(),
        "e080c424854bb9647db900d56636672a6d63da92c9b7d329dcc37a2b0366fc32"
    );
    let other_triplet = body(Action::Transfer(TripletIndex::new(1).unwrap(), transfers));
    assert_eq!(
        other_triplet.action_hash(NetworkId(42)).0.to_string(),
        "a71358eb768f8e23ed2f0dfcb422f7137ced3ed01a9800e9e0c43df8afaf9798"
    );

    let signature = SigningKey::slh_blake2s_128f(&[1; 48])
        .authorize_tx(&id)
        .unwrap();
    let transaction = Transaction {
        body: payment,
        authorization: RoleLists::new(list(vec![signature]), list(vec![])).unwrap(),
    };
    let mut wire = transaction.encode();
    assert_eq!(wire, [bytes, transaction.authorization.encode()].concat());
    let decoded_tx = decode_exact::<Transaction>(&wire).unwrap();
    assert_eq!(decoded_tx, transaction);
    let enabled = SchemeSet::single(SignatureScheme::SlhBlake2s128f);
    assert_eq!(decoded_tx.verify_stateless(NetworkId(42), enabled), Ok(id));
    assert_eq!(
        decoded_tx.verify_stateless(NetworkId(43), enabled),
        Err(TransactionError::Signatures {
            action: PolicyAction::Transfer(index),
            error: RoleListError::InvalidSignature(SignaturePosition::Sender(0)),
        })
    );
    assert_eq!(
        decoded_tx.verify_stateless(
            NetworkId(42),
            SchemeSet::single(SignatureScheme::SlhBlake2s128s)
        ),
        Err(TransactionError::Signatures {
            action: PolicyAction::Transfer(index),
            error: RoleListError::DisabledScheme(SignaturePosition::Sender(0)),
        })
    );
    assert_eq!(
        decode_exact::<Transaction>(&wire[..wire.len() - 1]),
        Err(DecodeError::UnexpectedEnd {
            needed: 1,
            remaining: 0
        })
    );
    wire.push(0);
    assert_eq!(
        decode_exact::<Transaction>(&wire),
        Err(DecodeError::TrailingBytes { num_bytes: 1 })
    );
}

#[test]
fn test_alert_has_only_a_level_and_triplet_indices_are_bounded() {
    let clear = Action::Alert(Delay::Zero);
    assert_eq!(clear.action(), PolicyAction::Alert);
    assert_eq!(clear.encode(), [2, 0]);
    assert_eq!(decode_exact::<Action>(&[2, 0]), Ok(clear));
    assert_eq!(
        decode_exact::<Action>(&[2, 11]),
        Ok(Action::Alert(Delay::EightWeeks))
    );
    assert_eq!(
        decode_exact::<Action>(&[2, 12]),
        Err(DecodeError::UnknownTag {
            type_name: "Delay",
            tag: 12
        })
    );
    assert_eq!(
        decode_exact::<Action>(&[3]),
        Err(DecodeError::UnknownTag {
            type_name: "Action",
            tag: 3
        })
    );
    assert_eq!(
        decode_exact::<Action>(&[0, 0, 17]),
        Err(DecodeError::LengthOverCap {
            type_name: "Action.transfers",
            len: 17,
            cap: 16
        })
    );
    for tag in [0, 1] {
        assert_eq!(
            decode_exact::<Action>(&[tag, 6]),
            Err(DecodeError::Invalid {
                type_name: "TripletIndex",
                reason: "index exceeds the triplet list limit",
            })
        );
    }
}

#[test]
fn test_body_check_rejects_empty_transfers_zero_amounts_and_non_alert_durations() {
    let enabled = SchemeSet::single(SignatureScheme::SlhBlake2s128s);
    let index = TripletIndex::new(0).unwrap();
    let payment = |entries| body(Action::Transfer(index, list(entries)));
    assert_eq!(
        payment(vec![]).check(enabled),
        Err(ActionBodyError::EmptyTransferList)
    );
    let transfer = Transfer {
        recipient: [3; 32].into(),
        amount: Amount(0),
    };
    assert_eq!(
        payment(vec![transfer]).check(enabled),
        Err(ActionBodyError::ZeroTransferAmount)
    );

    for tag in 0..=11 {
        let alert = decode_exact::<Action>(&[2, tag]).unwrap();
        let result = body(alert).check(enabled);
        if matches!(tag, 0 | 3..=9) {
            assert_eq!(result, Ok(()), "delay tag {tag}");
        } else {
            assert_eq!(
                result,
                Err(ActionBodyError::InvalidAlertLevel),
                "delay tag {tag}"
            );
        }
    }
}

#[test]
fn test_recipient_rules_check_the_sender_then_the_first_unordered_pair() {
    let check = |addresses: &[u8]| {
        let entries = addresses
            .iter()
            .map(|&byte| Transfer {
                recipient: [byte; 32].into(),
                amount: Amount(1),
            })
            .collect();
        body(Action::Transfer(
            TripletIndex::new(0).unwrap(),
            list(entries),
        ))
        .check(SchemeSet::single(SignatureScheme::SlhBlake2s128s))
    };
    assert_eq!(check(&[1, 2, 3]), Ok(()));
    assert_eq!(check(&[0x11]), Err(ActionBodyError::SelfTransfer));
    assert_eq!(check(&[2, 1, 0x11]), Err(ActionBodyError::SelfTransfer));
    assert_eq!(check(&[2, 2, 1]), Err(ActionBodyError::DuplicateRecipient));
    assert_eq!(
        check(&[1, 2, 1]),
        Err(ActionBodyError::InvalidRecipientOrder)
    );
}

#[test]
fn test_largest_policy_change_with_two_full_signature_lists() {
    let scheme = SignatureScheme::SlhDsaSha2_128f;
    let first_key = |byte| PublicKey::new(scheme, &[byte; 32]).unwrap();
    let keys = (1..=12)
        .map(|byte| {
            let second_key = PublicKey::new(SignatureScheme::SlhBlake2s128f, &[byte; 32]).unwrap();
            LogicalKey::new(first_key(byte), Some(second_key)).unwrap()
        })
        .collect();
    let triplets = list(
        (7..=12)
            .map(|count| Triplet::new(true, count, Delay::OneWeek).unwrap())
            .collect(),
    );
    let policy = AccountPolicy::new(
        list(keys),
        triplets.clone(),
        triplets,
        Some([8; 32].into()),
        list((1..=6).map(|byte| [byte; 32].into()).collect()),
        Some(12),
        Some(1),
    )
    .unwrap();
    let index = TripletIndex::new(5).unwrap();
    let mut change = body(Action::ChangeConfig(index, policy));
    change.metadata = Some(Metadata([0; 32]));
    assert_eq!(change.payload.action(), PolicyAction::ChangeConfig(index));
    assert_eq!(change.check(SchemeSet::single(scheme)), Ok(()));
    assert_eq!(
        change.check(SchemeSet::single(SignatureScheme::SlhBlake2s128s)),
        Err(ActionBodyError::InvalidPolicy(PolicyError::NoEnabledScheme))
    );
    let bytes = change.encode();
    assert_eq!(bytes.len(), 1181);
    assert_eq!(&bytes[73..75], &[1, 5]);

    // Fill both roles with maximum-width entries for a codec test, without signing.
    let signature = Signature::new(scheme, &vec![0; scheme.signature_bytes()]).unwrap();
    let role = list(
        (1..=12)
            .map(|byte| Authorization::new(first_key(byte), signature.clone()).unwrap())
            .collect(),
    );
    let transaction = Transaction {
        body: change,
        authorization: RoleLists::new(role.clone(), role).unwrap(),
    };
    let wire = transaction.encode();
    assert_eq!(wire.len(), 412_087);
    assert_eq!(transaction.encoded_len(), Transaction::MAX_ENCODED_BYTES);
    assert_eq!(transaction.encoded_len(), wire.len());
    assert_eq!(transaction.body.encoded_len(), bytes.len());
    assert_eq!(decode_exact::<Transaction>(&wire), Ok(transaction));
}

#[test]
fn test_two_empty_lists_decode_but_cannot_authorize_an_initial_transfer() {
    let payment = body(Action::Transfer(
        TripletIndex::new(0).unwrap(),
        list(vec![Transfer {
            recipient: [3; 32].into(),
            amount: Amount(1),
        }]),
    ));
    let wire = [payment.encode(), vec![0, 0]].concat();
    let transaction = decode_exact::<Transaction>(&wire).unwrap();
    let enabled = SchemeSet::single(SignatureScheme::SlhBlake2s128f);
    assert_eq!(transaction.encode(), wire);
    assert_eq!(
        transaction.verify_stateless(NetworkId(42), enabled),
        Ok(payment.action_hash(NetworkId(42)))
    );
    assert_eq!(
        transaction.body.authorize(
            &transaction.authorization.signers(),
            |address| {
                assert_eq!(address, payment.sender);
                PolicyRef::Initial
            },
            enabled,
            &[]
        ),
        Err(SignerError::SenderCount {
            expected: 1,
            actual: 0
        })
    );
}

#[test]
fn test_duplicate_watcher_keeps_the_action_and_the_list_position() {
    let scheme = SignatureScheme::SlhBlake2s128f;
    let entry = Authorization::new(
        PublicKey::new(scheme, &[2; 32]).unwrap(),
        Signature::new(scheme, &vec![0; scheme.signature_bytes()]).unwrap(),
    )
    .unwrap()
    .encode();
    let wire = [
        body(Action::Alert(Delay::TwoHours)).encode(),
        vec![2],
        entry.clone(),
        entry,
        vec![0],
    ]
    .concat();
    assert_eq!(
        decode_exact::<Transaction>(&wire),
        Err(DecodeError::InvalidPolicySignatures {
            action: PolicyAction::Alert,
            error: RoleListError::DuplicateSigner(SignaturePosition::Sender(1))
        })
    );
}

#[test]
fn test_authorization_uses_the_active_guardian_and_rechecks_slot_safety() {
    let scheme = SignatureScheme::SlhBlake2s128f;
    let fallback = SignatureScheme::SlhDsaSha2_128f;
    let enabled = SchemeSet::new(&[scheme, fallback]).unwrap();
    let key = PublicKey::new(scheme, &[3; 32]).unwrap();
    let other = PublicKey::new(fallback, &[4; 32]).unwrap();
    let guardian = key.address();
    let active = AccountPolicy::new(
        list(vec![LogicalKey::new(key.clone(), Some(other)).unwrap()]),
        list(vec![Triplet::new(true, 1, Delay::OneDay).unwrap()]),
        list(vec![Triplet::INITIAL]),
        Some(guardian),
        list(vec![]),
        None,
        Some(1),
    )
    .unwrap();
    let payment = body(Action::Transfer(
        TripletIndex::new(0).unwrap(),
        list(vec![Transfer {
            recipient: [3; 32].into(),
            amount: Amount(1),
        }]),
    ));
    let signers = RoleLists::new(list(vec![key.clone()]), list(vec![key.clone()])).unwrap();
    let mut reads = Vec::new();
    let result = payment.authorize(
        &signers,
        |address| {
            reads.push(address);
            if address == payment.sender {
                PolicyRef::Stored(&active)
            } else {
                PolicyRef::Initial
            }
        },
        enabled,
        &[],
    );
    assert_eq!(reads, [payment.sender, guardian]);
    assert_eq!(result, Ok(Delay::OneDay));
    assert_eq!(
        payment.authorize(
            &signers,
            |address| if address == payment.sender {
                PolicyRef::Stored(&active)
            } else {
                PolicyRef::Initial
            },
            enabled,
            &[scheme]
        ),
        Err(SignerError::WrongScheme(SignaturePosition::Sender(0)))
    );
    let alert = body(Action::Alert(Delay::Zero));
    let watcher = RoleLists::new(list(vec![key]), list(vec![])).unwrap();
    assert_eq!(
        alert.authorize(
            &watcher,
            |address| {
                assert_eq!(address, alert.sender);
                PolicyRef::Stored(&active)
            },
            enabled,
            &[]
        ),
        Ok(Delay::Zero)
    );
}

#[test]
fn test_signature_errors_identify_the_action_and_entry() {
    let duplicate = DecodeError::InvalidPolicySignatures {
        action: PolicyAction::Alert,
        error: RoleListError::DuplicateSigner(SignaturePosition::Sender(1)),
    };
    assert_eq!(
        duplicate.to_string(),
        "duplicate signer at sender signature 1 for watcher alert"
    );
    let disabled = TransactionError::Signatures {
        action: PolicyAction::Transfer(TripletIndex::new(2).unwrap()),
        error: RoleListError::DisabledScheme(SignaturePosition::Sender(0)),
    };
    assert_eq!(
        disabled.to_string(),
        "disabled signature scheme at sender signature 0 for transfer with triplet 2"
    );
}

fn body(payload: Action) -> ActionBody {
    ActionBody {
        version: TransactionVersion::V1,
        sender: Address::from([0x11; 32]),
        nonce: Nonce(7),
        price: GasPrice(5),
        priority: GasPrice(3),
        payload,
        metadata: None,
    }
}

fn list<T, const MAX: u16>(items: Vec<T>) -> BoundedVec<T, MAX> {
    BoundedVec::new(items).unwrap()
}
