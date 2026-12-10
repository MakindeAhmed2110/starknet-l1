use ledger_core::{
    AccountDefinition, AccountDelays, AlertLevel, Digest, Salt, SignerKeyHashes, Transfer,
};
use starknet_pq_p2p::hash::BlockHash;
use starknet_pq_p2p::transfer_status::DropReason;

use super::*;

const NETWORK: NetworkId = NetworkId(5);
const CONFIG: WalletConfig = WalletConfig {
    network: NETWORK,
    rebroadcast_after_secs: 30,
    keep_nonces: 2,
};
const FUNDS: u128 = 10_000_000;

fn key(seed: u8) -> SigningKey {
    SigningKey::slh_blake2s_128s(&[seed; 48])
}

/// The declaration of a single-key account of key `seed`, salted with `seed`.
fn declaration(seed: u8) -> AccountDeclaration {
    AccountDeclaration {
        definition: AccountDefinition::single_key(key(seed).public_key().key_hash()),
        salt: Salt([seed; 32]),
    }
}

/// The account of key `seed` under its single-key declaration.
fn account(seed: u8) -> WalletAccount {
    WalletAccount::new(key(seed), declaration(seed)).expect("the declaration lists the key")
}

/// A wallet of accounts 1 and 2, each observed with `FUNDS` at nonce 0.
fn wallet() -> Wallet {
    let mut wallet = Wallet::new(vec![account(1), account(2)], CONFIG);
    wallet.observe(0, record(FUNDS, 0), 1_000);
    wallet.observe(1, record(FUNDS, 0), 1_000);
    wallet
}

fn record(balance: u128, nonce: u64) -> AccountRecord {
    AccountRecord {
        balance: Amount(balance),
        nonce: Nonce(nonce),
        alert_level: AlertLevel::None,
        alert_raised_at: 0,
    }
}

/// A payment of `amount` to account 9 at a price of 3 and a priority of 1.
fn payment(amount: u128) -> Payment {
    payment_to(key(9).address(), amount)
}

/// The body of `transaction`, an action's.
fn body_of(transaction: &Transaction) -> &ActionBody {
    let Transaction::Action { body, .. } = transaction;
    body
}

/// A payment of `amount` to `recipient` at a price of 3 and a priority of 1.
fn payment_to(recipient: Address, amount: u128) -> Payment {
    Payment {
        transfers: Transfers::new(vec![Transfer {
            recipient,
            amount: Amount(amount),
        }])
        .unwrap(),
        price: Amount(3),
        priority: Amount(1),
    }
}

#[test]
fn an_account_is_a_key_and_a_declaration_the_key_signs_for_alone() {
    let account = account(1);
    assert_eq!(account.key().public_key(), key(1).public_key());
    assert_eq!(account.declaration(), &declaration(1));
    // A declaration that does not list the key.
    assert_eq!(
        WalletAccount::new(key(1), declaration(2)).err(),
        Some(WalletAccountError::KeyNotInDefinition {
            key_hash: key(1).public_key().key_hash()
        })
    );
    // A declaration that lists the key and asks for a second signature.
    let mut key_hashes = vec![
        key(1).public_key().key_hash(),
        key(2).public_key().key_hash(),
    ];
    key_hashes.sort();
    let two_of_two = AccountDeclaration {
        definition: AccountDefinition::new(
            key_hashes.clone(),
            2,
            AccountDelays::without_recovery(0).unwrap(),
            Vec::new(),
            None,
        )
        .expect("two sorted keys and a threshold of two"),
        salt: Salt([1; 32]),
    };
    assert_eq!(
        WalletAccount::new(key(1), two_of_two).err(),
        Some(WalletAccountError::ThresholdAboveOne { threshold: 2 })
    );
    // One of two keys signs alone: the wallet can send from it.
    let one_of_two = AccountDeclaration {
        definition: AccountDefinition::new(
            key_hashes,
            1,
            AccountDelays::without_recovery(0).unwrap(),
            Vec::new(),
            None,
        )
        .expect("two sorted keys and a threshold of one"),
        salt: Salt([1; 32]),
    };
    assert!(WalletAccount::new(key(1), one_of_two).is_ok());
    assert_eq!(
        WalletAccountError::ThresholdAboveOne { threshold: 2 }.to_string(),
        "the declared definition asks for 2 signatures, and the wallet signs with one key"
    );
}

/// The declaration of the account of key `seed`, salted with `seed`, whose transfers wait 2
/// seconds and whose guardian is `guardian`.
fn guarded_declaration(seed: u8, guardian: &WalletAccount) -> AccountDeclaration {
    AccountDeclaration {
        definition: AccountDefinition::new(
            vec![key(seed).public_key().key_hash()],
            1,
            AccountDelays::without_recovery(2).unwrap(),
            Vec::new(),
            Some(guardian.declaration().address()),
        )
        .expect("one key at a threshold of one, a delay and a guardian"),
        salt: Salt([seed; 32]),
    }
}

#[test]
fn test_an_account_with_a_guardian_is_paid_from_only_with_its_guardian_s_key() {
    let guardian = account(1);
    let guardian_address = guardian.declaration().address();
    let guarded = guarded_declaration(3, &guardian);
    // A transfer of the account needs its guardian's signature.
    assert_eq!(
        WalletAccount::new(key(3), guarded.clone()).err(),
        Some(WalletAccountError::NoGuardianKey {
            guardian: guardian_address
        })
    );
    // Another account as its guardian, or a guardian for an account that names none.
    let other = account(2);
    assert_eq!(
        WalletAccount::with_guardian(key(3), guarded.clone(), &other).err(),
        Some(WalletAccountError::NotTheGuardian {
            named: Some(guardian_address),
            given: other.declaration().address(),
        })
    );
    assert_eq!(
        WalletAccount::with_guardian(key(3), declaration(3), &guardian).err(),
        Some(WalletAccountError::NotTheGuardian {
            named: None,
            given: guardian_address,
        })
    );
    // The account's own key is checked as without a guardian.
    assert_eq!(
        WalletAccount::with_guardian(key(4), guarded.clone(), &guardian).err(),
        Some(WalletAccountError::KeyNotInDefinition {
            key_hash: key(4).public_key().key_hash()
        })
    );
    assert_eq!(
        WalletAccountError::NoGuardianKey {
            guardian: guardian_address
        }
        .to_string(),
        format!(
            "the declared definition names the guardian {guardian_address}, and the wallet \
             holds no key of it"
        )
    );

    // Its payment is signed by both: its key and the guardian's, over the body's hash.
    let account = WalletAccount::with_guardian(key(3), guarded.clone(), &guardian)
        .expect("the declaration lists the key and names the guardian");
    assert!(account.transfers_wait());
    let mut wallet = Wallet::new(vec![account], CONFIG);
    wallet.observe(0, record(FUNDS, 0), 1_000);
    let tx = wallet.send(0, payment(100), 1_000).unwrap();
    assert_eq!(body_of(&tx).signer_set, SignerSet::Both);
    assert_eq!(body_of(&tx).sender, guarded.address());
    assert_eq!(
        tx.verify_signatures(),
        Ok(SignerKeyHashes {
            owner: Some(key(3).public_key().key_hash()),
            custodian: Some(key(1).public_key().key_hash()),
        })
    );
}

