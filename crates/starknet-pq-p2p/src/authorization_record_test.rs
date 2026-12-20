use ledger_core::{
    DecodeError, Delay, Digest, Encode, KeyHash, MAX_LOGICAL_KEYS, PolicyRef, RoleLists, TxHash,
    decode_exact,
};
use proptest::prelude::*;

use crate::authorization_record::{
    AuthorizationRecord, KeyBits, NotTheSigners, RecordSigners, SignerKeys, check_record,
    covered_entries, record_of,
};
use crate::transaction::test_support::{TEST_SCHEME, policy, transaction};
use crate::transaction::{SignatureScheme, Transaction};
use starknet_pq_authorization_proof::AuthorizationEntry;

fn key_hash(byte: u8) -> KeyHash {
    KeyHash(Digest([byte; 32]))
}

const MAX_KEYS: usize = MAX_LOGICAL_KEYS as usize;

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
    // A recovery: the custodian's first key alone, and no key of the account's.
    assert_eq!(covered(0, 0b1).encode(), vec![2, 0, 0b1]);
    assert_eq!(
        decode_exact::<AuthorizationRecord>(&[2, 0, 0b1]),
        Ok(covered(0, 0b1))
    );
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
fn test_signers_give_the_proof_its_entries_owner_first() {
    let signers = RecordSigners {
        owner: vec![key_hash(20), key_hash(30)],
        custodian: vec![key_hash(5)],
    };
    let tx_hash = TxHash(Digest([7; 32]));
    let entries = [20, 30, 5].map(|byte| AuthorizationEntry {
        tx_hash,
        key_hash: key_hash(byte),
    });
    assert_eq!(signers.entries(tx_hash).collect::<Vec<_>>(), entries);
    // A covered record's entries are those of the keys that signed, and a record that is not
    // covered has none, whoever signed.
    assert_eq!(
        covered_entries(tx_hash, covered(0b110, 0b1), &signers),
        entries.to_vec()
    );
    assert_eq!(
        covered_entries(tx_hash, AuthorizationRecord::NotCovered, &signers),
        vec![]
    );
    assert_eq!(RecordSigners::default().entries(tx_hash).count(), 0);
    // A recovery's are the guardian's alone.
    let guardian_alone = RecordSigners {
        owner: vec![],
        custodian: vec![key_hash(5)],
    };
    assert_eq!(
        covered_entries(tx_hash, covered(0, 0b1), &guardian_alone),
        vec![AuthorizationEntry {
            tx_hash,
            key_hash: key_hash(5)
        }]
    );
}

#[test]
fn test_signers_in_the_first_eight_positions_are_representable_and_no_others() {
    let nine_keys = policy(&[1, 2, 3, 4, 5, 6, 7, 8, 9], Delay::Zero, vec![]);
    let view = PolicyRef::Stored(&nine_keys);
    let keys: Vec<_> = nine_keys
        .keys()
        .iter()
        .map(|key| key.slots().next().unwrap().clone())
        .collect();
    assert_eq!(KeyBits::for_role(&[], view), Some(KeyBits::NONE));
    for (i, key) in keys[..8].iter().enumerate() {
        assert_eq!(
            KeyBits::for_role(std::slice::from_ref(key), view),
            Some(KeyBits::from_byte(1 << i))
        );
    }
    // Several keys of a role give a bit each.
    assert_eq!(
        KeyBits::for_role(&[keys[0].clone(), keys[3].clone(), keys[6].clone()], view),
        Some(KeyBits::from_byte(0b0100_1001))
    );
    assert_eq!(
        KeyBits::for_role(&keys[..8], view),
        Some(KeyBits::from_byte(0xff))
    );
    // The ninth key has no bit, alone or after keys that have one.
    assert_eq!(KeyBits::for_role(&keys[8..], view), None);
    assert_eq!(KeyBits::for_role(&keys[..9], view), None);
    // One logical key listed twice is not two keys.
    assert_eq!(
        KeyBits::for_role(&[keys[1].clone(), keys[1].clone()], view),
        None
    );
    // A key that is not the policy's has no position.
    let one_other_key = policy(&[20], Delay::Zero, vec![]);
    let stranger = one_other_key.keys()[0].slots().next().unwrap().clone();
    assert_eq!(KeyBits::for_role(&[keys[0].clone(), stranger], view), None);
    // The initial policy has one key, at position 0.
    assert_eq!(
        KeyBits::for_role(&keys[3..4], PolicyRef::Initial),
        Some(KeyBits::from_byte(0b1))
    );
    assert_eq!(KeyBits::for_role(&keys[..2], PolicyRef::Initial), None);
    let empty = SignerKeys::default();
    assert_eq!(
        record_of(&transaction(1, 0, 1, 2, 10), empty, |_| true),
        AuthorizationRecord::NotCovered
    );
    assert_eq!(
        check_record(covered(0, 0), empty),
        Err(NotTheSigners { signer_keys: empty })
    );
}

