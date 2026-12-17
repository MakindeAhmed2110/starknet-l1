use std::collections::{BTreeSet, HashSet};

use crate::{
    FAKE_NETWORK, FakeTxGenerator, MAX_FAKE_PRICE, MAX_FAKE_PRIORITY, MIN_FAKE_PRICE,
    funded_action_record,
};
use ledger_core::{
    AccountPolicy, Action, Address, BoundedVec, Delay, GasPrice, Nonce, SchemeSet, SignatureScheme,
    TransactionVersion, Triplet, TripletIndex, action_max_cost, action_max_gas,
    num_required_signatures,
};

#[test]
fn test_generated_transactions_are_authorized_and_funded_exactly() {
    let mut generator = FakeTxGenerator::new(8);

    for _ in 0..5 {
        let fake = generator.action_transaction().expect("signs");
        let body = &fake.transaction.body;
        assert_eq!(body.check(SchemeSet::single(generator.scheme())), Ok(()));
        assert_eq!(
            fake.transaction.authorization.sender()[0]
                .public_key()
                .address(),
            body.sender
        );
        assert_eq!(
            fake.transaction.authorization.verify_signatures(
                &fake.transaction.tx_hash(FAKE_NETWORK),
                SchemeSet::single(generator.scheme())
            ),
            Ok(())
        );
        assert_eq!(fake.sender_record.nonce, body.nonce);
        let max_gas = action_max_gas(
            body,
            num_required_signatures(&fake.transaction.authorization),
        );
        assert_eq!(
            Some(fake.sender_record.balance),
            action_max_cost(body, max_gas)
        );
    }
    let owner = generator.account();
    let payload = Action::ChangeConfig(TripletIndex::new(0).unwrap(), owner.policy().clone());
    let body = generator.action_body_with(&owner, Nonce(0), payload);
    let tx = owner.sign_action(body).unwrap();
    let gas = action_max_gas(&tx.body, num_required_signatures(&tx.authorization));
    assert_eq!(
        Some(funded_action_record(&tx).unwrap().balance),
        action_max_cost(&tx.body, gas)
    );
}