#[test]
fn test_the_balance_of_an_account_with_a_guardian_covers_both_signatures() {
    let guardian = account(1);
    let guarded = guarded_declaration(3, &guardian);
    let account = WalletAccount::with_guardian(key(3), guarded.clone(), &guardian)
        .expect("the declaration lists the key and names the guardian");
    let mut wallet = Wallet::new(vec![account], CONFIG);
    wallet.observe(0, record(FUNDS, 0), 1_000);
    let unsigned = wallet.prepare(0, payment(100)).unwrap();
    let max_gas = action_max_gas(
        &unsigned.body,
        num_required_signatures(
            Some(&guarded.definition),
            Some(&guardian.declaration().definition),
        ),
    );
    let max_cost = action_max_cost(&unsigned.body, max_gas).unwrap().0;
    // The owner's signature alone costs less: a balance that covers only that is short.
    let owner_alone = action_max_cost(
        &unsigned.body,
        action_max_gas(
            &unsigned.body,
            num_required_signatures(Some(&guarded.definition), None),
        ),
    )
    .unwrap()
    .0;
    assert!(owner_alone < max_cost, "{owner_alone} {max_cost}");
    wallet.observe(0, record(max_cost - 1, 0), 1_000);
    assert_eq!(
        wallet.prepare(0, payment(100)).err(),
        Some(OrderError::BalanceNotCovered)
    );
    wallet.observe(0, record(max_cost, 0), 1_000);
    assert!(wallet.prepare(0, payment(100)).is_ok());
}

#[test]
fn test_an_account_pays_once_its_guardian_of_the_wallet_has_declared() {
    let guardian = account(1);
    let guarded = || {
        WalletAccount::with_guardian(key(3), guarded_declaration(3, &guardian), &guardian)
            .expect("the declaration lists the key and names the guardian")
    };
    let mut wallet = Wallet::new(vec![account(1), guarded()], CONFIG);
    wallet.observe(0, record(FUNDS, 0), 1_000);
    wallet.observe(1, record(FUNDS, 0), 1_000);
    // The guardian has sent nothing, so it declared nothing: the node would refuse the
    // payment, and the wallet does not sign it.
    assert!(wallet.is_idle(1));
    assert!(!wallet.may_send(1));
    assert_eq!(
        wallet.send(1, payment(100), 1_000),
        Err(OrderError::GuardianUndeclared)
    );
    assert_eq!(wallet.stats().sent, 0);
    assert_eq!(
        OrderError::GuardianUndeclared.to_string(),
        "the account's guardian has not declared its definition yet"
    );

    // The guardian's first transaction, which declares it, is included.
    assert!(wallet.may_send(0));
    wallet.send(0, payment(100), 1_000).unwrap();
    assert!(
        !wallet.may_send(0),
        "the guardian's own transaction is live"
    );
    wallet.observe(0, record(FUNDS - 500, 1), 1_001);
    assert!(wallet.may_send(1));
    assert!(wallet.prepare(1, payment(100)).is_ok());

    // A reorg took it out: the account waits again.
    wallet.observe(0, record(FUNDS, 0), 1_002);
    assert!(!wallet.may_send(1));

    // A guardian that is not an account of the wallet is taken to have declared: the wallet
    // does not read its record.
    let mut wallet = Wallet::new(vec![guarded()], CONFIG);
    wallet.observe(0, record(FUNDS, 0), 1_000);
    assert!(wallet.may_send(0));
    assert!(wallet.prepare(0, payment(100)).is_ok());
}

#[test]
fn a_payment_is_signed_by_the_account_at_its_nonce() {
    let mut wallet = wallet();
    assert_eq!(wallet.num_accounts(), 2);
    // The account's address is its declaration's, not its key's.
    assert_eq!(wallet.address(0), declaration(1).address());
    wallet.observe(0, record(FUNDS, 7), 1_000);
    let tx = wallet.send(0, payment(100), 1_000).unwrap();
    assert_eq!(
        body_of(&tx),
        &ActionBody {
            version: TransactionVersion::V1,
            network: NETWORK,
            sender: declaration(1).address(),
            nonce: Nonce(7),
            price: Amount(3),
            priority: Amount(1),
            signer_set: SignerSet::Owner,
            // Past the account's first transaction, the body declares nothing.
            declaration: None,
            action: Action::Transfers(payment(100).transfers),
        }
    );
    assert_eq!(tx.verify(&declaration(1).definition), Ok(()));
    assert_eq!(
        tx.signer_key_hashes().owner,
        Some(key(1).public_key().key_hash())
    );
    assert_eq!(wallet.record(0), &record(FUNDS, 7));
}

#[test]
fn test_an_accounts_first_payment_carries_its_declaration() {
    let mut wallet = wallet();
    let first = wallet.send(0, payment(100), 1_000).unwrap();
    assert_eq!(body_of(&first).nonce, Nonce(0));
    assert_eq!(body_of(&first).declaration, Some(declaration(1)));
    // The signature verifies under the declared definition, and under no other.
    assert_eq!(first.verify(&declaration(1).definition), Ok(()));
    assert_eq!(
        first.verify(&declaration(2).definition),
        Err(ledger_core::VerifyError::DefinitionNotDeclared)
    );
    assert_eq!(first.verify_signatures(), Ok(first.signer_key_hashes()));
    // The next one, once the first is included, carries none.
    wallet.observe(0, record(FUNDS - 500, 1), 1_000);
    let second = wallet.send(0, payment(100), 1_010).unwrap();
    assert_eq!(body_of(&second).nonce, Nonce(1));
    assert_eq!(body_of(&second).declaration, None);
}

