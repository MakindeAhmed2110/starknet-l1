use std::collections::{BTreeSet, HashSet};

use ledger_core::{
    AccountDefinitionError, AccountDelays, Action, Address, AlertLevel, Amount, DefinitionChange,
    Digest, Nonce, RecoveryDelay, SignatureScheme, SignerKeyHashes, SignerSet, TransactionVersion,
    action_max_cost, action_max_gas, num_required_signatures, tx_max_cost, tx_max_gas,
};

use crate::{
    FAKE_NETWORK, FakeTxGenerator, MAX_FAKE_PRICE, MAX_FAKE_PRIORITY, MIN_FAKE_PRICE,
    funded_action_record, funded_guarded_action_record, funded_record,
};

#[test]
fn test_generated_transactions_are_authorized_and_funded_exactly() {
    let mut generator = FakeTxGenerator::new(8);
    let mut shapes = BTreeSet::new();
    // Four signed transactions: the first four of this seed hold every number of transfers,
    // a first and a later nonce, and a definition and none, which is checked below.
    for _ in 0..4 {
        let fake = generator.transaction().expect("signs");
        let body = &fake.transaction.body;
        shapes.insert((body.transfers.len(), body.definition.is_some()));
        assert_eq!(
            fake.transaction.authorization.public_key().address(),
            body.sender
        );
        assert_eq!(
            fake.transaction
                .authorization
                .verify_tx(&body.sender, &body.tx_hash()),
            Ok(())
        );
        assert_eq!(fake.sender_record.nonce, body.nonce);
        assert_eq!(
            Some(fake.sender_record.balance),
            tx_max_cost(body, tx_max_gas(body))
        );
        assert_eq!(fake.transaction.verify(), Ok(()));
        assert_eq!(fake.sender_record.alert_level, AlertLevel::None);
    }
    assert_eq!(
        shapes,
        BTreeSet::from([(0, false), (1, true), (2, false), (3, true)])
    );
}

#[test]
fn test_accounts_sign_with_the_generators_scheme() {
    for scheme in SignatureScheme::ALL {
        let mut generator = FakeTxGenerator::with_scheme(8, scheme);
        assert_eq!(generator.scheme(), scheme);
        let fake = generator.transaction().expect("signs");
        assert_eq!(fake.transaction.authorization.scheme(), scheme);
        assert_eq!(
            fake.transaction.authorization.verify_tx(
                &fake.transaction.body.sender,
                &fake.transaction.body.tx_hash()
            ),
            Ok(())
        );
    }
    assert_eq!(
        FakeTxGenerator::new(8).scheme(),
        SignatureScheme::SlhBlake2s128s
    );
}

#[test]
fn test_generated_bodies_stay_within_the_documented_ranges() {
    let mut generator = FakeTxGenerator::new(8);
    for _ in 0..200 {
        let body = generator.body(Address(Digest([1; 32])));
        assert!(*body.nonce <= 3, "nonce {}", body.nonce);
        assert!(
            (MIN_FAKE_PRICE..=MAX_FAKE_PRICE).contains(&body.price),
            "price {}",
            body.price
        );
        assert!(
            body.priority <= MAX_FAKE_PRIORITY,
            "priority {}",
            body.priority
        );
        assert!(
            body.transfers.len() <= 3,
            "{} transfers",
            body.transfers.len()
        );
        for transfer in body.transfers.as_slice() {
            assert!((1..=10_000).contains(&*transfer.amount), "{transfer:?}");
        }
        if let Some(definition) = &body.definition {
            assert!((16..=128).contains(&definition.len()), "{definition:?}");
        }
    }
}

#[test]
fn test_generator_produces_every_shape_it_documents() {
    let mut generator = FakeTxGenerator::new(8);
    let mut nonces = BTreeSet::new();
    let mut transfer_counts = BTreeSet::new();
    let mut prices = BTreeSet::new();
    let mut priorities = BTreeSet::new();
    let (mut num_with_definition, mut num_without_definition) = (0, 0);
    for _ in 0..200 {
        let body = generator.body(Address(Digest([1; 32])));
        nonces.insert(*body.nonce);
        transfer_counts.insert(body.transfers.len());
        prices.insert(*body.price);
        priorities.insert(*body.priority);
        match body.definition {
            Some(_) => num_with_definition += 1,
            None => num_without_definition += 1,
        }
    }
    assert_eq!(nonces, BTreeSet::from([0, 1, 2, 3]));
    assert_eq!(transfer_counts, BTreeSet::from([0, 1, 2, 3]));
    assert_eq!(prices, (1..=10).collect());
    assert_eq!(priorities, (0..=9).collect());
    assert!(num_with_definition > 0 && num_without_definition > num_with_definition);
}