#[test]
fn test_signer_keys_encode_as_the_owner_s_byte_then_the_custodian_s() {
    let signer_keys = signer_keys(0b1000_0001, 0b10);
    assert_eq!(signer_keys.encode(), vec![0b1000_0001, 0b10]);
    assert_eq!(
        decode_exact::<SignerKeys>(&[0b1000_0001, 0b10]),
        Ok(signer_keys)
    );
    assert_eq!(SignerKeys::default().encode(), vec![0, 0]);
    assert_eq!(
        decode_exact::<SignerKeys>(&[1]),
        Err(DecodeError::UnexpectedEnd {
            needed: 1,
            remaining: 0
        })
    );
    assert_eq!(
        decode_exact::<SignerKeys>(&[1, 0, 0]),
        Err(DecodeError::TrailingBytes { num_bytes: 1 })
    );
}

fn signer_keys(owner_byte: u8, custody_byte: u8) -> SignerKeys {
    SignerKeys {
        owner_keys: KeyBits::from_byte(owner_byte),
        custody_keys: KeyBits::from_byte(custody_byte),
    }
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

    #[test]
    fn test_proof_mask_counts_all_positions(byte in any::<u8>()){
       let mask=KeyBits::from_byte(byte);
       prop_assert_eq!(mask.num_keys(),byte.count_ones());
       prop_assert_eq!(mask.is_empty(),byte==0);
    }
}

#[test]
fn test_a_transaction_is_covered_with_the_keys_that_signed_it_when_its_scheme_is_proven() {
    let transaction = transaction(1, 3, 1, 2, 10);
    // The bits are the caller's, found where the block executed: a later transaction under a
    // policy whose third key signed.
    let record = record_of(&transaction, signer_keys(0b100, 0), |scheme| {
        scheme == TEST_SCHEME
    });
    assert_eq!(record, covered(0b100, 0));
    assert_eq!(
        record_of(&transaction, signer_keys(0b100, 0), |scheme| {
            scheme == SignatureScheme::SlhDsaSha2_128s
        }),
        AuthorizationRecord::NotCovered
    );
}

#[test]
fn test_a_co_signed_transaction_is_covered_when_both_signatures_are_of_a_proven_scheme() {
    let Transaction {
        body: signed_body,
        authorization,
    } = transaction(1, 0, 1, 2, 10);
    let owner = authorization.sender()[0].clone();
    let co_signed = Transaction {
        body: signed_body.clone(),
        authorization: RoleLists::from_single_signers(Some(owner.clone()), Some(owner.clone())),
    };
    assert_eq!(
        record_of(&co_signed, signer_keys(0b1, 0b10), |scheme| {
            scheme == TEST_SCHEME
        }),
        covered(0b1, 0b10)
    );
    // The guardian's alone, a recovery: covered with the guardian's bits and none of the
    // account's.
    let guardian_alone = Transaction {
        body: signed_body,
        authorization: RoleLists::from_single_signers(None, Some(owner)),
    };
    assert_eq!(
        record_of(&guardian_alone, signer_keys(0, 0b10), |scheme| {
            scheme == TEST_SCHEME
        }),
        covered(0, 0b10)
    );
    assert_eq!(
        record_of(&guardian_alone, signer_keys(0, 0b10), |scheme| {
            scheme == SignatureScheme::SlhDsaSha2_128s
        }),
        AuthorizationRecord::NotCovered
    );
    // A proof that covers the owner's signature and not the custodian's does not cover the
    // transaction: the scheme is asked of each signature, and the second answer is no.
    let num_asked = core::cell::Cell::new(0);
    assert_eq!(
        record_of(&co_signed, signer_keys(0b1, 0b10), |_| {
            num_asked.set(num_asked.get() + 1);
            num_asked.get() == 1
        }),
        AuthorizationRecord::NotCovered
    );
    assert_eq!(num_asked.get(), 2);
}

#[test]
fn test_a_covered_record_passes_only_with_the_bits_of_the_keys_that_signed() {
    let found = signer_keys(0b10, 0b1);
    assert_eq!(check_record(covered(0b10, 0b1), found), Ok(()));
    // A record that is not covered names no key.
    assert_eq!(check_record(AuthorizationRecord::NotCovered, found), Ok(()));
    let not_the_signers = Err(NotTheSigners { signer_keys: found });
    for record in [
        // No key, another key, one key more, and each role's bits alone.
        covered(0, 0),
        covered(0b1, 0b1),
        covered(0b11, 0b1),
        covered(0b10, 0),
        covered(0b10, 0b11),
        covered(0, 0b1),
        // The two roles' bits exchanged.
        covered(0b1, 0b10),
    ] {
        assert_eq!(check_record(record, found), not_the_signers, "{record:?}");
    }
    // Custodian bits on a transaction the owner alone signed.
    assert_eq!(
        check_record(covered(0b1, 0b1), signer_keys(0b1, 0)),
        Err(NotTheSigners {
            signer_keys: signer_keys(0b1, 0)
        })
    );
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
fn test_record_signers_of_more_keys_than_a_policy_has_or_cut_short_do_not_decode() {
    // As many signatures as each role permits.
    let full = RecordSigners {
        owner: vec![key_hash(1); MAX_KEYS],
        custodian: vec![key_hash(2); 6],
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
        decode_exact::<RecordSigners>(&[0, 7]),
        Err(DecodeError::LengthOverCap {
            type_name: "RecordSigners.custodian",
            len: 7,
            cap: 6,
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