#[test]
fn an_account_has_a_single_live_transaction() {
    let mut wallet = wallet();
    assert!(wallet.is_idle(0));
    wallet.send(0, payment(100), 1_000).unwrap();
    assert!(!wallet.is_idle(0));
    assert!(wallet.is_idle(1), "the other account is free");
    assert_eq!(wallet.send(0, payment(100), 1_001), Err(OrderError::Busy));
    // The state shows the transaction included: the account can send again, at the next nonce.
    wallet.observe(0, record(FUNDS - 500, 1), 1_000);
    assert!(wallet.is_idle(0));
    let next = wallet.send(0, payment(100), 1_010).unwrap();
    assert_eq!(body_of(&next).nonce, Nonce(1));
}

#[test]
fn the_balance_must_cover_the_most_the_payment_can_cost() {
    let mut wallet = wallet();
    let draft = ActionBody {
        version: TransactionVersion::V1,
        network: NETWORK,
        sender: wallet.address(0),
        nonce: Nonce(0),
        price: Amount(3),
        priority: Amount(1),
        signer_set: SignerSet::Owner,
        declaration: Some(declaration(1)),
        action: Action::Transfers(payment(100).transfers),
    };
    // The wallet budgets for the recipient being a new record, under its one signature.
    let max_gas = action_max_gas(
        &draft,
        num_required_signatures(Some(&declaration(1).definition), None),
    );
    let max_cost = 100 + 3 * u128::from(max_gas);
    wallet.observe(0, record(max_cost - 1, 0), 1_000);
    assert_eq!(
        wallet.send(0, payment(100), 1_000),
        Err(OrderError::BalanceNotCovered)
    );
    assert!(wallet.is_idle(0), "nothing was recorded");
    wallet.observe(0, record(max_cost, 0), 1_000);
    assert!(wallet.send(0, payment(100), 1_000).is_ok());
    assert_eq!(wallet.stats().sent, 1);
}

#[test]
fn stats_follow_sending_confirmation_and_balances() {
    let mut wallet = wallet();
    assert_eq!(
        wallet.stats(),
        WalletStats {
            num_accounts: 2,
            balance: 2 * FUNDS,
            ..WalletStats::default()
        }
    );
    wallet.send(0, payment(100), 1_000).unwrap();
    wallet.send(1, payment(100), 1_000).unwrap();
    let stats = wallet.stats();
    assert_eq!((stats.sent, stats.pending, stats.confirmed), (2, 2, 0));
    wallet.observe(0, record(FUNDS - 400, 1), 1_000);
    let stats = wallet.stats();
    assert_eq!((stats.sent, stats.pending, stats.confirmed), (2, 1, 1));
    assert_eq!(stats.balance, 2 * FUNDS - 400);
    // Observing the same state again changes nothing.
    wallet.observe(0, record(FUNDS - 400, 1), 1_000);
    assert_eq!(wallet.stats(), stats);
    assert!(stats.to_string().contains("sent=2 confirmed=1 pending=1"));
}

#[test]
fn a_transaction_not_included_in_time_is_announced_again() {
    let mut wallet = wallet();
    let tx = wallet.send(0, payment(100), 1_000).unwrap();
    assert!(wallet.due_rebroadcasts(1_029).is_empty());
    assert_eq!(wallet.due_rebroadcasts(1_030), vec![(0, tx.clone())]);
    // The clock starts again from the rebroadcast.
    assert!(wallet.due_rebroadcasts(1_059).is_empty());
    assert_eq!(wallet.due_rebroadcasts(1_060), vec![(0, tx)]);
    assert_eq!(wallet.stats().rebroadcasts, 2);
    // Once included, it is never announced again.
    wallet.observe(0, record(FUNDS - 400, 1), 1_000);
    assert!(wallet.due_rebroadcasts(9_999).is_empty());
}

#[test]
fn a_payment_prepared_and_signed_apart_is_recorded_only_when_handed_back() {
    let mut wallet = wallet();
    let unsigned = wallet.prepare(0, payment(100)).unwrap();
    // Nothing is recorded while it is being signed.
    assert!(wallet.is_idle(0));
    assert_eq!(wallet.stats().sent, 0);
    let signed = unsigned.sign().unwrap();
    assert_eq!(signed.nonce, Nonce(0));
    assert_eq!(body_of(&signed.transaction).nonce, Nonce(0));
    assert_eq!(
        signed.transaction.verify(&declaration(1).definition),
        Ok(())
    );
    wallet.record_sent(0, signed.clone(), 1_000);
    assert!(!wallet.is_idle(0));
    assert_eq!(wallet.stats().sent, 1);
    assert_eq!(
        wallet.prepare(0, payment(100)).err(),
        Some(OrderError::Busy)
    );
    assert_eq!(
        wallet.due_rebroadcasts(1_030),
        vec![(0, signed.transaction)]
    );
}

#[test]
fn a_new_peer_makes_the_pending_transactions_due_at_once() {
    let mut wallet = wallet();
    let _included = wallet.send(0, payment(100), 1_000).unwrap();
    let pending = wallet.send(1, payment(100), 1_000).unwrap();
    wallet.observe(0, record(FUNDS - 400, 1), 1_000);
    assert!(wallet.due_rebroadcasts(1_001).is_empty());
    wallet.announce_pending_again();
    // The transaction comes with the number of its account, the wallet's second.
    assert_eq!(wallet.due_rebroadcasts(1_001), vec![(1, pending)]);
    // The clock starts again from that announcement.
    assert!(wallet.due_rebroadcasts(1_030).is_empty());
}

#[test]
fn a_reorg_makes_a_confirmed_transaction_pending_again_without_signing_a_new_one() {
    let mut wallet = wallet();
    let tx = wallet.send(0, payment(100), 1_000).unwrap();
    wallet.observe(0, record(FUNDS - 400, 1), 1_000);
    assert_eq!(wallet.stats().confirmed, 1);
    // The block that included it left the chain: the account is back at nonce 0.
    wallet.observe(0, record(FUNDS, 0), 1_000);
    let stats = wallet.stats();
    assert_eq!((stats.confirmed, stats.pending, stats.reverted), (0, 1, 1));
    assert!(!wallet.is_idle(0));
    assert_eq!(wallet.send(0, payment(100), 1_100), Err(OrderError::Busy));
    // The same transaction is announced again, not a new one for the same nonce.
    assert_eq!(wallet.due_rebroadcasts(1_100), vec![(0, tx)]);
    wallet.observe(0, record(FUNDS - 400, 1), 1_000);
    assert_eq!(wallet.stats().confirmed, 1);
}