#[test]
fn test_every_transaction_comes_from_a_fresh_account() {
    let mut generator = FakeTxGenerator::new(8);
    // Three signed transactions have three senders.
    let mut senders: HashSet<Address> = (0..3)
        .map(|_| {
            generator
                .transaction()
                .expect("signs")
                .transaction
                .body
                .sender
        })
        .collect();
    assert_eq!(senders.len(), 3);
    // A transaction's sender is the generator's next account, and the accounts do not repeat:
    // twenty more, taken without signing, are twenty other addresses.
    senders.extend((0..20).map(|_| generator.account().address()));
    assert_eq!(senders.len(), 23);
}

#[test]
fn test_same_seed_reproduces_and_another_seed_differs() {
    let first: Vec<_> = (0..3)
        .map({
            let mut generator = FakeTxGenerator::new(8);
            move |_| generator.transaction().expect("signs")
        })
        .collect();
    let again: Vec<_> = (0..3)
        .map({
            let mut generator = FakeTxGenerator::new(8);
            move |_| generator.transaction().expect("signs")
        })
        .collect();
    let other = FakeTxGenerator::new(9).transaction().expect("signs");
    assert_eq!(first, again);
    assert_ne!(
        first[0].transaction.body.sender,
        other.transaction.body.sender
    );
}

#[test]
fn test_funded_record_is_none_when_the_cost_overflows() {
    let mut body = FakeTxGenerator::new(8).body(Address(Digest([1; 32])));
    body.nonce = Nonce(5);
    let record = funded_record(&body).expect("small amounts");
    assert_eq!(record.nonce, Nonce(5));
    body.price = Amount(u128::MAX);
    assert_eq!(funded_record(&body), None);
}

// The tests below are the ones above for the builders of the account design's transactions.
// They take the names of the ones above when the original transaction is removed.

#[test]
fn test_generated_transactions_are_authorized_and_funded_exactly_kinds() {
    let mut generator = FakeTxGenerator::new(8);
    let (mut num_declaring, mut num_transfers, mut num_changes) = (0, 0, 0);
    // Five signed actions: the first five of this seed hold a first action with its
    // declaration and later ones without, transfers and a definition change, which is checked
    // below.
    for _ in 0..5 {
        let fake = generator.action_transaction().expect("signs");
        let body = fake.transaction.action_body();
        num_declaring += usize::from(body.declaration.is_some());
        match &body.action {
            Action::Transfers(_) => num_transfers += 1,
            Action::ChangeDefinition(_) => num_changes += 1,
            Action::Alert(level) => panic!("no alert is generated, found {level:?}"),
        }
        assert_eq!(body.check(), Ok(()));
        let owner = fake.sender_definition.key_hashes()[0];
        assert_eq!(
            fake.transaction.verify_signatures(),
            Ok(SignerKeyHashes {
                owner: Some(owner),
                custodian: None,
            })
        );
        assert_eq!(fake.sender_record.nonce, body.nonce);
        let max_gas = action_max_gas(
            body,
            num_required_signatures(Some(&fake.sender_definition), None),
        );
        assert_eq!(
            Some(fake.sender_record.balance),
            action_max_cost(body, max_gas)
        );
        assert_eq!(fake.sender_record.alert_level, AlertLevel::None);
    }
    assert_eq!((num_declaring, num_transfers, num_changes), (1, 4, 1));
}

#[test]
fn test_accounts_sign_with_the_generators_scheme_kinds() {
    for scheme in SignatureScheme::ALL {
        let mut generator = FakeTxGenerator::with_scheme(8, scheme);
        let fake = generator.action_transaction().expect("signs");
        let owner = fake
            .transaction
            .sole_signature()
            .expect("the owner signs alone");
        assert_eq!(owner.scheme(), scheme);
        assert_eq!(
            fake.transaction
                .verify_signatures()
                .map(|signers| signers.owner),
            Ok(Some(owner.public_key().key_hash()))
        );
    }
}

#[test]
fn test_generated_bodies_stay_within_the_documented_ranges_kinds() {
    let mut generator = FakeTxGenerator::new(8);
    let account = generator.account();
    for _ in 0..200 {
        let body = generator.action_body(&account);
        assert_eq!(body.version, TransactionVersion::V1);
        assert_eq!(body.network, FAKE_NETWORK);
        assert_eq!(body.sender, account.declaration().address());
        assert_eq!(body.signer_set, SignerSet::Owner);
        assert!(*body.nonce <= 3, "nonce {}", body.nonce);
        // The declaration is present exactly at nonce 0, and is the account's.
        assert_eq!(
            body.declaration.as_ref(),
            (*body.nonce == 0).then_some(account.declaration())
        );
        assert_eq!(body.check(), Ok(()));
        assert!(
            (MIN_FAKE_PRICE..=MAX_FAKE_PRICE).contains(&body.price),
            "price {}",
            body.price
        );
        assert!(
            body.priority <= MAX_FAKE_PRIORITY,
            "priority {}",
            body.priority
        );
        match &body.action {
            Action::Transfers(transfers) => {
                assert!(transfers.len() <= 3, "{} transfers", transfers.len());
                for transfer in transfers.as_slice() {
                    assert!((1..=10_000).contains(&*transfer.amount), "{transfer:?}");
                }
            }
            Action::ChangeDefinition(change) => {
                let delay_seconds = change
                    .transfer_delay_seconds
                    .expect("the change sets the delay");
                assert!((16..=128).contains(&delay_seconds), "{change:?}");
                // The delay is all it changes.
                assert_eq!(
                    *change,
                    DefinitionChange {
                        transfer_delay_seconds: Some(delay_seconds),
                        owner_delay_seconds: Some(delay_seconds),
                        ..DefinitionChange::default()
                    }
                );
            }
            Action::Alert(level) => panic!("no alert is generated, found {level:?}"),
        }
    }
}

