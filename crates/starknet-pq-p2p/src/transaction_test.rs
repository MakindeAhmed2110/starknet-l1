use ledger_core::{Decode, DecodeError, Reader, action_max_cost, decode_exact};

use super::test_support::*;
use super::*;

#[test]
fn a_transaction_round_trips_and_a_reader_stops_right_after_it() {
    let tx = transaction(1, 0, 5, 2, 100);
    let bytes = tx.encode();
    assert_eq!(bytes.len(), size_bytes(&tx));
    assert!(bytes.len() <= MAX_TRANSACTION_BYTES);
    assert_eq!(decode_exact::<Transaction>(&bytes), Ok(tx.clone()));
    // Inside a longer message, the reader stops right after the transaction.
    let mut framed = bytes.clone();
    framed.extend_from_slice(&7u64.to_le_bytes());
    let mut reader = Reader::new(&framed);
    assert_eq!(Transaction::decode_from(&mut reader), Ok(tx));
    assert_eq!(reader.read_u64(), Ok(7));
    assert_eq!(reader.remaining_len(), 0);
}

#[test]
fn a_truncated_transaction_is_an_unexpected_end() {
    let bytes = transaction(1, 0, 5, 2, 100).encode();
    assert!(matches!(
        decode_exact::<Transaction>(&bytes[..bytes.len() - 1]),
        Err(DecodeError::UnexpectedEnd { .. })
    ));
}

#[test]
fn the_id_covers_the_body_and_the_digest_covers_the_authorization() {
    let tx = transaction(1, 0, 5, 2, 100);
    assert_eq!(tx.verify_signatures(), Ok(tx.signer_key_hashes()));
    // The same body signed by another key: the same ID, another authorization.
    let other = signed_by(7, action_body(&tx).clone());
    assert_eq!(tx.tx_hash(), other.tx_hash());
    let digest_of = |transaction: &Transaction| {
        let Transaction::Action { authorization, .. } = transaction;
        AuthorizationDigest(ledger_hash(
            AUTHORIZATION_DIGEST_TAG,
            &[&authorization.encode()],
        ))
    };
    assert_eq!(authorization_digest(&tx), digest_of(&tx));
    assert_eq!(authorization_digest(&other), digest_of(&other));
    assert_ne!(authorization_digest(&tx), authorization_digest(&other));
    assert!(other.verify_signatures().is_err());
    assert_ne!(tx.tx_hash(), transaction(1, 1, 5, 2, 100).tx_hash());
    assert_ne!(tx.tx_hash(), transaction(1, 0, 6, 2, 100).tx_hash());
}

#[test]
fn the_gas_of_a_first_transaction_counts_its_declaration() {
    let first = body(1, 0, 5, 2, 100);
    let later = body(1, 1, 5, 2, 100);
    assert_eq!(first.declaration, Some(declaration(1)));
    assert_eq!(later.declaration, None);
    // The least gas of a body is its gas where it creates no record.
    assert_eq!(
        least_gas(&TransactionBody::Action(Box::new(first.clone()))),
        one_transfer_gas()
    );
    assert_eq!(
        least_gas(&TransactionBody::Action(Box::new(later.clone()))),
        later_transfer_gas()
    );
    assert_eq!(gas_of(&first, 1), one_transfer_gas_creating());
    assert_eq!(gas_of(&later, 1), later_transfer_gas_creating());
    // A declaration is bytes of the body, which a later transaction does not pay for, and
    // creating a record costs the same in both.
    assert!(later_transfer_gas() < one_transfer_gas());
    assert_eq!(
        one_transfer_gas_creating() - one_transfer_gas(),
        later_transfer_gas_creating() - later_transfer_gas()
    );
    // The test body's price leaves room for its whole priority at the highest base price.
    assert_eq!(*first.price, MAX_BASE_PRICE + 5);
    let gas = u128::from(one_transfer_gas_creating());
    assert_eq!(
        action_max_cost(&first, one_transfer_gas_creating()),
        Some(Amount(100 + gas * (MAX_BASE_PRICE + 5)))
    );
}

/// The table the test helpers read key hashes from holds, for each seed, the hash of the key
/// the helpers sign with. Derives every key of the table.
#[test]
fn the_pinned_key_hashes_are_the_keys() {
    assert_eq!(PINNED_KEY_HASHES.len(), 43);
    for &(seed, key_hash_hex) in PINNED_KEY_HASHES {
        let derived = signing_key(seed).public_key().key_hash();
        // `Display`: 64 lowercase hex digits, no `0x`.
        assert_eq!(derived.to_string(), key_hash_hex, "seed {seed}");
        assert_eq!(key_hash(seed), derived, "seed {seed}");
    }
    // A seed the table does not hold has its key derived.
    assert!(PINNED_KEY_HASHES.iter().all(|(seed, _)| *seed != 250));
    assert_eq!(key_hash(250), signing_key(250).public_key().key_hash());
    // A transaction's sender is the address of the declaration it carries, and its signature
    // verifies for the key the declaration names.
    let tx = transaction(1, 0, 5, 2, 100);
    assert_eq!(action_body(&tx).sender, declaration(1).address());
    assert_eq!(tx.signer_key_hashes().owner, Some(key_hash(1)));
    assert_eq!(tx.verify_signatures(), Ok(tx.signer_key_hashes()));
}