#[test]
fn sent_transactions_are_remembered_a_few_nonces_back() {
    let mut wallet = wallet();
    for nonce in 0..5u64 {
        wallet.observe(0, record(FUNDS, nonce), 1_000);
        wallet.send(0, payment(1), 1_000).unwrap();
    }
    wallet.observe(0, record(FUNDS, 5), 1_000);
    assert_eq!(wallet.stats().confirmed, 5);
    // `keep_nonces` is 2: a reorg back to nonce 3 finds the transaction sent there; one back
    // to nonce 1 does not, and the account is free to sign a new one.
    wallet.observe(0, record(FUNDS, 3), 1_000);
    assert!(!wallet.is_idle(0));
    wallet.observe(0, record(FUNDS, 1), 1_000);
    assert!(wallet.is_idle(0));
}

#[test]
fn a_transaction_the_node_refused_is_forgotten() {
    let mut wallet = wallet();
    let tx = wallet.send(0, payment(100), 1_000).unwrap();
    wallet.forget(0, body_of(&tx).nonce);
    assert!(wallet.is_idle(0));
    assert_eq!(wallet.stats().sent, 0);
    wallet.forget(0, body_of(&tx).nonce);
    assert_eq!(wallet.stats().sent, 0);
    assert_eq!(
        OrderError::Busy.to_string(),
        "the account's last transaction is not included yet"
    );
}

fn inclusion_at_or_below(wallet: &Wallet, bound_ms: u64) -> u64 {
    wallet
        .timings()
        .inclusion
        .cumulative_counts()
        .find_map(|(upper_bound_ms, count)| (upper_bound_ms == bound_ms).then_some(count))
        .unwrap()
}

#[test]
fn the_time_to_inclusion_runs_from_sending_to_the_first_observation_past_the_nonce() {
    let mut wallet = wallet();
    assert_eq!(wallet.timings().inclusion.count(), 0);
    wallet.send(0, payment(100), 1_000).unwrap();
    wallet.send(1, payment(100), 1_004).unwrap();
    // Not included yet: nothing is timed, however often the account is observed.
    wallet.observe(0, record(FUNDS, 0), 1_005);
    assert_eq!(wallet.timings().inclusion.count(), 0);

    // Account 0's is included 12 seconds after it was sent, account 1's after 46.
    wallet.observe(0, record(FUNDS - 400, 1), 1_012);
    wallet.observe(1, record(FUNDS - 400, 1), 1_050);
    assert_eq!(wallet.timings().inclusion.count(), 2);
    assert_eq!(wallet.timings().inclusion.sum_ms(), 58_000);
    assert_eq!(inclusion_at_or_below(&wallet, 10_000), 0);
    assert_eq!(inclusion_at_or_below(&wallet, 15_000), 1);
    assert_eq!(inclusion_at_or_below(&wallet, 45_000), 1);
    assert_eq!(inclusion_at_or_below(&wallet, 60_000), 2);

    // Observed again, and rebroadcasts in between, do not time it again.
    wallet.observe(0, record(FUNDS - 400, 1), 1_090);
    assert_eq!(wallet.timings().inclusion.count(), 2);
}

#[test]
fn a_reverted_transaction_included_again_is_timed_once() {
    let mut wallet = wallet();
    wallet.send(0, payment(100), 1_000).unwrap();
    wallet.observe(0, record(FUNDS - 400, 1), 1_003);
    // A reorg takes it out, and a later block includes it again.
    wallet.observe(0, record(FUNDS, 0), 1_010);
    assert_eq!(wallet.stats().reverted, 1);
    wallet.observe(0, record(FUNDS - 400, 1), 1_200);
    assert_eq!(wallet.stats().confirmed, 1);
    assert_eq!(wallet.timings().inclusion.count(), 1);
    assert_eq!(wallet.timings().inclusion.sum_ms(), 3_000);
}

#[test]
fn a_clock_that_went_back_times_an_inclusion_at_zero() {
    let mut wallet = wallet();
    wallet.send(0, payment(100), 1_000).unwrap();
    wallet.observe(0, record(FUNDS - 400, 1), 990);
    assert_eq!(wallet.timings().inclusion.count(), 1);
    assert_eq!(wallet.timings().inclusion.sum_ms(), 0);
    assert_eq!(inclusion_at_or_below(&wallet, 1_000), 1);
}

#[test]
fn signing_times_are_kept_to_the_millisecond() {
    let mut wallet = wallet();
    wallet.record_signing(Duration::from_micros(90_400));
    wallet.record_signing(Duration::from_millis(3));
    wallet.record_signing(Duration::from_secs(11));
    let signing = &wallet.timings().signing;
    assert_eq!(signing.count(), 3);
    assert_eq!(signing.sum_ms(), 90 + 3 + 11_000);
    assert_eq!(
        signing.cumulative_counts().collect::<Vec<_>>(),
        vec![
            (1, 0),
            (2, 0),
            (5, 1),
            (10, 1),
            (25, 1),
            (50, 1),
            (100, 2),
            (250, 2),
            (500, 2),
            (1_000, 2),
            (2_500, 2),
            (5_000, 2),
            (10_000, 2),
        ]
    );
    // Signing is not sending: the wallet's other figures stand.
    assert_eq!(wallet.stats().sent, 0);
    assert_eq!(wallet.timings().inclusion.count(), 0);
}

/// The account of key `seed` whose transfers wait `delay_seconds`.
fn delayed_account(seed: u8, delay_seconds: u64) -> WalletAccount {
    let declaration = AccountDeclaration {
        definition: AccountDefinition::new(
            vec![key(seed).public_key().key_hash()],
            1,
            AccountDelays::without_recovery(delay_seconds).unwrap(),
            vec![],
            None,
        )
        .unwrap(),
        salt: Salt([seed; 32]),
    };
    WalletAccount::new(key(seed), declaration).expect("the declaration lists the key")
}

/// A wallet of an account of key 1 whose transfers wait 2 seconds, then the single-key
/// account of key 2, each having paid once at nonce 0, its payment included. Returns the
/// wallet and the ID of the delayed transfer.
fn wallet_with_a_delayed_transfer() -> (Wallet, TxHash) {
    let delayed = delayed_account(1, 2);
    assert!(delayed.transfers_wait());
    assert!(!account(2).transfers_wait());
    let mut wallet = Wallet::new(vec![delayed, account(2)], CONFIG);
    wallet.observe(0, record(FUNDS, 0), 1_000);
    wallet.observe(1, record(FUNDS, 0), 1_000);
    let delayed_transfer = wallet.send(0, payment(100), 1_000).unwrap();
    wallet.send(1, payment(100), 1_000).unwrap();
    // Before its inclusion nothing is followed.
    assert_eq!(wallet.followed_transfers(), vec![]);
    wallet.observe(0, record(FUNDS - 300, 1), 1_001);
    wallet.observe(1, record(FUNDS - 400, 1), 1_001);
    (wallet, delayed_transfer.tx_hash())
}

