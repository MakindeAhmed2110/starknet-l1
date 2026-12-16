use ledger_core::{
    AccountAuthorization, DecodeError, Digest, Encode, KeyHash, TxHash, decode_exact,
};
use proptest::prelude::*;

use crate::authorization_record::RecordSigners;
use crate::transaction::Transaction;
use crate::transaction::test_support::{key_hash, transaction};
use crate::tx_list_entry::test_support::arb_entry_keys;
use crate::tx_list_entry::{EntryKeys, TxListEntry, listed_tx_hashes};

#[test]
fn test_an_entry_encodes_its_hash_its_signer_set_and_the_key_hashes_of_that_set() {
    let owner_only = entry(1, 2, None);
    let expected = [vec![1; 32], vec![0], vec![2; 32]].concat();
    assert_eq!(owner_only.encode(), expected);
    assert_eq!(expected.len(), TxListEntry::MIN_ENCODED_BYTES);

    let co_signed = entry(1, 2, Some(3));
    let expected = [vec![1; 32], vec![1], vec![2; 32], vec![3; 32]].concat();
    assert_eq!(co_signed.encode(), expected);
    assert_eq!(expected.len(), TxListEntry::MAX_ENCODED_BYTES);

    let recovery = TxListEntry {
        tx_hash: TxHash::from([1; 32]),
        keys: EntryKeys::Guardian(test_key_hash(3)),
    };
    let expected = [vec![1; 32], vec![2], vec![3; 32]].concat();
    assert_eq!(recovery.encode(), expected);
    assert_eq!(expected.len(), TxListEntry::MIN_ENCODED_BYTES);
    assert_eq!(decode_exact::<TxListEntry>(&expected), Ok(recovery));
}

#[test]
fn test_a_signer_set_byte_past_the_guardians_is_refused() {
    let mut bytes = entry(1, 2, None).encode();
    bytes[32] = 3;
    assert_eq!(
        decode_exact::<TxListEntry>(&bytes),
        Err(DecodeError::UnknownTag {
            type_name: "SignerSet",
            tag: 3
        })
    );
}

#[test]
fn test_a_truncated_entry_is_refused_at_the_read_that_does_not_fit() {
    let bytes = entry(1, 2, Some(3)).encode();
    for len in 0..bytes.len() {
        let (needed, remaining) = match len {
            0..32 => (32, len),
            32 => (1, 0),
            33..65 => (32, len - 33),
            _ => (32, len - 65),
        };
        assert_eq!(
            decode_exact::<TxListEntry>(&bytes[..len]),
            Err(DecodeError::UnexpectedEnd { needed, remaining }),
            "truncated to {len} bytes"
        );
    }
    // With one key hash, the entry ends after it.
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
            tx_hash: signed.tx_hash(),
            keys: EntryKeys::Owner(key_hash(1)),
        }
    );

    let Transaction::Action {
        body,
        authorization,
    } = signed;
    let guardians = transaction(3, 0, 1, 2, 10);
    let guardians = guardians
        .account_authorization()
        .owner()
        .expect("the owner's")
        .clone();
    let co_signed = Transaction::Action {
        body: body.clone(),
        authorization: AccountAuthorization::Both {
            owner: authorization.owner().expect("the owner's").clone(),
            custodian: guardians.clone(),
        },
    };
    assert_eq!(
        TxListEntry::of_transaction(&co_signed),
        TxListEntry {
            tx_hash: co_signed.tx_hash(),
            keys: EntryKeys::Both {
                owner: key_hash(1),
                custodian: key_hash(3)
            },
        }
    );
    // The guardian's alone: the entry names its key alone. Its body is the owner's, which
    // this does not check.
    let guardian_alone = Transaction::Action {
        body,
        authorization: AccountAuthorization::Guardian(guardians),
    };
    assert_eq!(
        TxListEntry::of_transaction(&guardian_alone),
        TxListEntry {
            tx_hash: guardian_alone.tx_hash(),
            keys: EntryKeys::Guardian(key_hash(3)),
        }
    );
}

#[test]
fn test_an_entry_is_made_of_at_most_one_key_of_each_role_and_at_least_one_key() {
    let tx_hash = TxHash::from([9; 32]);
    let signers = |owner: &[u8], custodian: &[u8]| RecordSigners {
        owner: owner.iter().copied().map(test_key_hash).collect(),
        custodian: custodian.iter().copied().map(test_key_hash).collect(),
    };
    for (owner, custodian, expected) in [
        (&[2][..], &[][..], Some(entry(9, 2, None))),
        (&[2], &[3], Some(entry(9, 2, Some(3)))),
        (
            &[],
            &[3],
            Some(TxListEntry {
                tx_hash,
                keys: EntryKeys::Guardian(test_key_hash(3)),
            }),
        ),
        (&[], &[], None),
        (&[], &[3, 4], None),
        (&[2, 4], &[], None),
        (&[2], &[3, 4], None),
    ] {
        let record_signers = signers(owner, custodian);
        let made = TxListEntry::of_signers(tx_hash, &record_signers);
        assert_eq!(made, expected, "owner {owner:?}, guardian {custodian:?}");
        if let Some(made) = made {
            assert_eq!(made.signers(), record_signers);
        }
    }
}

#[test]
fn test_the_hashes_of_a_list_are_in_its_order() {
    let tx_list = [entry(3, 1, None), entry(1, 2, Some(4)), entry(2, 1, None)];
    assert_eq!(
        listed_tx_hashes(&tx_list),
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
        tx_hash in any::<[u8; 32]>(),
        keys in arb_entry_keys(),
    ) {
        let listed = TxListEntry {
            tx_hash: TxHash::from(tx_hash),
            keys,
        };
        let bytes = listed.encode();
        let expected_len = match keys {
            EntryKeys::Both { .. } => TxListEntry::MAX_ENCODED_BYTES,
            EntryKeys::Owner(_) | EntryKeys::Guardian(_) => TxListEntry::MIN_ENCODED_BYTES,
        };
        prop_assert_eq!(bytes.len(), expected_len);
        prop_assert_eq!(decode_exact::<TxListEntry>(&bytes), Ok(listed));
    }
}

/// The entry of hash `[tx_hash; 32]` signed by the keys with hashes `[owner; 32]` and, if given,
/// `[custodian; 32]`.
fn entry(tx_hash: u8, owner: u8, custodian: Option<u8>) -> TxListEntry {
    let owner = test_key_hash(owner);
    TxListEntry {
        tx_hash: TxHash::from([tx_hash; 32]),
        keys: match custodian {
            None => EntryKeys::Owner(owner),
            Some(custodian) => EntryKeys::Both {
                owner,
                custodian: test_key_hash(custodian),
            },
        },
    }
}

fn test_key_hash(byte: u8) -> KeyHash {
    KeyHash(Digest([byte; 32]))
}
