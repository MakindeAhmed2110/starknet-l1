use ledger_core::{
    AccountAuthorization, DecodeError, Digest, Encode, KeyHash, TxHash, decode_exact,
};
use proptest::prelude::*;

use crate::authorization_record::RecordSigners;
use crate::transaction::Transaction;
use crate::transaction::test_support::{key_hash, transaction};
use crate::tx_list_entry::{TxListEntry, listed_tx_ids};

#[test]
fn test_an_entry_encodes_its_id_its_owners_key_hash_and_the_guardians_behind_a_presence_byte() {
    let owner_only = entry(1, 2, None);
    let mut expected = [[1; 32], [2; 32]].concat();
    expected.push(0);
    assert_eq!(owner_only.encode(), expected);
    assert_eq!(expected.len(), TxListEntry::MIN_ENCODED_BYTES);

    let co_signed = entry(1, 2, Some(3));
    let mut expected = [[1; 32], [2; 32]].concat();
    expected.push(1);
    expected.extend([3; 32]);
    assert_eq!(co_signed.encode(), expected);
    assert_eq!(expected.len(), TxListEntry::MAX_ENCODED_BYTES);
}

#[test]
fn test_a_presence_byte_other_than_0_or_1_is_refused() {
    let mut bytes = entry(1, 2, None).encode();
    bytes[64] = 2;
    assert_eq!(
        decode_exact::<TxListEntry>(&bytes),
        Err(DecodeError::UnknownTag {
            type_name: "TxListEntry.custodian",
            tag: 2
        })
    );
}

#[test]
fn test_a_truncated_entry_is_refused_at_the_read_that_does_not_fit() {
    let bytes = entry(1, 2, Some(3)).encode();
    for len in 0..bytes.len() {
        let (needed, remaining) = match len {
            0..32 => (32, len),
            32..64 => (32, len - 32),
            64 => (1, 0),
            _ => (32, len - 65),
        };
        assert_eq!(
            decode_exact::<TxListEntry>(&bytes[..len]),
            Err(DecodeError::UnexpectedEnd { needed, remaining }),
            "truncated to {len} bytes"
        );
    }
    // Without the guardian's key hash, the entry ends at the presence byte.
    let mut owner_only = entry(1, 2, None).encode();
    owner_only.push(0);
    assert_eq!(
        decode_exact::<TxListEntry>(&owner_only),
        Err(DecodeError::TrailingBytes { num_bytes: 1 })
    );
}

#[test]
fn test_the_entry_of_a_transaction_names_the_keys_of_its_signatures() {
    let signed = transaction(1, 0, 1, 2, 10);
    assert_eq!(
        TxListEntry::of_transaction(&signed),
        TxListEntry {
            tx_id: signed.tx_hash(),
            owner: key_hash(1),
            custodian: None,
        }
    );

    let Transaction::Action {
        body,
        authorization,
    } = signed;
    let guardians = transaction(3, 0, 1, 2, 10);
    let co_signed = Transaction::Action {
        body,
        authorization: AccountAuthorization {
            custody: Some(guardians.account_authorization().owner.clone()),
            ..authorization
        },
    };
    assert_eq!(
        TxListEntry::of_transaction(&co_signed),
        TxListEntry {
            tx_id: co_signed.tx_hash(),
            owner: key_hash(1),
            custodian: Some(key_hash(3)),
        }
    );
}

#[test]
fn test_an_entry_is_made_of_one_owner_key_and_at_most_one_guardian_key() {
    let tx_id = TxHash::from([9; 32]);
    let signers = |owner: &[u8], custodian: &[u8]| RecordSigners {
        owner: owner.iter().copied().map(test_key_hash).collect(),
        custodian: custodian.iter().copied().map(test_key_hash).collect(),
    };
    for (owner, custodian, expected) in [
        (&[2][..], &[][..], Some(entry(9, 2, None))),
        (&[2], &[3], Some(entry(9, 2, Some(3)))),
        (&[], &[], None),
        (&[], &[3], None),
        (&[2, 4], &[], None),
        (&[2], &[3, 4], None),
    ] {
        let record_signers = signers(owner, custodian);
        let made = TxListEntry::of_signers(tx_id, &record_signers);
        assert_eq!(made, expected, "owner {owner:?}, guardian {custodian:?}");
        if let Some(made) = made {
            assert_eq!(made.signers(), record_signers);
        }
    }
}

#[test]
fn test_the_ids_of_a_list_are_in_its_order() {
    let tx_list = [entry(3, 1, None), entry(1, 2, Some(4)), entry(2, 1, None)];
    assert_eq!(
        listed_tx_ids(&tx_list),
        vec![
            TxHash::from([3; 32]),
            TxHash::from([1; 32]),
            TxHash::from([2; 32])
        ]
    );
}

proptest! {
    #[test]
    fn test_an_entry_round_trips_and_its_encoding_has_its_stated_length(
        tx_id in any::<[u8; 32]>(),
        owner in any::<[u8; 32]>(),
        custodian in proptest::option::of(any::<[u8; 32]>()),
    ) {
        let listed = TxListEntry {
            tx_id: TxHash::from(tx_id),
            owner: KeyHash(Digest(owner)),
            custodian: custodian.map(|bytes| KeyHash(Digest(bytes))),
        };
        let bytes = listed.encode();
        let expected_len = if custodian.is_some() {
            TxListEntry::MAX_ENCODED_BYTES
        } else {
            TxListEntry::MIN_ENCODED_BYTES
        };
        prop_assert_eq!(bytes.len(), expected_len);
        prop_assert_eq!(decode_exact::<TxListEntry>(&bytes), Ok(listed));
    }
}

/// The entry of ID `[tx_id; 32]` signed by the keys with hashes `[owner; 32]` and, if given,
/// `[custodian; 32]`.
fn entry(tx_id: u8, owner: u8, custodian: Option<u8>) -> TxListEntry {
    TxListEntry {
        tx_id: TxHash::from([tx_id; 32]),
        owner: test_key_hash(owner),
        custodian: custodian.map(test_key_hash),
    }
}

fn test_key_hash(byte: u8) -> KeyHash {
    KeyHash(Digest([byte; 32]))
}