/// (waiting, released, dropped) of `wallet`'s stats.
fn ends(wallet: &Wallet) -> (u64, u64, u64) {
    let stats = wallet.stats();
    (stats.waiting, stats.released, stats.dropped)
}

#[test]
fn test_an_included_delayed_transfer_waits_until_a_release_phase_releases_it() {
    let (mut wallet, delayed_tx) = wallet_with_a_delayed_transfer();
    // Only the delayed transfer is followed: the other paid in its block.
    assert_eq!(wallet.followed_transfers(), vec![(0, Nonce(0), delayed_tx)]);
    assert_eq!(ends(&wallet), (1, 0, 0));

    // The node holds no request of it yet, then it waits, then a phase moved it later: it
    // still waits.
    assert_eq!(wallet.observe_release(0, Nonce(0), None), None);
    assert_eq!(wallet.observe_release(0, Nonce(0), waiting(1_005)), None);
    assert_eq!(wallet.observe_release(0, Nonce(0), waiting(1_010)), None);
    assert_eq!(ends(&wallet), (1, 0, 0));

    // Released: reported once, counted once, and still followed.
    assert_eq!(
        wallet.observe_release(0, Nonce(0), released()),
        Some(TransferEnd::Released)
    );
    assert_eq!(wallet.observe_release(0, Nonce(0), released()), None);
    assert_eq!(ends(&wallet), (0, 1, 0));
    assert_eq!(wallet.followed_transfers(), vec![(0, Nonce(0), delayed_tx)]);
    assert!(
        wallet
            .stats()
            .to_string()
            .ends_with("waiting=0 released=1 dropped=0")
    );
}

#[test]
fn test_a_delayed_transfer_dropped_either_way_is_dropped() {
    for state in [
        dropped_state(DropReason::Canceled),
        dropped_state(DropReason::InsufficientFunds),
    ] {
        let (mut wallet, _) = wallet_with_a_delayed_transfer();
        assert_eq!(
            wallet.observe_release(0, Nonce(0), status_of(state)),
            Some(TransferEnd::Dropped),
            "{state:?}"
        );
        assert_eq!(ends(&wallet), (0, 0, 1), "{state:?}");
    }
}

#[test]
fn test_a_canceled_transfer_awaits_its_release_until_a_block_drops_it() {
    let (mut wallet, _) = wallet_with_a_delayed_transfer();
    let max_cost = max_cost_of(&wallet, 0, payment(100));
    // A config change canceled it, and no block has dropped it yet: a reorg that takes out
    // the change can still pay it, so it waits and its 100 stay promised.
    let canceled = DelayedState::Dropped {
        reason: DropReason::Canceled,
        block_hash: None,
    };
    assert_eq!(
        wallet.observe_release(0, Nonce(0), status_of(canceled)),
        None
    );
    assert_eq!(ends(&wallet), (1, 0, 0));
    wallet.observe(0, record(max_cost + 99, 1), 1_002);
    assert_eq!(
        wallet.prepare(0, payment(100)).err(),
        Some(OrderError::BalanceNotCovered)
    );

    // The release phase of `END_BLOCK` drops it: it ended, and its 100 are promised no more.
    assert_eq!(
        wallet.observe_release(0, Nonce(0), status_of(dropped_state(DropReason::Canceled))),
        Some(TransferEnd::Dropped)
    );
    assert_eq!(ends(&wallet), (0, 0, 1));
    assert!(wallet.prepare(0, payment(100)).is_ok());
}

#[test]
fn test_a_reorg_takes_back_how_a_delayed_transfer_ended() {
    let (mut wallet, delayed_tx) = wallet_with_a_delayed_transfer();
    wallet.observe_release(0, Nonce(0), released());

    // A reorg took out the block that released it: it waits again, and a phase on the new
    // branch drops it.
    assert_eq!(wallet.observe_release(0, Nonce(0), waiting(1_005)), None);
    assert_eq!(ends(&wallet), (1, 0, 0));
    assert_eq!(
        wallet.observe_release(0, Nonce(0), dropped(DropReason::InsufficientFunds)),
        Some(TransferEnd::Dropped)
    );
    assert_eq!(ends(&wallet), (0, 0, 1));

    // A deeper reorg took out its request: it is pending, not followed, and counted nowhere.
    wallet.observe(0, record(FUNDS, 0), 1_002);
    assert_eq!(wallet.stats().reverted, 1);
    assert_eq!(wallet.followed_transfers(), vec![]);
    assert_eq!(ends(&wallet), (0, 0, 0));
    // What the node says of it then changes nothing.
    assert_eq!(wallet.observe_release(0, Nonce(0), released()), None);
    assert_eq!(ends(&wallet), (0, 0, 0));

    // Included again, it waits again.
    wallet.observe(0, record(FUNDS - 300, 1), 1_003);
    assert_eq!(wallet.followed_transfers(), vec![(0, Nonce(0), delayed_tx)]);
    assert_eq!(ends(&wallet), (1, 0, 0));
}

#[test]
fn test_a_transfer_that_paid_in_its_block_or_is_unknown_has_no_release_to_observe() {
    let (mut wallet, _) = wallet_with_a_delayed_transfer();
    assert_eq!(wallet.observe_release(1, Nonce(0), released()), None);
    assert_eq!(wallet.observe_release(0, Nonce(5), released()), None);
    assert_eq!(ends(&wallet), (1, 0, 0));
}

#[test]
fn test_a_payment_may_not_spend_the_amounts_of_a_transfer_awaiting_its_release() {
    let ends_of_the_wait = [
        DelayedState::Released {
            block_hash: END_BLOCK,
        },
        dropped_state(DropReason::Canceled),
        dropped_state(DropReason::InsufficientFunds),
    ];
    for state in ends_of_the_wait {
        // Account 0's transfer of 100 at nonce 0 awaits its release: its 100 are still in the
        // balance.
        let (mut wallet, _) = wallet_with_a_delayed_transfer();
        let max_cost = max_cost_of(&wallet, 0, payment(100));
        wallet.observe(0, record(max_cost + 99, 1), 1_002);
        assert_eq!(
            wallet.prepare(0, payment(100)).err(),
            Some(OrderError::BalanceNotCovered),
            "{state:?}"
        );
        wallet.observe(0, record(max_cost + 100, 1), 1_002);
        assert!(wallet.prepare(0, payment(100)).is_ok(), "{state:?}");

        // Moved later, it still awaits its release.
        wallet.observe_release(0, Nonce(0), waiting(1_010));
        wallet.observe(0, record(max_cost + 99, 1), 1_003);
        assert_eq!(
            wallet.prepare(0, payment(100)).err(),
            Some(OrderError::BalanceNotCovered),
            "{state:?}"
        );

        // Released or dropped, its amounts are promised no more.
        wallet.observe_release(0, Nonce(0), status_of(state));
        wallet.observe(0, record(max_cost, 1), 1_004);
        assert!(wallet.prepare(0, payment(100)).is_ok(), "{state:?}");
        wallet.observe(0, record(max_cost - 1, 1), 1_004);
        assert_eq!(
            wallet.prepare(0, payment(100)).err(),
            Some(OrderError::BalanceNotCovered),
            "{state:?}"
        );
    }
}

