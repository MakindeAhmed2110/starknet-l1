use ledger_core::{
    AccountAuthorization, AccountDeclaration, AccountDefinition, AccountDelays, DecodeError,
    Digest, Encode, KeyHash, MAX_KEYS, Salt, SignerSet, TxHash, decode_exact,
};
use proptest::prelude::*;

use crate::authorization_proof::AuthorizationEntry;
use crate::authorization_record::{
    AuthorizationRecord, CoveredRecordError, KeyBitOutOfRange, KeyBits, RecordError, RecordSigners,
    covered_entries, covered_signers, record_of,
};
use crate::transaction::test_support::{
    TEST_SCHEME, body, key_hash as test_key_hash, signed_by, transaction,
};
use crate::transaction::{ActionBody, SignatureScheme, Transaction, TransactionBody};

fn key_hash(byte: u8) -> KeyHash {
    KeyHash(Digest([byte; 32]))
}

/// A definition with the keys `bytes`, which must be increasing, and a threshold of 1.
fn definition(bytes: &[u8]) -> AccountDefinition {
    let key_hashes = bytes.iter().copied().map(key_hash).collect();
    AccountDefinition::new(
        key_hashes,
        1,
        AccountDelays::without_recovery(0).unwrap(),
        vec![],
        None,
    )
    .expect("a valid definition")
}

fn covered(owner_byte: u8, custody_byte: u8) -> AuthorizationRecord {
    AuthorizationRecord::Covered {
        owner_keys: KeyBits::from_byte(owner_byte),
        custody_keys: KeyBits::from_byte(custody_byte),
    }
}

#[test]
fn a_record_is_one_to_three_bytes_by_what_it_says() {
    assert_eq!(AuthorizationRecord::NotCovered.encode(), vec![0]);
    // The second and the third key of the account signed.
    assert_eq!(covered(0b110, 0).encode(), vec![1, 0b110]);
    // With the custodian's first key.
    assert_eq!(covered(0b110, 0b1).encode(), vec![2, 0b110, 0b1]);
    // Covered, with no key named: the encoding allows it, and no transaction has it.
    assert_eq!(covered(0, 0).encode(), vec![1, 0]);
}

#[test]
fn encodings_that_are_not_a_record_s_own_are_refused() {
    assert_eq!(
        decode_exact::<AuthorizationRecord>(&[3]),
        Err(DecodeError::UnknownTag {
            type_name: "AuthorizationRecord",
            tag: 3
        })
    );
    // Co-signed by no custodian key is the record of one not co-signed, which has its own
    // encoding.
    assert_eq!(
        decode_exact::<AuthorizationRecord>(&[2, 0b1, 0]),
        Err(DecodeError::Empty {
            type_name: "AuthorizationRecord.custody_keys"
        })
    );
    for truncated in [&[][..], &[1], &[2], &[2, 0b1]] {
        assert!(
            matches!(
                decode_exact::<AuthorizationRecord>(truncated),
                Err(DecodeError::UnexpectedEnd { .. })
            ),
            "{truncated:?}"
        );
    }
    for extended in [&[0, 0][..], &[1, 0b1, 0], &[2, 0b1, 0b1, 0]] {
        assert_eq!(
            decode_exact::<AuthorizationRecord>(extended),
            Err(DecodeError::TrailingBytes { num_bytes: 1 }),
            "{extended:?}"
        );
    }
}

#[test]
fn bits_name_the_keys_of_a_definition_in_its_order() {
    let three_keys = definition(&[10, 20, 30]);
    assert_eq!(KeyBits::NONE.key_hashes(&three_keys), Ok(vec![]));
    assert_eq!(
        KeyBits::from_byte(0b101).key_hashes(&three_keys),
        Ok(vec![key_hash(10), key_hash(30)])
    );
    assert_eq!(KeyBits::from_byte(0b101).num_keys(), 2);
    // The same bits under another definition are other keys.
    assert_eq!(
        KeyBits::from_byte(0b101).key_hashes(&definition(&[1, 2, 3, 4])),
        Ok(vec![key_hash(1), key_hash(3)])
    );
    // A bit past the last key names no key: the lowest such bit is reported.
    assert_eq!(
        KeyBits::from_byte(0b1_1001).key_hashes(&three_keys),
        Err(KeyBitOutOfRange {
            index: 3,
            num_keys: 3
        })
    );
}

