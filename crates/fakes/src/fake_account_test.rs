use ledger_core::{
    AccountDeclaration, AccountDefinition, AccountDefinitionError, AccountDelays, Action,
    ActionBody, Address, Amount, AuthorizationError, BoundedVec, DefinitionChange, Digest, KeyHash,
    LedgerHash, LedgerHasher, NetworkId, Nonce, RecoveryDelay, Salt, SchemeLengthError,
    SignatureScheme, SignerKeyHashes, SignerSet, SigningKey, TransactionVersion, Transfers, TxBody,
    VerifyError,
};

use crate::{FAKE_SALT_TAG, FakeAccount};

#[test]
fn test_account_is_the_key_from_its_seed() {
    for scheme in SignatureScheme::ALL {
        let seed = vec![4; scheme.seed_bytes()];
        let account = FakeAccount::from_seed(scheme, &seed).expect("the scheme's length");
        let key = SigningKey::from_seed(scheme, &seed).expect("the scheme's length");
        assert_eq!(account.scheme(), scheme);
        assert_eq!(account.address(), key.address());
        assert_eq!(account.signing_key().public_key(), key.public_key());
    }
}

#[test]
fn test_declaration_is_the_keys_single_key_definition_salted_from_the_seed() {
    for scheme in SignatureScheme::ALL {
        let seed = vec![4; scheme.seed_bytes()];
        let account = FakeAccount::from_seed(scheme, &seed).expect("the scheme's length");
        let key_hash = account.signing_key().public_key().key_hash();
        let declaration = AccountDeclaration {
            definition: AccountDefinition::single_key(key_hash),
            salt: Salt(LedgerHasher::hash(FAKE_SALT_TAG, &seed).0),
        };
        assert_eq!(account.declaration(), &declaration);
        assert_eq!(account.definition(), &declaration.definition);
        // The declared account is not the key's account under the default definition.
        assert_ne!(declaration.address(), account.address());
    }
    // Another seed gives another salt, and another key.
    let first =
        FakeAccount::from_seed(SignatureScheme::SlhBlake2s128s, &[4; 48]).expect("48 bytes");
    let other =
        FakeAccount::from_seed(SignatureScheme::SlhBlake2s128s, &[5; 48]).expect("48 bytes");
    assert_ne!(first.declaration().salt, other.declaration().salt);
    assert_ne!(first.definition(), other.definition());
}

#[test]
fn test_seed_of_the_wrong_length_is_rejected() {
    assert_eq!(
        FakeAccount::from_seed(SignatureScheme::SlhDsaSha2_128s, &[4; 32]).map(|_| ()),
        Err(SchemeLengthError {
            scheme: SignatureScheme::SlhDsaSha2_128s,
            expected: 48,
            len: 32
        })
    );
}

#[test]
fn test_signed_body_is_authorized_for_its_sender() {
    let account = account();
    let transaction = account.sign(body(account.address())).expect("signs");
    assert_eq!(transaction.body, body(account.address()));
    assert_eq!(
        transaction
            .authorization
            .verify_tx(&account.address(), &transaction.body.tx_hash()),
        Ok(())
    );
}

#[test]
fn test_body_of_another_sender_is_signed_but_not_authorized() {
    let account = account();
    let other = Address(Digest([0x77; 32]));
    let transaction = account.sign(body(other)).expect("signs");
    assert_eq!(
        transaction
            .authorization
            .verify_tx(&other, &transaction.body.tx_hash()),
        Err(AuthorizationError::KeyMismatch {
            key_address: account.address()
        })
    );
}

#[test]
fn test_signed_action_is_authorized_for_its_sender() {
    let account = account();
    for nonce in [0, 1] {
        let body = action_body(&account, account.declaration().address(), nonce);
        let transaction = account.sign_action(body.clone()).expect("signs");
        assert_eq!(transaction.action_body(), &body);
        assert_eq!(transaction.num_signatures(), 1);
        assert_eq!(
            transaction.verify_signatures(),
            Ok(SignerKeyHashes {
                owner: Some(account.signing_key().public_key().key_hash()),
                custodian: None,
            })
        );
        assert_eq!(
            account.definition().key_hashes(),
            [account.signing_key().public_key().key_hash()]
        );
    }
}