#[test]
fn test_generator_produces_every_shape_it_documents_kinds() {
    let mut generator = FakeTxGenerator::new(8);
    let account = generator.account();
    let mut nonces = BTreeSet::new();
    let mut transfer_counts = BTreeSet::new();
    let mut prices = BTreeSet::new();
    let mut priorities = BTreeSet::new();
    let (mut num_changes, mut num_transfer_actions) = (0, 0);
    for _ in 0..200 {
        let body = generator.action_body(&account);
        nonces.insert(*body.nonce);
        prices.insert(*body.price);
        priorities.insert(*body.priority);
        match body.action {
            Action::Transfers(transfers) => {
                transfer_counts.insert(transfers.len());
                num_transfer_actions += 1;
            }
            Action::ChangeDefinition(_) => num_changes += 1,
            Action::Alert(level) => panic!("no alert is generated, found {level:?}"),
        }
    }
    assert_eq!(nonces, BTreeSet::from([0, 1, 2, 3]));
    assert_eq!(transfer_counts, BTreeSet::from([0, 1, 2, 3]));
    assert_eq!(prices, (1..=10).collect());
    assert_eq!(priorities, (0..=9).collect());
    assert!(num_changes > 0 && num_transfer_actions > num_changes);
}

#[test]
fn test_every_transaction_comes_from_a_fresh_account_kinds() {
    let mut generator = FakeTxGenerator::new(8);
    // Three signed actions have three senders.
    let mut senders: HashSet<Address> = (0..3)
        .map(|_| {
            generator
                .action_transaction()
                .expect("signs")
                .transaction
                .sender()
        })
        .collect();
    assert_eq!(senders.len(), 3);
    // An action's sender is the generator's next account, and the accounts do not repeat:
    // twenty more, taken without signing, are twenty other addresses.
    senders.extend((0..20).map(|_| generator.account().declaration().address()));
    assert_eq!(senders.len(), 23);
}

#[test]
fn test_same_seed_reproduces_and_another_seed_differs_kinds() {
    let first: Vec<_> = (0..3)
        .map({
            let mut generator = FakeTxGenerator::new(8);
            move |_| generator.action_transaction().expect("signs")
        })
        .collect();
    let again: Vec<_> = (0..3)
        .map({
            let mut generator = FakeTxGenerator::new(8);
            move |_| generator.action_transaction().expect("signs")
        })
        .collect();
    let other = FakeTxGenerator::new(9).action_transaction().expect("signs");
    assert_eq!(first, again);
    assert_ne!(first[0].transaction.sender(), other.transaction.sender());
}

#[test]
fn test_funded_record_is_none_when_the_cost_overflows_kinds() {
    let mut generator = FakeTxGenerator::new(8);
    let account = generator.account();
    let mut body = generator.action_body(&account);
    let record = funded_action_record(&body, account.definition()).expect("small amounts");
    assert_eq!(record.nonce, body.nonce);
    body.price = Amount(u128::MAX);
    assert_eq!(funded_action_record(&body, account.definition()), None);
}