#[test]
fn a_record_names_its_signers_and_gives_the_proof_its_entries_owner_first() {
    let (account, custodian) = (definition(&[10, 20, 30]), definition(&[5, 6]));
    let signers = RecordSigners::of_covered(
        KeyBits::from_byte(0b110),
        KeyBits::from_byte(0b01),
        &account,
        Some(&custodian),
    )
    .expect("keys of the definitions");
    assert_eq!(
        signers,
        RecordSigners {
            owner: vec![key_hash(20), key_hash(30)],
            custodian: vec![key_hash(5)],
        }
    );
    let tx_id = TxHash(Digest([7; 32]));
    assert_eq!(
        signers.entries(tx_id).collect::<Vec<_>>(),
        [20, 30, 5].map(|byte| AuthorizationEntry {
            tx_id,
            key_hash: key_hash(byte)
        })
    );
    // A record that names no key has no signers, and so no entries.
    let nobody =
        RecordSigners::of_covered(KeyBits::NONE, KeyBits::NONE, &account, None).expect("no bits");
    assert_eq!(nobody, RecordSigners::default());
    assert_eq!(nobody.entries(tx_id).count(), 0);
}

#[test]
fn a_record_that_names_a_key_no_definition_has_is_refused_with_whose_it_is() {
    let (account, custodian) = (definition(&[10, 20]), definition(&[5]));
    assert_eq!(
        RecordSigners::of_covered(KeyBits::from_byte(0b100), KeyBits::NONE, &account, None),
        Err(RecordError::Owner(KeyBitOutOfRange {
            index: 2,
            num_keys: 2
        }))
    );
    assert_eq!(
        RecordSigners::of_covered(
            KeyBits::from_byte(0b1),
            KeyBits::from_byte(0b10),
            &account,
            Some(&custodian)
        ),
        Err(RecordError::Custodian(KeyBitOutOfRange {
            index: 1,
            num_keys: 1
        }))
    );
    // Custodian bits on a transaction that is not signed with a custodian.
    assert_eq!(
        RecordSigners::of_covered(
            KeyBits::from_byte(0b1),
            KeyBits::from_byte(0b1),
            &account,
            None
        ),
        Err(RecordError::UnexpectedCustodianKeys)
    );
    // With a custodian's definition and no custodian bits the record is taken: that the
    // custodian's threshold is not met is execution's to say.
    assert_eq!(
        RecordSigners::of_covered(
            KeyBits::from_byte(0b1),
            KeyBits::NONE,
            &account,
            Some(&custodian)
        ),
        Ok(RecordSigners {
            owner: vec![key_hash(10)],
            custodian: vec![],
        })
    );
}

/// Any record, as the bytes it is made of.
fn any_record() -> impl Strategy<Value = AuthorizationRecord> {
    prop_oneof![
        Just(AuthorizationRecord::NotCovered),
        (any::<u8>(), any::<u8>())
            .prop_map(|(owner_byte, custody_byte)| covered(owner_byte, custody_byte)),
        any::<u8>().prop_map(|owner_byte| covered(owner_byte, 0)),
    ]
}

proptest! {
    #[test]
    fn any_record_round_trips(record in any_record()) {
        prop_assert_eq!(decode_exact::<AuthorizationRecord>(&record.encode()), Ok(record));
    }

    /// Every byte string is refused or decodes to a record that encodes to the same bytes.
    #[test]
    fn any_bytes_are_refused_or_are_a_record_s_one_encoding(
        bytes in proptest::collection::vec(any::<u8>(), 0..5),
    ) {
        if let Ok(record) = decode_exact::<AuthorizationRecord>(&bytes) {
            prop_assert_eq!(record.encode(), bytes);
        }
    }

    /// The bits of a definition's keys name exactly the keys at the set bits, in its order.
    #[test]
    fn bits_name_the_keys_at_the_set_bits(num_keys in 1usize..=8, byte in any::<u8>()) {
        let keys: Vec<u8> = (1..=num_keys).map(|index| u8::try_from(index * 10).unwrap()).collect();
        let definition = definition(&keys);
        let bits = KeyBits::from_byte(byte);
        match bits.key_hashes(&definition) {
            Ok(named) => {
                let keys_at_set_bits: Vec<KeyHash> = keys
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| byte >> index & 1 == 1)
                    .map(|(_, key)| key_hash(*key))
                    .collect();
                prop_assert_eq!(named, keys_at_set_bits);
            }
            Err(error) => {
                prop_assert_eq!(error.num_keys, num_keys);
                prop_assert!(error.index >= num_keys);
                prop_assert!(byte >> num_keys != 0);
            }
        }
    }
}