#[test]
fn test_action_of_another_sender_is_signed_but_not_authorized() {
    let account = account();
    let other =
        FakeAccount::from_seed(SignatureScheme::SlhBlake2s128s, &[5; 48]).expect("48 bytes");
    let not_a_key = VerifyError::NotAnAccountKey {
        key_address: account.address(),
    };
    // The other account's first action: its declaration does not list this account's key,
    // which needs no state to see.
    let first = account
        .sign_action(action_body(&other, other.declaration().address(), 0))
        .expect("signs");
    assert_eq!(first.verify_signatures(), Err(not_a_key));
    // A later action of the other account: the signature is this account's key's, and only
    // the other account's definition, which lists its own key alone, says the key is not one
    // of its own.
    let later = account
        .sign_action(action_body(&other, other.declaration().address(), 1))
        .expect("signs");
    assert_eq!(
        later.verify_signatures().map(|signers| signers.owner),
        Ok(Some(account.signing_key().public_key().key_hash()))
    );
    assert_eq!(
        other.definition().key_hashes(),
        [other.signing_key().public_key().key_hash()]
    );
}

#[test]
fn test_a_policy_replaces_the_definition_and_keeps_the_key_and_the_salt() {
    let plain = account();
    let key_hash = plain.signing_key().public_key().key_hash();
    let salt = plain.declaration().salt;
    let plain_address = plain.declaration().address();
    let delays = AccountDelays::new(3_600, 86_400, RecoveryDelay::After(172_800)).unwrap();
    let (first_tower, second_tower) = (Address(Digest([1; 32])), Address(Digest([2; 32])));
    let guardian = Address(Digest([3; 32]));
    let guarded = plain
        .with_policy(delays, vec![first_tower, second_tower], Some(guardian))
        .expect("a valid definition");
    let definition = AccountDefinition::new(
        vec![key_hash],
        1,
        delays,
        vec![first_tower, second_tower],
        Some(guardian),
    )
    .unwrap();
    assert_eq!(guarded.definition(), &definition);
    assert_eq!(
        guarded.declaration(),
        &AccountDeclaration { definition, salt }
    );
    assert_eq!(guarded.signing_key().public_key().key_hash(), key_hash);
    // Another definition under the same salt is another account.
    assert_ne!(guarded.declaration().address(), plain_address);
}

#[test]
fn test_a_policy_the_definition_refuses_is_refused() {
    let delays = AccountDelays::new(3_600, 86_400, RecoveryDelay::Never).unwrap();
    let (first_tower, second_tower) = (Address(Digest([1; 32])), Address(Digest([2; 32])));
    assert_eq!(
        account()
            .with_policy(delays, vec![second_tower, first_tower], None)
            .map(|_| ()),
        Err(AccountDefinitionError::WatchtowersNotSorted)
    );
    let recovering = AccountDelays::new(3_600, 86_400, RecoveryDelay::After(86_400)).unwrap();
    assert_eq!(
        account().with_policy(recovering, vec![], None).map(|_| ()),
        Err(AccountDefinitionError::RecoveryDelayWithoutGuardian {
            recovery_delay_seconds: 86_400
        })
    );
}

#[test]
fn test_a_co_signed_action_carries_the_owners_signature_and_the_guardians() {
    let guardian =
        FakeAccount::from_seed(SignatureScheme::SlhBlake2s128s, &[5; 48]).expect("48 bytes");
    let owner = account()
        .with_policy(
            AccountDelays::new(3_600, 86_400, RecoveryDelay::Never).unwrap(),
            vec![],
            Some(guardian.declaration().address()),
        )
        .expect("a valid definition");
    let body = ActionBody {
        signer_set: SignerSet::Both,
        ..action_body(&owner, owner.declaration().address(), 0)
    };
    let transaction = owner
        .co_sign_action(body.clone(), &guardian)
        .expect("signs");
    assert_eq!(transaction.action_body(), &body);
    assert_eq!(transaction.num_signatures(), 2);
    assert_eq!(
        transaction.verify_signatures(),
        Ok(SignerKeyHashes {
            owner: Some(owner.signing_key().public_key().key_hash()),
            custodian: Some(guardian.signing_key().public_key().key_hash()),
        })
    );
    // A body that names the owner alone is co-signed all the same, and refused for it.
    let owner_alone = action_body(&owner, owner.declaration().address(), 0);
    let mismatched = owner.co_sign_action(owner_alone, &guardian).expect("signs");
    assert_eq!(
        mismatched.verify_signatures().map(|_| ()),
        Err(VerifyError::SignerSetMismatch {
            signer_set: SignerSet::Owner,
            authorization_signer_set: SignerSet::Both,
        })
    );
}