#[test]
fn test_a_transfer_awaiting_its_release_is_remembered_past_keep_nonces() {
    let (mut wallet, delayed_tx) = wallet_with_a_delayed_transfer();
    let mut followed = vec![(0, Nonce(0), delayed_tx)];
    for nonce in 1..4u64 {
        let transaction = wallet.send(0, payment(1), 1_010).unwrap();
        wallet.observe(0, record(FUNDS - 300, nonce + 1), 1_011);
        followed.push((0, Nonce(nonce), transaction.tx_hash()));
    }
    // `keep_nonces` is 2 and the account is at nonce 4: the transfers at nonces 0 and 1 are
    // remembered only because they await their release.
    assert_eq!(wallet.followed_transfers(), followed);
    assert_eq!(ends(&wallet), (4, 0, 0));

    // Released at nonce 4, they are forgotten once the account's nonce is past 4 + 2.
    for nonce in 0..2 {
        wallet.observe_release(0, Nonce(nonce), released());
    }
    wallet.observe(0, record(FUNDS - 300, 6), 1_012);
    assert_eq!(wallet.followed_transfers(), followed);
    wallet.observe(0, record(FUNDS - 300, 7), 1_012);
    assert_eq!(wallet.followed_transfers(), followed[2..].to_vec());
    assert_eq!(ends(&wallet), (2, 2, 0));
}

#[test]
fn test_an_ended_transfer_is_remembered_keep_nonces_past_its_end() {
    let (mut wallet, delayed_tx) = wallet_with_a_delayed_transfer();
    // The account pays at nonces 1 to 3 while its transfer at nonce 0 waits.
    let mut later = Vec::new();
    for nonce in 1..4u64 {
        let transaction = wallet.send(0, payment(1), 1_010).unwrap();
        wallet.observe(0, record(FUNDS - 300, nonce + 1), 1_011);
        later.push((0, Nonce(nonce), transaction.tx_hash()));
    }
    let followed = |first: Option<TxHash>, later: &[(usize, Nonce, TxHash)]| {
        let mut followed: Vec<_> = first.map(|tx| (0, Nonce(0), tx)).into_iter().collect();
        followed.extend_from_slice(later);
        followed
    };
    // Released at nonce 4: `keep_nonces`, 2, counts from there, not from nonce 0.
    assert_eq!(
        wallet.observe_release(0, Nonce(0), released()),
        Some(TransferEnd::Released)
    );
    wallet.observe(0, record(FUNDS - 400, 4), 1_012);
    assert_eq!(
        wallet.followed_transfers(),
        followed(Some(delayed_tx), &later)
    );

    // A reorg took out the block that released it alone: it waits again, and its amounts
    // are promised again.
    assert_eq!(wallet.observe_release(0, Nonce(0), waiting(1_005)), None);
    assert_eq!(ends(&wallet), (4, 0, 0));
    let max_cost = max_cost_of(&wallet, 0, payment(100));
    wallet.observe(0, record(max_cost + 102, 4), 1_013);
    assert_eq!(
        wallet.prepare(0, payment(100)).err(),
        Some(OrderError::BalanceNotCovered)
    );
    wallet.observe(0, record(max_cost + 103, 4), 1_013);
    assert!(wallet.prepare(0, payment(100)).is_ok());

    // Released again, it is forgotten once the account has used two nonces past 4.
    wallet.observe_release(0, Nonce(0), released());
    for nonce in 4..7u64 {
        wallet.observe(0, record(FUNDS - 400, nonce), 1_014);
        let transaction = wallet.send(0, payment(1), 1_014).unwrap();
        later.push((0, Nonce(nonce), transaction.tx_hash()));
    }
    wallet.observe(0, record(FUNDS - 400, 6), 1_015);
    assert_eq!(
        wallet.followed_transfers(),
        followed(Some(delayed_tx), &later[..5])
    );
    wallet.observe(0, record(FUNDS - 400, 7), 1_015);
    assert_eq!(wallet.followed_transfers(), followed(None, &later));
    assert_eq!(ends(&wallet), (6, 1, 0));
}

#[test]
fn test_a_transfer_ended_again_in_another_block_is_remembered_keep_nonces_past_that_end() {
    let (mut wallet, delayed_tx) = wallet_with_a_delayed_transfer();
    // Released at nonce 1, then the account pays at nonces 1 and 2.
    assert_eq!(
        wallet.observe_release(0, Nonce(0), released()),
        Some(TransferEnd::Released)
    );
    let mut later = Vec::new();
    for nonce in 1..3u64 {
        let transaction = wallet.send(0, payment(1), 1_010).unwrap();
        wallet.observe(0, record(FUNDS - 300, nonce + 1), 1_011);
        later.push((0, Nonce(nonce), transaction.tx_hash()));
    }

    // At nonce 3, a reorg replaced the block that released it with one that releases it too:
    // the end is the same, and `keep_nonces`, 2, now counts from 3.
    let released_again = DelayedState::Released {
        block_hash: OTHER_END_BLOCK,
    };
    assert_eq!(
        wallet.observe_release(0, Nonce(0), status_of(released_again)),
        None
    );
    assert_eq!(ends(&wallet), (2, 1, 0));
    for nonce in 3..5u64 {
        let transaction = wallet.send(0, payment(1), 1_012).unwrap();
        wallet.observe(0, record(FUNDS - 300, nonce + 1), 1_013);
        later.push((0, Nonce(nonce), transaction.tx_hash()));
    }
    let mut followed = vec![(0, Nonce(0), delayed_tx)];
    followed.extend_from_slice(&later);
    assert_eq!(wallet.followed_transfers(), followed);

    // Past nonce 5 it is forgotten.
    wallet.observe(0, record(FUNDS - 300, 6), 1_014);
    assert_eq!(wallet.followed_transfers(), later);
}