#[test]
fn test_a_first_transaction_is_covered_by_its_declared_key_when_its_scheme_is_proven() {
    let transaction = transaction(1, 0, 1, 2, 10);
    let record = record_of(&transaction, |scheme| scheme == TEST_SCHEME);
    assert_eq!(record, covered(0b1, 0));
    assert_eq!(
        record_of(&transaction, |scheme| {
            scheme == SignatureScheme::SlhDsaSha2_128s
        }),
        AuthorizationRecord::NotCovered
    );

    // The record names the declaration's one key, and the entry is of that key.
    let signers = RecordSigners {
        owner: vec![test_key_hash(1)],
        custodian: vec![],
    };
    assert_eq!(
        covered_signers(&transaction.body(), record),
        Ok(Some(signers.clone()))
    );
    assert_eq!(
        RecordSigners::of_signatures(transaction.signer_key_hashes()),
        signers
    );
    assert_eq!(
        covered_entries(&transaction.body(), record),
        Ok(vec![AuthorizationEntry {
            tx_id: transaction.tx_hash(),
            key_hash: test_key_hash(1),
        }])
    );
    assert_eq!(
        covered_signers(&transaction.body(), AuthorizationRecord::NotCovered),
        Ok(None)
    );
    assert_eq!(
        covered_entries(&transaction.body(), AuthorizationRecord::NotCovered),
        Ok(vec![])
    );
}

#[test]
fn test_a_first_transaction_names_the_position_of_its_key_in_the_declaration() {
    // The account's keys in increasing order, the signer's among them.
    let mut key_hashes = vec![test_key_hash(1), key_hash(0), key_hash(0xff)];
    key_hashes.sort();
    let signer_index = key_hashes
        .iter()
        .position(|key_hash| *key_hash == test_key_hash(1))
        .unwrap();
    let declaration = AccountDeclaration {
        definition: AccountDefinition::new(
            key_hashes,
            1,
            AccountDelays::without_recovery(0).unwrap(),
            vec![],
            None,
        )
        .unwrap(),
        salt: Salt([1; 32]),
    };
    let body = ActionBody {
        sender: declaration.address(),
        declaration: Some(declaration),
        ..body(1, 0, 1, 2, 10)
    };
    let transaction = signed_by(1, body);
    let record = record_of(&transaction, |_| true);
    assert_eq!(record, covered(1 << signer_index, 0));
    assert_eq!(
        covered_signers(&transaction.body(), record),
        Ok(Some(RecordSigners {
            owner: vec![test_key_hash(1)],
            custodian: vec![],
        }))
    );
}

#[test]
fn test_a_transaction_whose_keys_only_the_state_names_is_not_covered() {
    // A later transaction carries no declaration.
    assert_eq!(
        record_of(&transaction(1, 1, 1, 2, 10), |_| true),
        AuthorizationRecord::NotCovered
    );
    // A first transaction signed by a key its declaration does not hold.
    assert_eq!(
        record_of(&signed_by(7, body(1, 0, 1, 2, 10)), |_| true),
        AuthorizationRecord::NotCovered
    );
    // A first transaction that carries a custody authorization.
    let Transaction::Action {
        body: signed_body,
        authorization,
    } = transaction(1, 0, 1, 2, 10);
    let with_custody = Transaction::Action {
        body: signed_body,
        authorization: AccountAuthorization {
            custody: Some(authorization.owner.clone()),
            ..authorization
        },
    };
    assert_eq!(
        record_of(&with_custody, |_| true),
        AuthorizationRecord::NotCovered
    );
}

#[test]
fn test_a_record_of_two_keys_is_refused_even_where_the_threshold_asks_for_two() {
    // The account's two keys and a threshold of both: a copy carries one owner signature,
    // so it never meets the threshold, and a record of both keys would.
    let declaration = AccountDeclaration {
        definition: AccountDefinition::new(
            vec![key_hash(1), key_hash(2)],
            2,
            AccountDelays::without_recovery(0).unwrap(),
            vec![],
            None,
        )
        .unwrap(),
        salt: Salt([1; 32]),
    };
    let first = TransactionBody::Action(Box::new(ActionBody {
        sender: declaration.address(),
        declaration: Some(declaration),
        ..body(1, 0, 1, 2, 10)
    }));
    assert_eq!(
        covered_signers(&first, covered(0b11, 0)),
        Err(CoveredRecordError::NotOneKey { num_keys: 2 })
    );
    assert_eq!(
        covered_entries(&first, covered(0b11, 0)),
        Err(CoveredRecordError::NotOneKey { num_keys: 2 })
    );
    // One key is what a copy can carry: the record stands, and execution finds the
    // threshold not met, as it does for the copy.
    assert_eq!(
        covered_signers(&first, covered(0b10, 0)),
        Ok(Some(RecordSigners {
            owner: vec![key_hash(2)],
            custodian: vec![],
        }))
    );
}