#[test]
fn test_accounts_sign_with_the_generators_scheme() {
    for scheme in SignatureScheme::ALL {
        let mut generator = FakeTxGenerator::with_scheme(8, scheme);
        assert_eq!(generator.scheme(), scheme);
        let fake = generator.action_transaction().expect("signs");
        let tx = fake.transaction;
        assert_eq!(tx.authorization.sender()[0].public_key().scheme(), scheme);
        assert_eq!(
            tx.authorization
                .verify_signatures(&tx.tx_hash(FAKE_NETWORK), SchemeSet::single(scheme)),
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
    let account = generator.account();
    for _ in 0..200 {
        let body = generator.action_body(&account);
        assert_eq!(body.version, TransactionVersion::V1);
        assert_eq!(body.sender, account.address());
        assert!(*body.nonce <= 3, "nonce {}", body.nonce);
        assert_eq!(body.check(SchemeSet::single(generator.scheme())), Ok(()));
        assert!(
            (MIN_FAKE_PRICE..=MAX_FAKE_PRICE).contains(&body.price),
            "price {}",
            body.price
        );
        assert!(
            body.priority <= MAX_FAKE_PRIORITY && body.priority < body.price,
            "priority {} at price {}",
            body.priority,
            body.price
        );
        match &body.payload {
            Action::Transfer(_, transfers) => {
                assert!(transfers.len() <= 3, "{} transfers", transfers.len());
                for transfer in transfers.as_slice() {
                    assert!((1..=10_000).contains(&*transfer.amount), "{transfer:?}");
                }
            }
            Action::ChangeConfig(_, policy) => assert_eq!(policy, account.policy()),
            Action::Alert(level) => panic!("no alert is generated, found {level:?}"),
        }
    }
}

#[test]
fn test_generator_produces_every_shape_it_documents() {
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
        prices.insert(body.price.0);
        priorities.insert(body.priority.0);
        match body.payload {
            Action::Transfer(_, transfers) => {
                transfer_counts.insert(transfers.len());
                num_transfer_actions += 1;
            }
            Action::ChangeConfig(_, _) => num_changes += 1,
            Action::Alert(level) => panic!("no alert is generated, found {level:?}"),
        }
    }
    assert_eq!(nonces, BTreeSet::from([0, 1, 2, 3]));
    assert_eq!(transfer_counts, BTreeSet::from([1, 2, 3]));
    assert_eq!(prices, (1..=10).collect());
    assert_eq!(priorities, (0..=9).collect());
    assert!(num_changes > 0 && num_transfer_actions > num_changes);
}

#[test]
fn test_every_transaction_comes_from_a_fresh_account() {
    let mut generator = FakeTxGenerator::new(8);
    // Three signed actions have three senders.
    let mut senders: HashSet<Address> = (0..3)
        .map(|_| {
            generator
                .action_transaction()
                .expect("signs")
                .transaction
                .body
                .sender
        })
        .collect();
    assert_eq!(senders.len(), 3);
    // An action's sender is the generator's next account, and the accounts do not repeat:
    // twenty more, taken without signing, are twenty other addresses.
    senders.extend((0..20).map(|_| generator.account().address()));
    assert_eq!(senders.len(), 23);
}

#[test]
fn test_same_seed_reproduces_and_another_seed_differs() {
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
    assert_ne!(
        first[0].transaction.body.sender,
        other.transaction.body.sender
    );
}

#[test]
fn test_funded_record_is_none_when_the_cost_overflows() {
    let mut generator = FakeTxGenerator::new(8);
    let account = generator.account();
    let mut body = generator.action_body(&account);
    let record =
        funded_action_record(&account.sign_action(body.clone()).unwrap()).expect("small amounts");
    assert_eq!(record.nonce, body.nonce);
    body.price = GasPrice(u128::MAX);
    assert_eq!(
        funded_action_record(&account.sign_action(body.clone()).unwrap()),
        None
    );
}

#[test]
fn test_a_guarded_account_with_watchtowers_sends_a_co_signed_transfer_funded_exactly() {
    let mut generator = FakeTxGenerator::new(8);
    let guardian = generator.account();
    let watchtower = generator.account();
    let owner = generator.account();
    let policy = AccountPolicy::new(
        BoundedVec::new(owner.policy().keys().to_vec()).unwrap(),
        BoundedVec::new(vec![Triplet::new(true, 1, Delay::TwoHours).unwrap()]).unwrap(),
        BoundedVec::new(vec![Triplet::INITIAL]).unwrap(),
        Some(guardian.address()),
        BoundedVec::new(vec![watchtower.address()]).unwrap(),
        Some(1),
        None,
    )
    .unwrap();
    let address = owner.address();
    let owner = owner.with_policy(policy.clone());
    assert_eq!(owner.policy(), &policy);
    assert_eq!(owner.address(), address);
    let payload = Action::Transfer(TripletIndex::new(0).unwrap(), generator.transfers());
    let body = generator.action_body_with(&owner, Nonce(0), payload);
    let both = owner.co_sign_action(body.clone(), &guardian).unwrap();
    assert_eq!(
        both.authorization.verify_signatures(
            &both.tx_hash(FAKE_NETWORK),
            SchemeSet::single(generator.scheme())
        ),
        Ok(())
    );
    let co_signed = funded_action_record(&both).unwrap();
    let gas = action_max_gas(&body, num_required_signatures(&both.authorization));
    assert_eq!(Some(co_signed.balance), action_max_cost(&body, gas));
    let alone = funded_action_record(&owner.sign_action(body).unwrap()).unwrap();
    assert!(co_signed.balance > alone.balance);
}

#[test]
fn test_an_action_body_with_a_chosen_action_keeps_it_and_draws_the_rest_in_range() {
    let mut generator = FakeTxGenerator::new(8);
    let watchtower = generator.account();
    let owner = generator.account();
    let change = Action::ChangeConfig(TripletIndex::new(0).unwrap(), owner.policy().clone());
    let actions = [
        (&watchtower, Action::Alert(Delay::TwoHours)),
        (&owner, change),
    ];
    let mut prices = BTreeSet::new();
    let mut priorities = BTreeSet::new();
    for nonce in 0..100 {
        for (account, action) in &actions {
            let body = generator.action_body_with(account, Nonce(nonce), action.clone());
            assert_eq!(body.version, TransactionVersion::V1);
            assert_eq!(body.sender, account.address());
            assert_eq!(body.nonce, Nonce(nonce));
            assert_eq!(&body.payload, action);
            assert_eq!(body.check(SchemeSet::single(generator.scheme())), Ok(()));
            prices.insert(body.price.0);
            priorities.insert(body.priority.0);
        }
    }
    assert_eq!(prices, (1..=10).collect());
    assert_eq!(priorities, (0..=9).collect());
    // Signed by its sender, the alert carries the signature of the watchtower's own key.
    let alert = generator.action_body_with(&watchtower, Nonce(1), Action::Alert(Delay::TwoHours));
    let signed = watchtower.sign_action(alert).expect("signs");
    assert_eq!(
        signed.authorization.sender()[0].public_key().address(),
        watchtower.address()
    );
    assert_eq!(
        signed.authorization.verify_signatures(
            &signed.tx_hash(FAKE_NETWORK),
            SchemeSet::single(generator.scheme())
        ),
        Ok(())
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