#[test]
fn test_a_cancel_is_a_change_that_changes_nothing_signed_by_the_owner_alone() {
    let guardian = account(1);
    let guarded = guarded_declaration(3, &guardian);
    let account = WalletAccount::with_guardian(key(3), guarded.clone(), &guardian)
        .expect("the declaration lists the key and names the guardian");
    let mut wallet = Wallet::new(vec![guardian, account], CONFIG);
    wallet.observe(0, record(FUNDS, 1), 1_000);
    wallet.observe(1, record(FUNDS, 4), 1_000);
    let tx = wallet.send(1, CANCEL, 1_000).unwrap();
    let body = body_of(&tx);
    assert_eq!(
        body.action,
        Action::ChangeDefinition(DefinitionChange::default())
    );
    // The guardian does not sign it, though it co-signs the account's transfers.
    assert_eq!(body.signer_set, SignerSet::Owner);
    assert_eq!(
        (body.sender, body.nonce, body.price, body.priority),
        (guarded.address(), Nonce(4), Amount(3), Amount(1))
    );
    assert_eq!(body.declaration, None);
    assert_eq!(
        tx.verify_signatures(),
        Ok(SignerKeyHashes {
            owner: Some(key(3).public_key().key_hash()),
            custodian: None,
        })
    );
    // It is no delayed transfer: included, it waits for no release and is not followed.
    wallet.observe(1, record(FUNDS - 10, 5), 1_001);
    assert_eq!(wallet.stats().confirmed, 1);
    assert_eq!(wallet.followed_transfers(), vec![]);
    assert_eq!(ends(&wallet), (0, 0, 0));

    // As an account's first transaction it carries the declaration.
    let mut first = Wallet::new(vec![delayed_account(5, 2)], CONFIG);
    first.observe(0, record(FUNDS, 0), 1_000);
    let tx = first.send(0, CANCEL, 1_000).unwrap();
    assert_eq!(
        body_of(&tx).declaration.as_ref(),
        Some(delayed_account(5, 2).declaration())
    );
}

#[test]
fn test_the_balance_covers_a_cancel_and_the_amounts_awaiting_release() {
    // Account 0's transfer of 100 at nonce 0 awaits its release: the change may not spend its
    // 100 either.
    let (mut wallet, _) = wallet_with_a_delayed_transfer();
    let max_cost = max_cost_of(&wallet, 0, CANCEL);
    wallet.observe(0, record(max_cost + 100, 1), 1_002);
    assert!(wallet.prepare(0, CANCEL).is_ok());
    wallet.observe(0, record(max_cost + 99, 1), 1_002);
    assert_eq!(
        wallet.prepare(0, CANCEL).err(),
        Some(OrderError::BalanceNotCovered)
    );
}

#[test]
fn test_a_change_included_holds_its_account_until_the_tip_is_an_owner_delay_later() {
    // Account 0's transfers and owner's changes wait 2 seconds.
    let mut wallet = Wallet::new(vec![delayed_account(1, 2), account(2)], CONFIG);
    wallet.observe_tip(1_000);
    wallet.observe(0, record(FUNDS, 3), 1_000);
    wallet.observe(1, record(FUNDS, 3), 1_000);
    wallet.send(0, CANCEL, 1_000).unwrap();
    assert_eq!(wallet.prepare(0, payment(1)).err(), Some(OrderError::Busy));

    // First seen included at a tip stamped 1_005: the change's block is that one or an
    // earlier one, so it is due by 1_007.
    wallet.observe_tip(1_005);
    wallet.observe(0, record(FUNDS - 10, 4), 1_005);
    assert!(!wallet.may_send(0));
    assert_eq!(
        wallet.prepare(0, payment(1)).err(),
        Some(OrderError::ChangePending)
    );
    assert_eq!(
        wallet.prepare(0, CANCEL).err(),
        Some(OrderError::ChangePending)
    );
    // The other account is not held.
    assert!(wallet.may_send(1));
    // A later tip that still shows it included does not move the hold.
    wallet.observe_tip(1_006);
    wallet.observe(0, record(FUNDS - 10, 4), 1_006);
    assert!(!wallet.may_send(0));
    wallet.observe_tip(1_007);
    assert!(wallet.may_send(0));
    assert!(wallet.prepare(0, payment(1)).is_ok());
    assert_eq!(
        OrderError::ChangePending.to_string(),
        "the account's config change is not due"
    );
}

#[test]
fn test_a_change_a_reorg_takes_out_holds_its_account_again_from_its_next_inclusion() {
    let mut wallet = Wallet::new(vec![delayed_account(1, 2)], CONFIG);
    wallet.observe_tip(1_000);
    // The account's transactions before nonce 3 are not the wallet's.
    wallet.observe(0, record(FUNDS, 3), 1_000);
    wallet.send(0, CANCEL, 1_000).unwrap();
    wallet.observe(0, record(FUNDS - 10, 4), 1_000);
    assert!(!wallet.may_send(0));

    // A reorg to a chain where the account is at nonce 2: the change is in no block, and
    // nothing holds the account.
    wallet.observe_tip(1_001);
    wallet.observe(0, record(FUNDS, 2), 1_001);
    assert!(wallet.may_send(0));
    // Back at nonce 3 the change is the account's live transaction; included again, at a tip
    // stamped 1_010, it holds the account until 1_012.
    wallet.observe(0, record(FUNDS, 3), 1_001);
    assert_eq!(wallet.prepare(0, payment(1)).err(), Some(OrderError::Busy));
    wallet.observe_tip(1_010);
    wallet.observe(0, record(FUNDS - 10, 4), 1_010);
    wallet.observe_tip(1_011);
    assert!(!wallet.may_send(0));
    wallet.observe_tip(1_012);
    assert!(wallet.may_send(0));
}

#[test]
fn test_a_change_a_reorg_takes_out_holds_its_account_no_more_once_the_wallet_forgot_it() {
    // `keep_nonces` is 0: the wallet forgets the change as soon as it sees it included.
    let config = WalletConfig {
        keep_nonces: 0,
        ..CONFIG
    };
    let mut wallet = Wallet::new(vec![delayed_account(1, 2)], config);
    wallet.observe_tip(1_000);
    wallet.observe(0, record(FUNDS, 3), 1_000);
    wallet.send(0, CANCEL, 1_000).unwrap();
    wallet.observe(0, record(FUNDS - 10, 4), 1_000);
    assert!(!wallet.may_send(0));

    // A reorg to a chain where the account is back at nonce 3, at a tip before the change
    // would be due: the change is in no block, and nothing holds the account.
    wallet.observe_tip(1_001);
    wallet.observe(0, record(FUNDS, 3), 1_001);
    assert!(wallet.may_send(0));
}