#[test]
fn test_a_covered_record_no_first_transaction_can_have_gives_no_signers() {
    let first = transaction(1, 0, 1, 2, 10).body();
    let later = transaction(1, 1, 1, 2, 10).body();
    let with_guardian = TransactionBody::Action(Box::new(ActionBody {
        signer_set: SignerSet::Both,
        ..body(1, 0, 1, 2, 10)
    }));
    let out_of_range = |index| {
        CoveredRecordError::Record(RecordError::Owner(KeyBitOutOfRange { index, num_keys: 1 }))
    };
    let cases = [
        (
            &first,
            covered(0, 0),
            CoveredRecordError::NotOneKey { num_keys: 0 },
        ),
        (&first, covered(0b10, 0), out_of_range(1)),
        (&first, covered(0b11, 0), out_of_range(1)),
        (
            &first,
            covered(0b1, 0b1),
            CoveredRecordError::Record(RecordError::UnexpectedCustodianKeys),
        ),
        (&later, covered(0b1, 0), CoveredRecordError::NoDeclaration),
        (
            &with_guardian,
            covered(0b1, 0),
            CoveredRecordError::SignedWithGuardian,
        ),
    ];
    for (body, record, error) in cases {
        assert_eq!(covered_signers(body, record), Err(error), "{record:?}");
        assert_eq!(covered_entries(body, record), Err(error), "{record:?}");
    }
}

#[test]
fn test_record_signers_encode_as_two_counted_lists_of_key_hashes() {
    let signers = RecordSigners {
        owner: vec![key_hash(3), key_hash(1)],
        custodian: vec![key_hash(7)],
    };
    let mut bytes = vec![2];
    bytes.extend_from_slice(&[3; 32]);
    bytes.extend_from_slice(&[1; 32]);
    bytes.push(1);
    bytes.extend_from_slice(&[7; 32]);
    assert_eq!(signers.encode(), bytes);
    assert_eq!(decode_exact::<RecordSigners>(&bytes), Ok(signers));
    // No keys at all: two zero counts.
    assert_eq!(RecordSigners::default().encode(), vec![0, 0]);
    assert_eq!(
        decode_exact::<RecordSigners>(&[0, 0]),
        Ok(RecordSigners::default())
    );
}

#[test]
fn test_record_signers_of_more_keys_than_a_definition_has_or_cut_short_do_not_decode() {
    // As many keys as a definition can have, for each role.
    let full = RecordSigners {
        owner: vec![key_hash(1); MAX_KEYS],
        custodian: vec![key_hash(2); MAX_KEYS],
    };
    let bytes = full.encode();
    assert_eq!(decode_exact::<RecordSigners>(&bytes), Ok(full));
    // One more, of either role.
    let num_over = u8::try_from(MAX_KEYS + 1).unwrap();
    let mut owner_over = vec![num_over];
    owner_over.extend_from_slice(&[1; 32 * (MAX_KEYS + 1)]);
    owner_over.push(0);
    assert_eq!(
        decode_exact::<RecordSigners>(&owner_over),
        Err(DecodeError::LengthOverCap {
            type_name: "RecordSigners.owner",
            len: u64::from(num_over),
            cap: MAX_KEYS,
        })
    );
    assert_eq!(
        decode_exact::<RecordSigners>(&[0, num_over]),
        Err(DecodeError::LengthOverCap {
            type_name: "RecordSigners.custodian",
            len: u64::from(num_over),
            cap: MAX_KEYS,
        })
    );
    // Cut short, and with a byte after the value.
    assert_eq!(
        decode_exact::<RecordSigners>(&bytes[..bytes.len() - 1]),
        Err(DecodeError::UnexpectedEnd {
            needed: 32,
            remaining: 31
        })
    );
    assert_eq!(
        decode_exact::<RecordSigners>(&[0, 0, 0]),
        Err(DecodeError::TrailingBytes { num_bytes: 1 })
    );
}