#[test]
fn test_a_guarded_account_with_watchtowers_sends_a_co_signed_transfer_funded_exactly() {
    let mut generator = FakeTxGenerator::new(8);
    let guardian = generator.account();
    let watchtower = generator.account();
    let watchtowers = vec![watchtower.declaration().address()];
    let guardian_address = guardian.declaration().address();
    let owner = generator
        .account_with_policy(hour_and_day(), watchtowers.clone(), Some(guardian_address))
        .expect("a valid definition");
    let definition = owner.definition();
    assert_eq!(definition.delays(), hour_and_day());
    assert_eq!(definition.watchtowers(), watchtowers.as_slice());
    assert_eq!(definition.guardian(), Some(guardian_address));

    let transfers = generator.transfers();
    let body = generator.action_body_with(
        &owner,
        Nonce(0),
        SignerSet::Both,
        Action::Transfers(transfers.clone()),
    );
    assert_eq!(body.declaration.as_ref(), Some(owner.declaration()));
    assert_eq!(body.action, Action::Transfers(transfers));
    assert_eq!(body.check(), Ok(()));
    let transaction = owner
        .co_sign_action(body.clone(), &guardian)
        .expect("signs");
    assert_eq!(
        transaction.verify_signatures(),
        Ok(SignerKeyHashes {
            owner: Some(definition.key_hashes()[0]),
            custodian: Some(guardian.definition().key_hashes()[0]),
        })
    );
    // Funded for two signatures, the owner's and the guardian's: more than the owner's alone.
    let co_signed = funded_guarded_action_record(&body, definition, Some(guardian.definition()))
        .expect("small amounts");
    let max_gas = action_max_gas(
        &body,
        num_required_signatures(Some(definition), Some(guardian.definition())),
    );
    assert_eq!(Some(co_signed.balance), action_max_cost(&body, max_gas));
    assert_eq!(co_signed.nonce, Nonce(0));
    let owner_alone = funded_action_record(&body, definition).expect("small amounts");
    assert!(co_signed.balance > owner_alone.balance);
    assert_eq!(
        funded_guarded_action_record(&body, definition, None),
        Some(owner_alone)
    );
}

#[test]
fn test_a_policy_the_definition_refuses_is_refused_by_the_generator() {
    let mut generator = FakeTxGenerator::new(8);
    let (first, second) = (Address(Digest([1; 32])), Address(Digest([2; 32])));
    assert_eq!(
        generator
            .account_with_policy(hour_and_day(), vec![second, first], None)
            .map(|_| ()),
        Err(AccountDefinitionError::WatchtowersNotSorted)
    );
}

#[test]
fn test_an_action_body_with_a_chosen_action_keeps_it_and_draws_the_rest_in_range() {
    let mut generator = FakeTxGenerator::new(8);
    let watchtower = generator.account();
    let owner = generator
        .account_with_policy(hour_and_day(), vec![], None)
        .expect("a valid definition");
    let change = Action::ChangeDefinition(DefinitionChange {
        transfer_delay_seconds: Some(7_200),
        ..DefinitionChange::default()
    });
    let actions = [
        (&watchtower, Action::Alert(AlertLevel::Low)),
        (&owner, change),
    ];
    let mut prices = BTreeSet::new();
    let mut priorities = BTreeSet::new();
    for nonce in 0..100 {
        for (account, action) in &actions {
            let body =
                generator.action_body_with(account, Nonce(nonce), SignerSet::Owner, action.clone());
            assert_eq!(body.version, TransactionVersion::V1);
            assert_eq!(body.network, FAKE_NETWORK);
            assert_eq!(body.sender, account.declaration().address());
            assert_eq!(body.nonce, Nonce(nonce));
            assert_eq!(body.signer_set, SignerSet::Owner);
            assert_eq!(
                body.declaration.as_ref(),
                (nonce == 0).then_some(account.declaration())
            );
            assert_eq!(&body.action, action);
            assert_eq!(body.check(), Ok(()));
            prices.insert(*body.price);
            priorities.insert(*body.priority);
        }
    }
    assert_eq!(prices, (1..=10).collect());
    assert_eq!(priorities, (0..=9).collect());
    // Signed by its sender, the alert carries the signature of the watchtower's own key.
    let alert = generator.action_body_with(
        &watchtower,
        Nonce(1),
        SignerSet::Owner,
        Action::Alert(AlertLevel::Low),
    );
    let signed = watchtower.sign_action(alert).expect("signs");
    assert_eq!(
        signed.verify_signatures(),
        Ok(SignerKeyHashes {
            owner: Some(watchtower.definition().key_hashes()[0]),
            custodian: None,
        })
    );
}

#[test]
fn test_transfers_are_one_to_three_of_one_to_ten_thousand() {
    let mut generator = FakeTxGenerator::new(8);
    let mut counts = BTreeSet::new();
    let mut recipients = HashSet::new();
    let mut num_transfers = 0;
    for _ in 0..100 {
        let transfers = generator.transfers();
        counts.insert(transfers.len());
        num_transfers += transfers.len();
        for transfer in transfers.as_slice() {
            assert!((1..=10_000).contains(&*transfer.amount), "{transfer:?}");
            recipients.insert(transfer.recipient);
        }
    }
    assert_eq!(counts, BTreeSet::from([1, 2, 3]));
    // Random recipients: none twice.
    assert_eq!(recipients.len(), num_transfers);
}

/// An hour for transfers and a day for the owner's changes, with no recovery.
fn hour_and_day() -> AccountDelays {
    AccountDelays::new(3_600, 86_400, RecoveryDelay::Never).expect("an hour, then a day")
}