#[test]
fn test_an_overdraft_sends_the_account_all_its_balance_but_its_most_fees() {
    // Account 0's transfer of 100 at nonce 0 awaits its release; a payment may not spend its
    // 100, and an overdraft does.
    let (wallet, _) = wallet_with_a_delayed_transfer();
    let balance = FUNDS - 300;
    let unsigned = wallet.prepare(0, OVERDRAW).unwrap();
    let most_fees = most_fees(&wallet, 0, &unsigned.body);
    let address = wallet.address(0);
    assert_eq!(
        unsigned.body.action,
        Action::Transfers(one_transfer(address, Amount(balance - most_fees)))
    );
    assert_eq!(unsigned.amounts, Amount(balance - most_fees));
    assert_eq!(
        (
            unsigned.body.signer_set,
            unsigned.body.price,
            unsigned.body.priority
        ),
        (SignerSet::Owner, Amount(3), Amount(1))
    );
    let definition = &wallet.accounts[0].account.declaration.definition;
    let max_gas = action_max_gas(
        &unsigned.body,
        num_required_signatures(Some(definition), None),
    );
    assert_eq!(
        action_max_cost(&unsigned.body, max_gas),
        Some(Amount(balance))
    );
    assert_eq!(
        wallet.prepare(0, payment(balance - most_fees)).err(),
        Some(OrderError::BalanceNotCovered)
    );

    // The least balance it is sent from covers its most fees and an amount of 1.
    let (mut wallet, _) = wallet_with_a_delayed_transfer();
    wallet.observe(0, record(most_fees + 1, 1), 1_002);
    let unsigned = wallet.prepare(0, OVERDRAW).unwrap();
    assert_eq!(unsigned.amounts, Amount(1));
    wallet.observe(0, record(most_fees, 1), 1_002);
    assert_eq!(
        wallet.prepare(0, OVERDRAW).err(),
        Some(OrderError::BalanceNotCovered)
    );
}

#[test]
fn test_an_overdrawn_account_pays_again_once_its_promised_amounts_are_within_its_balance() {
    // Account 0's transfer of 100 at nonce 0 awaits its release, and so does its overdraft at
    // nonce 1: together they promise more than the balance.
    let (mut wallet, _) = wallet_with_a_delayed_transfer();
    let overdraft = wallet.send(0, OVERDRAW, 1_002).unwrap();
    let Action::Transfers(transfers) = &body_of(&overdraft).action else {
        panic!("an overdraft is a transfer");
    };
    let overdrawn_amount = *transfers.as_slice()[0].amount;
    // Its block charged it its most fees.
    let most_fees = most_fees(&wallet, 0, body_of(&overdraft));
    assert_eq!(overdrawn_amount, FUNDS - 300 - most_fees);
    wallet.observe(0, record(FUNDS - 300 - most_fees, 2), 1_003);
    assert_eq!(ends(&wallet), (2, 0, 0));
    assert!(!wallet.may_send(0));
    assert_eq!(
        wallet.prepare(0, payment(1)).err(),
        Some(OrderError::BalanceNotCovered)
    );

    // The transfer of 100 is released: the overdraft alone is above the balance.
    wallet.observe_release(0, Nonce(0), released());
    wallet.observe(0, record(overdrawn_amount - 1, 2), 1_004);
    assert!(!wallet.may_send(0));
    // Promised amounts that equal the balance are within it.
    wallet.observe(0, record(overdrawn_amount, 2), 1_004);
    assert!(wallet.may_send(0));

    // The overdraft is dropped: nothing is promised.
    wallet.observe(0, record(overdrawn_amount - 1, 2), 1_005);
    wallet.observe_release(0, Nonce(1), dropped(DropReason::InsufficientFunds));
    assert_eq!(ends(&wallet), (0, 1, 1));
    assert!(wallet.may_send(0));
}

/// The block of the tests' release phases.
const END_BLOCK: BlockHash = BlockHash(Digest([0xe1; 32]));

/// The block of a release phase on another branch than [`END_BLOCK`]'s.
const OTHER_END_BLOCK: BlockHash = BlockHash(Digest([0xe2; 32]));

/// What the status index says of a transfer in `state`, with the release time of its request.
fn status_of(state: DelayedState) -> Option<DelayedStatus> {
    Some(DelayedStatus {
        state,
        release_time: 1_005,
    })
}

/// What the status index says of a transfer that waits until `release_time`.
fn waiting(release_time: u64) -> Option<DelayedStatus> {
    Some(DelayedStatus {
        state: DelayedState::Waiting,
        release_time,
    })
}

/// What the status index says of a transfer the release phase of [`END_BLOCK`] released.
fn released() -> Option<DelayedStatus> {
    status_of(DelayedState::Released {
        block_hash: END_BLOCK,
    })
}

/// A transfer the release phase of [`END_BLOCK`] dropped for `reason`.
fn dropped_state(reason: DropReason) -> DelayedState {
    DelayedState::Dropped {
        reason,
        block_hash: Some(END_BLOCK),
    }
}

/// What the status index says of a transfer the release phase of [`END_BLOCK`] dropped for
/// `reason`.
fn dropped(reason: DropReason) -> Option<DelayedStatus> {
    status_of(dropped_state(reason))
}

/// The most `order` from `account`, which has no guardian, can cost at its next nonce.
fn max_cost_of(wallet: &Wallet, account: usize, order: impl Into<Order>) -> u128 {
    let unsigned = wallet.prepare(account, order).unwrap();
    let definition = &wallet.accounts[account].account.declaration.definition;
    let max_gas = action_max_gas(
        &unsigned.body,
        num_required_signatures(Some(definition), None),
    );
    action_max_cost(&unsigned.body, max_gas).unwrap().0
}

/// A cancel at a price of 3 and a priority of 1.
const CANCEL: Order = Order::Cancel {
    price: Amount(3),
    priority: Amount(1),
};

/// An overdraft at a price of 3 and a priority of 1.
const OVERDRAW: Order = Order::Overdraw {
    price: Amount(3),
    priority: Amount(1),
};

/// The most `body`, of `account`, which has no guardian, can cost in fees: its most gas at
/// its price.
fn most_fees(wallet: &Wallet, account: usize, body: &ActionBody) -> u128 {
    let definition = &wallet.accounts[account].account.declaration.definition;
    let max_gas = action_max_gas(body, num_required_signatures(Some(definition), None));
    max_fee(max_gas, body.price).unwrap().0
}