#[test]
fn test_a_recovery_signed_as_guardian_carries_the_guardians_signature_alone() {
    let guardian =
        FakeAccount::from_seed(SignatureScheme::SlhBlake2s128s, &[5; 48]).expect("48 bytes");
    let owner = account()
        .with_policy(
            AccountDelays::new(3_600, 86_400, RecoveryDelay::After(172_800)).unwrap(),
            vec![],
            Some(guardian.declaration().address()),
        )
        .expect("a valid definition");
    let new_key_hash = KeyHash(Digest([0x99; 32]));
    let recovery = ActionBody {
        signer_set: SignerSet::Guardian,
        declaration: None,
        action: Action::ChangeDefinition(DefinitionChange {
            key_hashes: Some(BoundedVec::new(vec![new_key_hash]).expect("one key hash")),
            threshold: Some(1),
            ..DefinitionChange::default()
        }),
        ..action_body(&owner, owner.declaration().address(), 3)
    };
    let transaction = guardian.sign_as_guardian(recovery.clone()).expect("signs");
    assert_eq!(transaction.action_body(), &recovery);
    assert_eq!(transaction.num_signatures(), 1);
    assert_eq!(
        transaction.account_authorization().signer_set(),
        SignerSet::Guardian
    );
    assert_eq!(transaction.account_authorization().owner(), None);
    assert_eq!(
        transaction.verify_signatures(),
        Ok(SignerKeyHashes {
            owner: None,
            custodian: Some(guardian.signing_key().public_key().key_hash()),
        })
    );
    // A body that names the owner alone is signed all the same, and refused for it.
    let owner_alone = action_body(&owner, owner.declaration().address(), 3);
    let mismatched = guardian.sign_as_guardian(owner_alone).expect("signs");
    assert_eq!(
        mismatched.verify_signatures().map(|_| ()),
        Err(VerifyError::SignerSetMismatch {
            signer_set: SignerSet::Owner,
            authorization_signer_set: SignerSet::Guardian,
        })
    );
}

#[test]
fn test_debug_shows_only_the_address() {
    let account = account();
    assert_eq!(
        format!("{account:?}"),
        format!(
            "FakeAccount(SLH-BLAKE2s-128s, address={})",
            account.address()
        )
    );
}

fn body(sender: Address) -> TxBody {
    TxBody {
        sender,
        nonce: Nonce(0),
        price: Amount(1),
        priority: Amount(0),
        transfers: Transfers::new(Vec::new()).expect("empty"),
        definition: None,
    }
}

fn account() -> FakeAccount {
    FakeAccount::from_seed(SignatureScheme::SlhBlake2s128s, &[4; 48]).expect("48 bytes")
}

/// An action of `declared`'s account, sent from `sender` at `nonce`, with no transfers: the
/// declaration is `declared`'s at nonce 0.
fn action_body(declared: &FakeAccount, sender: Address, nonce: u64) -> ActionBody {
    ActionBody {
        version: TransactionVersion::V1,
        network: NetworkId(1),
        sender,
        nonce: Nonce(nonce),
        price: Amount(1),
        priority: Amount(0),
        signer_set: SignerSet::Owner,
        declaration: (nonce == 0).then(|| declared.declaration().clone()),
        action: Action::Transfers(Transfers::new(Vec::new()).expect("empty")),
    }
}
