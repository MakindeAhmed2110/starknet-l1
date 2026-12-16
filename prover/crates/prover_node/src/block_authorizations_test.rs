use circuit_proofs::TxSignature;
use fakes::{FAKE_NETWORK, FakeAccount, FakeTxGenerator};
use starknet_pq_authorization_proof::AuthorizationEntry;
use starknet_pq_p2p::authorization_record::{AuthorizationRecord, KeyBits, SignerKeys};
use starknet_pq_p2p::transaction::{SignatureScheme, Transaction};

use crate::block_authorizations::{BlockAuthorizations, block_authorizations};
use crate::chain_prover::PROVEN_SCHEME;

fn account(scheme: SignatureScheme, seed_byte: u8) -> FakeAccount {
    FakeAccount::from_seed(scheme, &vec![seed_byte; scheme.seed_bytes()]).unwrap()
}

/// The entry of `signer`'s signature on `transaction`, from the account's own key.
fn entry(transaction: &Transaction, signer: &FakeAccount) -> AuthorizationEntry {
    AuthorizationEntry {
        tx_hash: transaction.tx_hash(FAKE_NETWORK),
        key_hash: signer.signing_key().public_key().key_hash(),
    }
}

#[test]
fn test_only_transactions_signed_wholly_under_the_proven_scheme_are_covered() {
    let mut generator = FakeTxGenerator::new(1);
    let blake2s = account(SignatureScheme::SlhBlake2s128s, 1);
    let blake2s_guardian = account(SignatureScheme::SlhBlake2s128s, 2);
    let sha2 = account(SignatureScheme::SlhDsaSha2_128s, 3);
    let blake2s_fast = account(SignatureScheme::SlhBlake2s128f, 4);

    let owner_alone = blake2s
        .sign_action(generator.action_body(&blake2s))
        .unwrap();
    let other_scheme = sha2.sign_action(generator.action_body(&sha2)).unwrap();
    // The proven family at another parameter set is another scheme.
    let other_parameter_set = blake2s_fast
        .sign_action(generator.action_body(&blake2s_fast))
        .unwrap();
    // An owner of the proven scheme with a guardian of another: one signature the proof
    // cannot cover leaves the whole transaction uncovered.
    let mixed_signers = blake2s
        .co_sign_action(generator.action_body(&blake2s), &sha2)
        .unwrap();
    let co_signed = blake2s
        .co_sign_action(generator.action_body(&blake2s), &blake2s_guardian)
        .unwrap();
    let transactions = [
        owner_alone.clone(),
        other_scheme,
        other_parameter_set,
        mixed_signers,
        co_signed.clone(),
    ];

    let owner_keys = KeyBits::from_byte(0b1);
    let owner_only_signer_keys = SignerKeys {
        owner_keys,
        custody_keys: KeyBits::from_byte(0),
    };
    let with_guardian_signer_keys = SignerKeys {
        owner_keys,
        custody_keys: KeyBits::from_byte(0b1),
    };
    let block_signer_keys = [
        owner_only_signer_keys,
        owner_only_signer_keys,
        owner_only_signer_keys,
        with_guardian_signer_keys,
        with_guardian_signer_keys,
    ];

    let BlockAuthorizations {
        records,
        signatures,
    } = block_authorizations(FAKE_NETWORK, &transactions, &block_signer_keys);
    assert_eq!(
        records,
        [
            AuthorizationRecord::Covered {
                owner_keys,
                custody_keys: KeyBits::from_byte(0),
            },
            AuthorizationRecord::NotCovered,
            AuthorizationRecord::NotCovered,
            AuthorizationRecord::NotCovered,
            AuthorizationRecord::Covered {
                owner_keys,
                custody_keys: KeyBits::from_byte(0b1),
            },
        ]
    );
    // The covered transactions' signatures in block order, and within one the owner's, then
    // the custodian's, each of the proven scheme.
    assert_eq!(
        signatures
            .iter()
            .map(TxSignature::entry)
            .collect::<Vec<_>>(),
        [
            entry(&owner_alone, &blake2s),
            entry(&co_signed, &blake2s),
            entry(&co_signed, &blake2s_guardian),
        ]
    );
    assert_eq!(
        signatures
            .iter()
            .map(|signature| signature.authorization.scheme())
            .collect::<Vec<_>>(),
        [PROVEN_SCHEME; 3]
    );
}

#[test]
fn test_a_block_of_no_proven_signature_has_records_and_no_signature() {
    let mut generator = FakeTxGenerator::new(2);
    let sha2 = account(SignatureScheme::SlhDsaSha2_128s, 5);
    let transaction = sha2.sign_action(generator.action_body(&sha2)).unwrap();
    let owner_only_signer_keys = SignerKeys {
        owner_keys: KeyBits::from_byte(0b1),
        custody_keys: KeyBits::from_byte(0),
    };

    assert_eq!(
        block_authorizations(FAKE_NETWORK, &[transaction], &[owner_only_signer_keys]),
        BlockAuthorizations {
            records: vec![AuthorizationRecord::NotCovered],
            signatures: Vec::new(),
        }
    );
    assert_eq!(
        block_authorizations(FAKE_NETWORK, &[], &[]),
        BlockAuthorizations {
            records: Vec::new(),
            signatures: Vec::new(),
        }
    );
}

#[test]
#[should_panic(expected = "the caller checks the signer keys are one per transaction")]
fn test_signer_keys_not_one_per_transaction_panic() {
    block_authorizations(FAKE_NETWORK, &[], &[SignerKeys::default()]);
}
