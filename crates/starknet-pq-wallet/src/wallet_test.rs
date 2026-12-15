use ledger_core::{
    AccountConfig, AccountDefinition, AccountDelays, AlertDelays, AlertLevel, BLOCK_GAS_LIMIT,
    DelayBounds, DelayParams, Digest, METADATA_BYTES, PendingNotDue, SignerKeyHashes, SignerSet,
    TipCaps, Transfer, WatchtowerWhitelist,
};
use starknet_pq_p2p::executor::Executor;
use starknet_pq_p2p::hash::BlockHash;
use starknet_pq_p2p::storage::{MemoryStorage, StateRow, Storage, WriteOp};
use starknet_pq_p2p::transfer_status::DropReason;
use starknet_pq_p2p::tx_execution::{ExecutionParams, SignerRole, TxFailure};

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

/// Start the fixture with the requested policies already in force.
fn configured_wallet(accounts: Vec<WalletAccount>, config: WalletConfig) -> Wallet {
    let mut wallet = Wallet::new(accounts, config);
    for entry in &mut wallet.accounts {
        entry.config_in_force = configured_in_force(entry.account.definition.clone());
    }
    wallet
}

/// The definition of a single-key account of key `seed`.
fn single_definition(seed: u8) -> AccountDefinition {
    AccountDefinition::single_key(key(seed).public_key().key_hash())
}

/// The account of key `seed` under its single-key definition.
fn account(seed: u8) -> WalletAccount {
    WalletAccount::new(key(seed), single_definition(seed)).expect("the definition lists the key")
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
        price: GasPrice(3),
        priority: GasPrice(1),
        metadata: None,
    }
}

#[test]
fn test_a_payment_carries_the_metadata_it_names_and_none_otherwise() {
    let mut wallet = configured_wallet(vec![account(1), account(2), account(3)], CONFIG);
    for account in 0..3 {
        wallet.observe(account, record(FUNDS, 0), 1_000);
    }
    // No metadata unless the payment names some.
    let without = wallet.send(0, payment(100), 1_000).unwrap();
    assert_eq!(body_of(&without).metadata, None);
    assert_eq!(body_of(&without).encoded_len(), 136);
    // The metadata the payment names is in the body the key signs, as it is.
    let metadata = Metadata(core::array::from_fn(|index| {
        0x40 + u8::try_from(index).unwrap()
    }));
    let with = wallet
        .send(
            1,
            Payment {
                metadata: Some(metadata),
                ..payment(100)
            },
            1_000,
        )
        .unwrap();
    assert_eq!(body_of(&with).metadata, Some(metadata));
    assert_eq!(body_of(&with).encoded_len(), 168);
    assert_eq!(
        with.verify_signatures(),
        Ok(SignerKeyHashes {
            owner: Some(key(2).public_key().key_hash()),
            custodian: None,
        })
    );
    // 32 zero bytes are metadata like any other, not none.
    let zeros = wallet
        .send(
            2,
            Payment {
                metadata: Some(Metadata([0; METADATA_BYTES])),
                ..payment(100)
            },
            1_000,
        )
        .unwrap();
    assert_eq!(
        body_of(&zeros).metadata,
        Some(Metadata([0; METADATA_BYTES]))
    );
    assert_eq!(body_of(&zeros).encoded_len(), 168);
}

#[test]
fn test_the_balance_of_a_payment_with_metadata_covers_the_gas_of_its_32_bytes() {
    let with_metadata = || Payment {
        metadata: Some(Metadata([0x5a; METADATA_BYTES])),
        ..payment(100)
    };
    let mut wallet = configured_wallet(vec![account(1)], CONFIG);
    wallet.observe(0, record(FUNDS, 0), 1_000);
    // The most the payment costs: its amount, and its gas at its price of 3. With no
    // metadata that is one signature, a body of 136 bytes, the payer's balance change, and a
    // row, a credit and a new record should the transfer wait; the metadata adds 32 bytes.
    let max_cost_without = 100 + 3 * (50_000 + 136 * 16 + 500 + 20_000 + 500 + 20_000);
    let max_cost_with = max_cost_without + 3 * 32 * 16;
    assert_eq!(max_cost_with, 281_164);
    // A balance that covers the payment with no metadata is short of the one with.
    wallet.observe(0, record(max_cost_without, 0), 1_000);
    assert!(wallet.prepare(0, payment(100)).is_ok());
    assert_eq!(
        wallet.prepare(0, with_metadata()).err(),
        Some(OrderError::BalanceNotCovered)
    );
    wallet.observe(0, record(max_cost_with - 1, 0), 1_000);
    assert_eq!(
        wallet.prepare(0, with_metadata()).err(),
        Some(OrderError::BalanceNotCovered)
    );
    wallet.observe(0, record(max_cost_with, 0), 1_000);
    assert_eq!(
        wallet.prepare(0, with_metadata()).unwrap().body.metadata,
        Some(Metadata([0x5a; METADATA_BYTES]))
    );
}

#[test]
fn an_account_is_a_key_and_a_definition_the_key_signs_for_alone() {
    let account = account(1);
    assert_eq!(account.key().public_key(), key(1).public_key());
    assert_eq!(account.definition(), &single_definition(1));
    // A definition that does not list the key.
    assert_eq!(
        WalletAccount::new(key(1), single_definition(2)).err(),
        Some(WalletAccountError::KeyNotInDefinition {
            key_hash: key(1).public_key().key_hash()
        })
    );
    // A definition that lists the key and asks for a second signature.
    let mut key_hashes = vec![
        key(1).public_key().key_hash(),
        key(2).public_key().key_hash(),
    ];
    key_hashes.sort();
    let two_of_two = AccountDefinition::new(
        key_hashes.clone(),
        2,
        AccountDelays::without_recovery(0).unwrap(),
        Vec::new(),
        None,
    )
    .expect("two sorted keys and a threshold of two");
    assert_eq!(
        WalletAccount::new(key(1), two_of_two).err(),
        Some(WalletAccountError::ThresholdAboveOne { threshold: 2 })
    );
    // One of two keys signs alone: the wallet can send from it.
    let one_of_two = AccountDefinition::new(
        key_hashes,
        1,
        AccountDelays::without_recovery(0).unwrap(),
        Vec::new(),
        None,
    )
    .expect("two sorted keys and a threshold of one");
    assert!(WalletAccount::new(key(1), one_of_two).is_ok());
    assert_eq!(
        WalletAccountError::ThresholdAboveOne { threshold: 2 }.to_string(),
        "the requested definition asks for 2 signatures, and the wallet signs with one key"
    );
}

/// The definition of the account of key `seed`, whose transfers wait 2
/// seconds and whose guardian is `guardian`.
fn guarded_definition(seed: u8, guardian: &WalletAccount) -> AccountDefinition {
    AccountDefinition::new(
        vec![key(seed).public_key().key_hash()],
        1,
        AccountDelays::without_recovery(2).unwrap(),
        Vec::new(),
        Some(guardian.address()),
    )
    .expect("one key at a threshold of one, a delay and a guardian")
}

#[test]
fn test_an_account_with_a_guardian_is_paid_from_only_with_its_guardian_s_key() {
    let guardian = account(1);
    let guardian_address = guardian.address();
    let guarded = guarded_definition(3, &guardian);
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
            given: other.address(),
        })
    );
    assert_eq!(
        WalletAccount::with_guardian(key(3), single_definition(3), &guardian).err(),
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
            "the requested definition names the guardian {guardian_address}, and the wallet \
             holds no key of it"
        )
    );

    // Its payment is signed by both: its key and the guardian's, over the body's hash.
    let account = WalletAccount::with_guardian(key(3), guarded.clone(), &guardian)
        .expect("the definition lists the key and names the guardian");
    assert!(account.transfers_wait());
    let mut wallet = configured_wallet(vec![account], CONFIG);
    wallet.observe(0, record(FUNDS, 0), 1_000);
    let tx = wallet.send(0, payment(100), 1_000).unwrap();
    assert_eq!(body_of(&tx).signer_set, SignerSet::Both);
    assert_eq!(body_of(&tx).sender, key(3).address());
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
    let guarded = guarded_definition(3, &guardian);
    let account = WalletAccount::with_guardian(key(3), guarded.clone(), &guardian)
        .expect("the definition lists the key and names the guardian");
    let mut wallet = configured_wallet(vec![account], CONFIG);
    wallet.observe(0, record(FUNDS, 0), 1_000);
    let unsigned = wallet.prepare(0, payment(100)).unwrap();
    let max_gas = action_max_gas(
        &unsigned.body,
        num_required_signatures(Some(&guarded), Some(guardian.definition())),
    );
    let max_cost = action_max_cost(&unsigned.body, max_gas).unwrap().0;
    // The owner's signature alone costs less: a balance that covers only that is short.
    let owner_alone = action_max_cost(
        &unsigned.body,
        action_max_gas(
            &unsigned.body,
            num_required_signatures(Some(&guarded), None),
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
fn test_setup_uses_the_initial_key_and_the_guardian_can_cosign_at_nonce_zero() {
    let guardian = account(1);
    let target = guarded_definition(3, &guardian);
    let guarded = WalletAccount::with_guardian(key(3), target.clone(), &guardian).unwrap();
    let mut wallet = Wallet::new(vec![guardian, guarded], CONFIG);
    wallet.observe(1, record(FUNDS, 0), 1_000);
    // Only setup may spend nonce zero when the requested policy differs.
    for order in [Order::Pay(payment(100)), CANCEL, OVERDRAW, RECOVER] {
        assert_eq!(wallet.send(1, order, 1_000), Err(OrderError::SetupRequired));
    }
    assert_eq!(wallet.stats().sent, 0);
    let setup = Order::Configure {
        price: GasPrice(3),
        priority: GasPrice(1),
    };
    let tx = wallet.send(1, setup.clone(), 1_000).unwrap();
    let body = body_of(&tx);
    assert_eq!(body.sender, key(3).address());
    assert_eq!(body.nonce, Nonce(0));
    assert_eq!(body.signer_set, SignerSet::Owner);
    assert_eq!(
        tx.verify_signatures().unwrap(),
        SignerKeyHashes {
            owner: Some(key_hash(3)),
            custodian: None
        }
    );
    let Action::ChangeDefinition(change) = &body.action else {
        panic!("expected setup")
    };
    assert_eq!(
        AccountDefinition::initial(body.sender)
            .with_change(change)
            .unwrap(),
        target
    );
    wallet.observe(1, record(FUNDS, 1), 1_001);
    wallet.observe_config(1, after_one_change(target, None));
    assert_eq!(
        wallet.prepare(1, setup).err(),
        Some(OrderError::AlreadyUsed)
    );
    assert!(wallet.may_send(1));
    assert_eq!(
        signers_of(&wallet, 1, payment(100)).custodian,
        Some(key_hash(1))
    );
    wallet.observe(1, record(FUNDS, 0), 1_002);
    wallet.observe_config(1, ConfigInForce::initial(wallet.address(1)));
    assert_eq!(wallet.due_rebroadcasts(2_000), vec![(1, tx)]);
    wallet.forget(1, Nonce(0));
    assert_eq!(
        wallet.prepare(1, payment(100)).err(),
        Some(OrderError::SetupRequired)
    );
}

#[test]
fn a_payment_is_signed_by_the_account_at_its_nonce() {
    let mut wallet = wallet();
    assert_eq!(wallet.num_accounts(), 2);
    // The initial key hash is the address.
    assert_eq!(wallet.address(0), key(1).address());
    wallet.observe(0, record(FUNDS, 7), 1_000);
    let tx = wallet.send(0, payment(100), 1_000).unwrap();
    assert_eq!(
        body_of(&tx),
        &ActionBody {
            version: TransactionVersion::V1,
            network: NETWORK,
            sender: key(1).address(),
            nonce: Nonce(7),
            price: GasPrice(3),
            priority: GasPrice(1),
            signer_set: SignerSet::Owner,
            action: Action::Transfers(payment(100).transfers),
            metadata: None,
        }
    );
    assert_eq!(
        tx.verify_signatures().map(|key_hashes| key_hashes.owner),
        Ok(Some(key(1).public_key().key_hash()))
    );
    assert_eq!(
        single_definition(1).key_hashes(),
        [key(1).public_key().key_hash()]
    );
    assert_eq!(wallet.record(0), &record(FUNDS, 7));
}

#[test]
fn test_an_accounts_first_payment_uses_nonce_zero() {
    let mut wallet = wallet();
    let first = wallet.send(0, payment(100), 1_000).unwrap();
    assert_eq!(body_of(&first).nonce, Nonce(0));
    // The signature is by the key the requested definition lists.
    assert_eq!(
        first.verify_signatures().map(|key_hashes| key_hashes.owner),
        Ok(Some(key(1).public_key().key_hash()))
    );
    // The next one, once the first is included, carries none.
    wallet.observe(0, record(FUNDS - 500, 1), 1_000);
    let second = wallet.send(0, payment(100), 1_010).unwrap();
    assert_eq!(body_of(&second).nonce, Nonce(1));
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
        price: GasPrice(3),
        priority: GasPrice(1),
        signer_set: SignerSet::Owner,
        action: Action::Transfers(payment(100).transfers),
        metadata: None,
    };
    // The wallet budgets for the recipient being a new record, under its one signature.
    let max_gas = action_max_gas(
        &draft,
        num_required_signatures(Some(&single_definition(1)), None),
    );
    let max_cost = 100 + 3 * u128::from(max_gas.0);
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
        signed
            .transaction
            .verify_signatures()
            .map(|key_hashes| key_hashes.owner),
        Ok(Some(key(1).public_key().key_hash()))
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
    let definition = AccountDefinition::new(
        vec![key(seed).public_key().key_hash()],
        1,
        AccountDelays::without_recovery(delay_seconds).unwrap(),
        vec![],
        None,
    )
    .unwrap();
    WalletAccount::new(key(seed), definition).expect("the definition lists the key")
}

/// A wallet of an account of key 1 whose transfers wait 2 seconds, then the single-key
/// account of key 2, each having paid once at nonce 0, its payment included. Returns the
/// wallet and the ID of the delayed transfer.
fn wallet_with_a_delayed_transfer() -> (Wallet, TxHash) {
    let delayed = delayed_account(1, 2);
    assert!(delayed.transfers_wait());
    assert!(!account(2).transfers_wait());
    let mut wallet = configured_wallet(vec![delayed, account(2)], CONFIG);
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
    let guarded = guarded_definition(3, &guardian);
    let account = WalletAccount::with_guardian(key(3), guarded.clone(), &guardian)
        .expect("the definition lists the key and names the guardian");
    let mut wallet = configured_wallet(vec![guardian, account], CONFIG);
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
        (key(3).address(), Nonce(4), GasPrice(3), GasPrice(1))
    );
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

    let mut first = Wallet::new(vec![self::account(5)], CONFIG);
    first.observe(0, record(FUNDS, 0), 1_000);
    let tx = first.send(0, CANCEL, 1_000).unwrap();
    assert_eq!(body_of(&tx).nonce, Nonce(0));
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

/// The shortest transfer delay of the tests' network ([`execution_params`]), in seconds: the
/// spacing after a change.
const MIN_TRANSFER_DELAY: u64 = 2;

/// A change signed by `signer_set` in a block stamped `requested_at`, pending at a tip before
/// it is due: `delay_seconds` later on the tests' time grid of 1 second, unless an alert holds
/// it longer.
fn pending(signer_set: SignerSet, requested_at: u64, delay_seconds: u64) -> PendingNotDue {
    PendingNotDue {
        signer_set,
        own_due_time: requested_at + delay_seconds,
        spacing_end: requested_at + MIN_TRANSFER_DELAY,
    }
}

/// The config in force the node shows for an account that requested no change: `definition`,
/// with nothing pending.
fn configured_in_force(definition: AccountDefinition) -> ConfigInForce {
    ConfigInForce {
        definition,
        cancel_count: 0,
        pending_change: None,
    }
}

/// The config in force the node shows for an account that requested one change: `definition`,
/// with `pending_change` while that change is not due.
fn after_one_change(
    definition: AccountDefinition,
    pending_change: Option<PendingNotDue>,
) -> ConfigInForce {
    ConfigInForce {
        definition,
        cancel_count: 1,
        pending_change,
    }
}

/// The requested definition of [`delayed_account`] of key 1 whose transfers and owner's changes
/// wait 2 seconds.
fn delayed_definition() -> AccountDefinition {
    delayed_account(1, 2).definition().clone()
}

#[test]
fn test_a_change_holds_its_account_while_the_node_shows_it_pending() {
    // Account 0's transfers and owner's changes wait 2 seconds.
    let mut wallet = configured_wallet(vec![delayed_account(1, 2), account(2)], CONFIG);
    wallet.observe(0, record(FUNDS, 3), 1_000);
    wallet.observe(1, record(FUNDS, 3), 1_000);
    wallet.send(0, CANCEL, 1_000).unwrap();
    assert_eq!(wallet.prepare(0, payment(1)).err(), Some(OrderError::Busy));

    // A block stamped 1_005 includes it: the node shows it pending, due at 1_007.
    let cancel_pending = after_one_change(
        delayed_definition(),
        Some(pending(SignerSet::Owner, 1_005, 2)),
    );
    wallet.observe(0, record(FUNDS - 10, 4), 1_005);
    wallet.observe_config(0, cancel_pending.clone());
    assert!(!wallet.may_send(0));
    for order in [Order::from(payment(1)), CANCEL, OVERDRAW] {
        assert_eq!(
            wallet.prepare(0, order).err(),
            Some(OrderError::ChangePending)
        );
    }
    assert!(wallet.is_idle(0), "nothing was recorded");
    // The other account is not held.
    assert!(wallet.may_send(1));
    assert!(wallet.prepare(1, payment(1)).is_ok());

    // Observed again later, the node still shows it pending: the wallet holds the account as
    // long as the node does, and keeps no deadline of its own.
    wallet.observe(0, record(FUNDS - 10, 4), 1_020);
    wallet.observe_config(0, cancel_pending);
    assert!(!wallet.may_send(0));

    // The node shows nothing pending: the account pays again.
    wallet.observe_config(0, after_one_change(delayed_definition(), None));
    assert!(wallet.may_send(0));
    assert!(wallet.prepare(0, payment(1)).is_ok());
    assert_eq!(
        OrderError::ChangePending.to_string(),
        "the account's config change is not due"
    );
}

#[test]
fn test_a_change_the_node_shows_due_when_first_seen_holds_its_account_not_at_all() {
    // The wallet first sees the cancel included at a tip where it is due already: nothing
    // holds the account, however late that is.
    let mut wallet = configured_wallet(vec![delayed_account(1, 2)], CONFIG);
    wallet.observe(0, record(FUNDS, 3), 1_000);
    wallet.send(0, CANCEL, 1_000).unwrap();
    wallet.observe(0, record(FUNDS - 10, 4), 1_060);
    wallet.observe_config(0, after_one_change(delayed_definition(), None));
    assert!(wallet.may_send(0));
    assert!(wallet.prepare(0, payment(1)).is_ok());
}

#[test]
fn test_a_pending_change_the_wallet_did_not_send_holds_its_account() {
    // The node shows a change of the recoverable account pending that the wallet did not
    // send: someone else signed it with the account's key.
    let mut wallet = recovery_wallet(CONFIG);
    let policy = recoverable_definition();
    wallet.observe_config(
        1,
        after_one_change(policy.clone(), Some(pending(SignerSet::Owner, 1_000, 2))),
    );
    assert_eq!(wallet.stats().sent, 0);
    assert!(!wallet.may_send(1));
    for order in [Order::from(payment(1)), CANCEL, OVERDRAW, RECOVER] {
        assert_eq!(
            wallet.prepare(1, order).err(),
            Some(OrderError::ChangePending)
        );
    }
    assert!(wallet.may_send(0), "the guardian is not held");

    // Due at the node's tip: nothing holds the account.
    wallet.observe_config(1, after_one_change(policy, None));
    assert!(wallet.may_send(1));
    assert!(wallet.prepare(1, payment(1)).is_ok());
}

#[test]
fn test_a_reorg_back_to_a_pending_change_holds_its_account_again() {
    let mut wallet = configured_wallet(vec![delayed_account(1, 2)], CONFIG);
    // The account's transactions before nonce 3 are not the wallet's.
    wallet.observe(0, record(FUNDS, 3), 1_000);
    wallet.observe_config(0, configured_in_force(delayed_definition()));
    wallet.send(0, CANCEL, 1_000).unwrap();
    let pending_from = |requested_at| {
        after_one_change(
            delayed_definition(),
            Some(pending(SignerSet::Owner, requested_at, 2)),
        )
    };
    wallet.observe(0, record(FUNDS - 10, 4), 1_005);
    wallet.observe_config(0, pending_from(1_005));
    assert!(!wallet.may_send(0));
    wallet.observe_config(0, after_one_change(delayed_definition(), None));
    assert!(wallet.may_send(0));

    // A reorg to a branch that holds the change's block too, whose tip is stamped before the
    // change is due: the account's nonce is the same, and the change holds it again.
    wallet.observe(0, record(FUNDS - 10, 4), 1_006);
    wallet.observe_config(0, pending_from(1_005));
    assert_eq!(
        wallet.prepare(0, payment(1)).err(),
        Some(OrderError::ChangePending)
    );

    // A reorg to a branch without the change's block: the account is back at nonce 3 under
    // its previous config, and the change is its live transaction again.
    wallet.observe(0, record(FUNDS, 3), 1_007);
    wallet.observe_config(0, configured_in_force(delayed_definition()));
    assert_eq!(wallet.prepare(0, payment(1)).err(), Some(OrderError::Busy));
    // A block of that branch stamped 1_010 includes it: it holds the account until the node
    // shows it due.
    wallet.observe(0, record(FUNDS - 10, 4), 1_010);
    wallet.observe_config(0, pending_from(1_010));
    assert_eq!(
        wallet.prepare(0, payment(1)).err(),
        Some(OrderError::ChangePending)
    );
    wallet.observe_config(0, after_one_change(delayed_definition(), None));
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
        (SignerSet::Owner, GasPrice(3), GasPrice(1))
    );
    let definition = &wallet.accounts[0].account.definition;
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

// Recovery.

/// The recovery delay of [`recovery_wallet`]'s account, in seconds: longer than its owner
/// delay of 2, so that a test tells the two apart.
const RECOVERY_DELAY: u64 = 5;

/// The seed of the key a recovery of the tests installs.
const RECOVERY_SEED: u8 = 7;

/// A recovery at a price of 3 and a priority of 1.
const RECOVER: Order = Order::Recover {
    price: GasPrice(3),
    priority: GasPrice(1),
};

fn key_hash(seed: u8) -> KeyHash {
    key(seed).public_key().key_hash()
}

/// The definition of the account of key 3 whose transfers and owner's changes wait 2 seconds
/// and whose guardian, account 1, alone recovers it after [`RECOVERY_DELAY`].
fn recoverable_definition() -> AccountDefinition {
    recoverable_definition_under(3, &account(1))
}

/// The definition of the account of key `seed`, whose transfers and
/// owner's changes wait 2 seconds and whose guardian, `guardian`, alone recovers it after
/// [`RECOVERY_DELAY`].
fn recoverable_definition_under(seed: u8, guardian: &WalletAccount) -> AccountDefinition {
    AccountDefinition::new(
        vec![key_hash(seed)],
        1,
        AccountDelays::new(2, 2, RecoveryDelay::After(RECOVERY_DELAY)).unwrap(),
        Vec::new(),
        Some(guardian.address()),
    )
    .expect("one key at a threshold of one, delays in order and a guardian")
}

/// The account of [`recoverable_definition`], under its guardian account 1.
fn recoverable_account() -> WalletAccount {
    WalletAccount::with_guardian(key(3), recoverable_definition(), &account(1))
        .expect("the definition lists the key and names the guardian")
}

/// A wallet under `config` of account 1, the guardian, at nonce 1, and the recoverable account
/// with the recovery key of [`RECOVERY_SEED`], at nonce 4, each with `FUNDS`.
fn recovery_wallet(config: WalletConfig) -> Wallet {
    let recoverable = recoverable_account()
        .with_recovery_key(key(RECOVERY_SEED))
        .expect("a guardian and a recovery delay");
    let mut wallet = configured_wallet(vec![account(1), recoverable], config);
    wallet.observe(0, record(FUNDS, 1), 1_000);
    wallet.observe(1, record(FUNDS, 4), 1_000);
    wallet
}

/// The change a recovery to the key of [`RECOVERY_SEED`] makes: that key alone, at a
/// threshold of 1.
fn recovery_change() -> DefinitionChange {
    recovery_change_to(RECOVERY_SEED)
}

/// The change a recovery to the key of `seed` makes: that key alone, at a threshold of 1.
fn recovery_change_to(seed: u8) -> DefinitionChange {
    DefinitionChange {
        key_hashes: Some(BoundedVec::new(vec![key_hash(seed)]).unwrap()),
        threshold: Some(1),
        ..DefinitionChange::default()
    }
}

/// The recoverable account's config in force once the recovery is in force.
fn recovered_definition() -> AccountDefinition {
    let policy = recoverable_definition();
    policy.with_change(&recovery_change()).unwrap()
}

/// The hashes of the keys that signed what `order` from `account` would be, verified.
fn signers_of(wallet: &Wallet, account: usize, order: impl Into<Order>) -> SignerKeyHashes {
    let signed = wallet.prepare(account, order).unwrap().sign().unwrap();
    signed.transaction.verify_signatures().unwrap()
}

#[test]
fn test_a_recovery_key_is_for_an_account_with_a_guardian_and_a_recovery_delay() {
    assert_eq!(
        account(3).with_recovery_key(key(RECOVERY_SEED)).err(),
        Some(WalletAccountError::RecoveryKeyWithoutGuardian)
    );
    let never =
        WalletAccount::with_guardian(key(3), guarded_definition(3, &account(1)), &account(1))
            .expect("the definition lists the key and names the guardian");
    assert!(never.recovery_key().is_none());
    assert_eq!(
        never.with_recovery_key(key(RECOVERY_SEED)).err(),
        Some(WalletAccountError::RecoveryOff)
    );
    let recoverable = recoverable_account()
        .with_recovery_key(key(RECOVERY_SEED))
        .unwrap();
    assert_eq!(
        recoverable.recovery_key().map(SigningKey::public_key),
        Some(key(RECOVERY_SEED).public_key())
    );
    assert_eq!(
        WalletAccountError::RecoveryKeyWithoutGuardian.to_string(),
        "the account has no guardian to sign a recovery"
    );
    assert_eq!(
        WalletAccountError::RecoveryOff.to_string(),
        "the requested definition has a recovery delay of never"
    );
}

#[test]
fn test_a_recovery_is_signed_by_the_guardian_alone_and_paid_at_its_threshold_alone() {
    let mut wallet = recovery_wallet(CONFIG);
    let unsigned = wallet.prepare(1, RECOVER).unwrap();
    let guardian = account(1);
    let max_cost = |owner_definition: Option<&AccountDefinition>| {
        let guardian_definition = Some(guardian.definition());
        let num_signatures = num_required_signatures(owner_definition, guardian_definition);
        let max_gas = action_max_gas(&unsigned.body, num_signatures);
        action_max_cost(&unsigned.body, max_gas).unwrap().0
    };
    let recovery_cost = max_cost(None);
    assert!(recovery_cost < max_cost(Some(&recoverable_definition())));
    wallet.observe(1, record(recovery_cost - 1, 4), 1_000);
    assert_eq!(
        wallet.send(1, RECOVER, 1_000),
        Err(OrderError::BalanceNotCovered)
    );
    wallet.observe(1, record(recovery_cost, 4), 1_000);

    let tx = wallet.send(1, RECOVER, 1_000).unwrap();
    assert_eq!(
        body_of(&tx),
        &ActionBody {
            version: TransactionVersion::V1,
            network: NETWORK,
            sender: key(3).address(),
            nonce: Nonce(4),
            price: GasPrice(3),
            priority: GasPrice(1),
            signer_set: SignerSet::Guardian,
            action: Action::ChangeDefinition(recovery_change()),
            metadata: None,
        }
    );
    assert_eq!(tx.account_authorization().signer_set(), SignerSet::Guardian);
    assert_eq!(
        tx.verify_signatures(),
        Ok(SignerKeyHashes {
            owner: None,
            custodian: Some(key_hash(1)),
        })
    );
    assert_eq!(wallet.send(1, RECOVER, 1_001), Err(OrderError::Busy));
}

#[test]
fn test_a_recovery_is_refused_without_its_key_or_a_guardian() {
    // An account with a guardian and no recovery key, and one with no guardian.
    let mut wallet = configured_wallet(vec![account(1), recoverable_account(), account(2)], CONFIG);
    for account in 0..3 {
        wallet.observe(account, record(FUNDS, 4), 1_000);
    }
    for account in [1, 2] {
        assert_eq!(
            wallet.send(account, RECOVER, 1_000),
            Err(OrderError::NoRecoveryKey)
        );
    }
    // With no stored config the account has its original key and no guardian.
    let mut wallet = recovery_wallet(CONFIG);
    wallet.observe_config(1, ConfigInForce::initial(wallet.address(1)));
    assert_eq!(wallet.send(1, RECOVER, 1_000), Err(OrderError::NoGuardian));
    assert!(wallet.is_idle(1));
    assert_eq!(wallet.stats().sent, 0);
    assert_eq!(
        OrderError::NoRecoveryKey.to_string(),
        "the wallet holds no recovery key"
    );
}

#[test]
fn test_a_recovery_holds_its_account_while_pending_then_its_key_signs_until_a_reorg() {
    // `keep_nonces` is 0: the wallet forgets the recovery as soon as it sees it included, and
    // the node's config holds the account all the same.
    let mut wallet = recovery_wallet(WalletConfig {
        keep_nonces: 0,
        ..CONFIG
    });
    wallet.send(1, RECOVER, 1_000).unwrap();
    // A block stamped 1_003 includes it: the node shows it pending, due a recovery delay
    // later, at 1_008, and not an owner delay later.
    let policy = recoverable_definition();
    let recovery_pending = after_one_change(
        policy.clone(),
        Some(pending(SignerSet::Guardian, 1_003, RECOVERY_DELAY)),
    );
    wallet.observe(1, record(FUNDS - 10, 5), 1_003);
    wallet.observe_config(1, recovery_pending.clone());
    assert!(!wallet.may_send(1));
    for order in [Order::from(payment(1)), CANCEL, OVERDRAW, RECOVER] {
        assert_eq!(
            wallet.prepare(1, order).err(),
            Some(OrderError::ChangePending)
        );
    }
    assert!(wallet.may_send(0), "the guardian is not held");

    // Due, and in force at the node's tip: the recovery key signs, the guardian co-signs.
    wallet.observe_config(1, after_one_change(recovered_definition(), None));
    assert!(wallet.may_send(1));
    assert_eq!(
        signers_of(&wallet, 1, payment(100)),
        SignerKeyHashes {
            owner: Some(key_hash(RECOVERY_SEED)),
            custodian: Some(key_hash(1)),
        }
    );
    assert_eq!(
        signers_of(&wallet, 1, CANCEL).owner,
        Some(key_hash(RECOVERY_SEED))
    );

    // A reorg to a branch that holds the recovery's block, whose tip is stamped before it is
    // due: it is pending again, and holds the account again.
    wallet.observe(1, record(FUNDS - 10, 5), 1_009);
    wallet.observe_config(1, recovery_pending);
    assert_eq!(
        wallet.prepare(1, payment(100)).err(),
        Some(OrderError::ChangePending)
    );

    // A reorg to a chain without the recovery's block: the account is back at nonce 4 under
    // its previous config, nothing holds it, and its original key signs again.
    wallet.observe(1, record(FUNDS, 4), 1_010);
    wallet.observe_config(1, configured_in_force(policy));
    assert!(wallet.may_send(1));
    assert_eq!(
        signers_of(&wallet, 1, payment(100)).owner,
        Some(key_hash(3))
    );
}

#[test]
fn test_only_a_recovery_is_sent_when_no_key_of_the_wallet_signs_alone_under_the_config_in_force() {
    let mut wallet = recovery_wallet(CONFIG);
    let policy = recoverable_definition();
    let mut both_keys = vec![key_hash(3), key_hash(RECOVERY_SEED)];
    both_keys.sort();
    // Another key, or both keys the wallet holds at a threshold of 2: each refused for its
    // own cause.
    let changes = [
        (vec![key_hash(8)], 1, OrderError::NoKeyInForce),
        (
            both_keys,
            2,
            OrderError::ThresholdInForceAboveOne { threshold: 2 },
        ),
    ];
    for (key_hashes, threshold, refusal) in changes {
        let change = DefinitionChange {
            key_hashes: Some(BoundedVec::new(key_hashes).unwrap()),
            threshold: Some(threshold),
            ..DefinitionChange::default()
        };
        let changed = policy.with_change(&change).unwrap();
        wallet.observe_config(1, after_one_change(changed, None));
        for order in [Order::from(payment(100)), CANCEL, OVERDRAW] {
            assert_eq!(wallet.prepare(1, order).err(), Some(refusal));
        }
        assert!(wallet.prepare(1, RECOVER).is_ok());
    }
    assert_eq!(wallet.stats().sent, 0);
    // With no row, the account signs under the initial key.
    wallet.observe_config(1, ConfigInForce::initial(wallet.address(1)));
    assert_eq!(signers_of(&wallet, 1, CANCEL).owner, Some(key_hash(3)));
    assert_eq!(
        OrderError::NoKeyInForce.to_string(),
        "the account's config in force lists no key the wallet holds"
    );
    assert_eq!(
        OrderError::ThresholdInForceAboveOne { threshold: 2 }.to_string(),
        "the account's config in force asks for 2 signatures, and the wallet signs with one key"
    );
}

/// Checks `transaction` against the state in `storage` as a node's admission does, at a tip
/// stamped `timestamp`, on the network of [`execution_params`].
fn node_check(
    storage: &MemoryStorage,
    timestamp: u64,
    transaction: &Transaction,
) -> Result<(), TxFailure> {
    let signers = transaction
        .verify_signatures()
        .expect("the wallet's signatures verify");
    Executor::new(8)
        .check_action_at_tip(
            storage,
            &execution_params(),
            timestamp,
            transaction.action_body(),
            starknet_pq_p2p::authorization_record::RecordSigners::of_signatures(signers)
                .as_signers()
                .expect("one key per signer"),
        )
        .map(|_| ())
}

/// The network the tests check the wallet's transactions on: a devnet's shortest transfer
/// delay of 2 seconds and time grid of 1 second.
fn execution_params() -> ExecutionParams {
    let tip_caps = TipCaps {
        max_config_change_tip: GasPrice(1_000),
        max_alert_tip: GasPrice(1_000),
    };
    ExecutionParams {
        network: NETWORK,
        delay_params: DelayParams::new(
            DelayBounds::new(MIN_TRANSFER_DELAY, 604_800, 31_536_000, 31_536_000, 1)
                .expect("bounds in order"),
            AlertDelays::new(&[4, 6, 8]).expect("rising steps"),
            WatchtowerWhitelist::EMPTY,
            tip_caps,
            BLOCK_GAS_LIMIT,
        )
        .expect("a full block covers the heaviest delayed transfer"),
    }
}

#[test]
fn test_the_node_takes_the_recovery_and_once_it_is_due_the_recovery_key_s_payment() {
    let mut wallet = recovery_wallet(CONFIG);
    let policy = recoverable_definition();
    let put = |address, nonce, config| {
        vec![
            WriteOp::PutStateRow(StateRow::Account(address, record(FUNDS, nonce))),
            WriteOp::PutStateRow(StateRow::AccountConfig(address, Some(config))),
        ]
    };
    let guardian_config = AccountConfig::new(account(1).definition().clone());
    let mut storage = MemoryStorage::new();
    storage.write(put(wallet.address(0), 1, guardian_config));
    storage.write(put(
        wallet.address(1),
        4,
        AccountConfig::new(policy.clone()),
    ));
    let recovery = wallet.send(1, RECOVER, 1_000).unwrap();
    assert_eq!(node_check(&storage, 1_000, &recovery), Ok(()));

    // Its block, stamped 1_000, writes the account's row as execution does: due at 1_005.
    let params = execution_params().delay_params;
    let row = AccountConfig::new(policy.clone())
        .in_force(1_000, &params, |_| AccountRecord::default())
        .unwrap()
        .with_change_requested(recovery_change(), SignerSet::Guardian, 1_000)
        .unwrap();
    storage.write(put(wallet.address(1), 5, row.clone()));
    let in_force_at = |timestamp| {
        let in_force = row.in_force(timestamp, &params, |_| AccountRecord::default());
        in_force.unwrap()
    };
    assert_eq!(
        in_force_at(1_004),
        after_one_change(
            policy.clone(),
            Some(pending(SignerSet::Guardian, 1_000, RECOVERY_DELAY))
        )
    );
    assert_eq!(
        in_force_at(1_005),
        after_one_change(recovered_definition(), None)
    );

    // A second before it is due, the node's config holds the account: the wallet sends
    // nothing, and the node refuses the account's transfers then, signed by the original key
    // under the config in force.
    wallet.observe(1, record(FUNDS, 5), 1_000);
    wallet.observe_config(1, in_force_at(1_004));
    assert_eq!(
        wallet.prepare(1, payment(100)).err(),
        Some(OrderError::ChangePending)
    );
    let mut stale = recovery_wallet(CONFIG);
    stale.observe(1, record(FUNDS, 5), 1_000);
    let original_key_payment = stale.send(1, payment(100), 1_000).unwrap();
    assert_eq!(
        node_check(&storage, 1_004, &original_key_payment),
        Err(TxFailure::TransferBlockedByPendingChange)
    );

    // Due: the wallet's payment, signed by the recovery key, is one the node takes, and one
    // it refused a second earlier. The original key's is refused once the recovery is due.
    wallet.observe_config(1, in_force_at(1_005));
    let recovery_key_payment = wallet.send(1, payment(100), 1_005).unwrap();
    assert_eq!(node_check(&storage, 1_005, &recovery_key_payment), Ok(()));
    let not_a_key = |seed| TxFailure::NotAKey {
        role: SignerRole::Owner,
        key_hash: key_hash(seed),
    };
    assert_eq!(
        node_check(&storage, 1_004, &recovery_key_payment),
        Err(not_a_key(RECOVERY_SEED))
    );
    assert_eq!(
        node_check(&storage, 1_005, &original_key_payment),
        Err(not_a_key(3))
    );
}

#[test]
fn test_an_alert_that_holds_a_change_past_its_own_due_time_holds_the_account() {
    // Account 0, of key 1, names the watchtower of key 6, and its owner's changes wait 2
    // seconds. Its cancel, in a block stamped 1_000, is due at 1_002 unless an alert holds it.
    let watchtower = key(6).address();
    let definition = AccountDefinition::new(
        vec![key_hash(1)],
        1,
        AccountDelays::without_recovery(2).unwrap(),
        vec![watchtower],
        None,
    )
    .expect("one key at a threshold of one, a delay and a watchtower");
    let mut wallet = configured_wallet(
        vec![WalletAccount::new(key(1), definition.clone()).expect("the definition lists the key")],
        CONFIG,
    );
    let address = wallet.address(0);
    let params = execution_params().delay_params;
    let row = AccountConfig::new(definition.clone())
        .in_force(1_000, &params, |_| AccountRecord::default())
        .unwrap()
        .with_change_requested(DefinitionChange::default(), SignerSet::Owner, 1_000)
        .unwrap();
    // The watchtower raised a low alert, of a 4-second step, at 1_001: before the cancel's own
    // due time, so it holds the cancel until it expires at 1_005.
    let alert = AccountRecord {
        alert_level: AlertLevel::Low,
        alert_raised_at: 1_001,
        ..AccountRecord::default()
    };
    let in_force_at = |timestamp| row.in_force(timestamp, &params, |_| alert.clone()).unwrap();
    let mut storage = MemoryStorage::new();
    storage.write(vec![
        WriteOp::PutStateRow(StateRow::Account(address, record(FUNDS, 5))),
        WriteOp::PutStateRow(StateRow::AccountConfig(address, Some(row.clone()))),
        WriteOp::PutStateRow(StateRow::Account(watchtower, alert.clone())),
    ]);
    wallet.observe(0, record(FUNDS, 5), 1_000);

    // At 1_004, past the cancel's own due time, the node still shows it pending: the wallet
    // sends nothing, and the node would refuse the account's payment then.
    assert_eq!(
        in_force_at(1_004),
        after_one_change(
            definition.clone(),
            Some(pending(SignerSet::Owner, 1_000, 2))
        )
    );
    wallet.observe_config(0, in_force_at(1_004));
    assert_eq!(
        wallet.prepare(0, payment(100)).err(),
        Some(OrderError::ChangePending)
    );

    // At 1_005 the alert expired: the node shows nothing pending, and takes the payment the
    // wallet then signs, which it refuses a second earlier.
    assert_eq!(in_force_at(1_005), after_one_change(definition, None));
    wallet.observe_config(0, in_force_at(1_005));
    let payment = wallet.send(0, payment(100), 1_005).unwrap();
    assert_eq!(node_check(&storage, 1_005, &payment), Ok(()));
    assert_eq!(
        node_check(&storage, 1_004, &payment),
        Err(TxFailure::TransferBlockedByPendingChange)
    );
}

// The guardian and the recovery follow the config in force.

/// The seed of the key a recovery of the guardian installs, in the tests whose guardian is
/// recoverable too.
const GUARDIAN_RECOVERY_SEED: u8 = 8;

/// The definition of the guardian of [`wallet_with_a_recoverable_guardian`]: the account of
/// key 1 whose guardian, account 5, alone recovers it.
fn recoverable_guardian_definition() -> AccountDefinition {
    recoverable_definition_under(1, &account(5))
}

/// A wallet of account 5; the account of [`recoverable_guardian_definition`], whose recovery
/// key is that of [`GUARDIAN_RECOVERY_SEED`]; and the account of key 3 that it guards, whose
/// recovery key is that of [`RECOVERY_SEED`]: at nonces 1, 1 and 4, each with `FUNDS`.
fn wallet_with_a_recoverable_guardian() -> Wallet {
    let guardian_of_guardian = account(5);
    let guardian = WalletAccount::with_guardian(
        key(1),
        recoverable_guardian_definition(),
        &guardian_of_guardian,
    )
    .and_then(|guardian| guardian.with_recovery_key(key(GUARDIAN_RECOVERY_SEED)))
    .expect("the definition lists the key, names the guardian and has a recovery delay");
    let guarded = WalletAccount::with_guardian(
        key(3),
        recoverable_definition_under(3, &guardian),
        &guardian,
    )
    .and_then(|guarded| guarded.with_recovery_key(key(RECOVERY_SEED)))
    .expect("the definition lists the key, names the guardian and has a recovery delay");
    let mut wallet = configured_wallet(vec![guardian_of_guardian, guardian, guarded], CONFIG);
    for (account, nonce) in [(0, 1), (1, 1), (2, 4)] {
        wallet.observe(account, record(FUNDS, nonce), 1_000);
    }
    wallet
}

/// The rows of the account at `address` at `nonce` with `FUNDS`, under `config`.
fn account_rows(address: Address, nonce: u64, config: AccountConfig) -> Vec<WriteOp> {
    vec![
        WriteOp::PutStateRow(StateRow::Account(address, record(FUNDS, nonce))),
        WriteOp::PutStateRow(StateRow::AccountConfig(address, Some(config))),
    ]
}

/// The recoverable account's config in force once an owner's `change` of it is in force.
fn recoverable_changed(change: &DefinitionChange) -> ConfigInForce {
    let policy = recoverable_definition();
    after_one_change(policy.with_change(change).unwrap(), None)
}

#[test]
fn test_a_guardian_of_the_wallet_co_signs_and_recovers_with_the_key_its_config_in_force_lists() {
    let mut wallet = wallet_with_a_recoverable_guardian();
    // Before the guardian's own recovery, its original key co-signs.
    assert_eq!(
        signers_of(&wallet, 2, payment(100)).custodian,
        Some(key_hash(1))
    );

    // The guardian's own recovery is in force at the node's tip: its recovery key co-signs
    // the account's payment and signs the account's recovery.
    let guardian_recovered = recoverable_guardian_definition()
        .with_change(&recovery_change_to(GUARDIAN_RECOVERY_SEED))
        .unwrap();
    wallet.observe_config(1, after_one_change(guardian_recovered.clone(), None));
    assert_eq!(
        signers_of(&wallet, 2, payment(100)),
        SignerKeyHashes {
            owner: Some(key_hash(3)),
            custodian: Some(key_hash(GUARDIAN_RECOVERY_SEED)),
        }
    );
    assert_eq!(
        signers_of(&wallet, 2, RECOVER),
        SignerKeyHashes {
            owner: None,
            custodian: Some(key_hash(GUARDIAN_RECOVERY_SEED)),
        }
    );
    // The gas counts the guardian's config in force: the balance must cover exactly the most
    // the payment can cost under it.
    let unsigned = wallet.prepare(2, payment(100)).unwrap();
    let guarded_in_force = wallet.accounts[2].account.definition.clone();
    let max_gas = action_max_gas(
        &unsigned.body,
        num_required_signatures(Some(&guarded_in_force), Some(&guardian_recovered)),
    );
    let max_cost = action_max_cost(&unsigned.body, max_gas).unwrap().0;
    wallet.observe(2, record(max_cost - 1, 4), 1_000);
    assert_eq!(
        wallet.prepare(2, payment(100)).err(),
        Some(OrderError::BalanceNotCovered)
    );
    wallet.observe(2, record(max_cost, 4), 1_000);
    assert!(wallet.prepare(2, payment(100)).is_ok());

    // The node takes the payment its recovery key co-signs, and refuses the one a wallet
    // that did not observe the guardian's recovery co-signs with the original key.
    let mut storage = MemoryStorage::new();
    let guardian_of_guardian = account(5).definition().clone();
    storage.write(account_rows(
        wallet.address(0),
        1,
        AccountConfig::new(guardian_of_guardian),
    ));
    storage.write(account_rows(
        wallet.address(1),
        1,
        AccountConfig::new(guardian_recovered),
    ));
    storage.write(account_rows(
        wallet.address(2),
        4,
        AccountConfig::new(guarded_in_force),
    ));
    wallet.observe(2, record(FUNDS, 4), 1_000);
    let co_signed = wallet.prepare(2, payment(100)).unwrap().sign().unwrap();
    assert_eq!(node_check(&storage, 1_000, &co_signed.transaction), Ok(()));
    let stale = wallet_with_a_recoverable_guardian();
    let stale_payment = stale.prepare(2, payment(100)).unwrap().sign().unwrap();
    assert_eq!(
        node_check(&storage, 1_000, &stale_payment.transaction),
        Err(TxFailure::NotAKey {
            role: SignerRole::Custodian,
            key_hash: key_hash(1),
        })
    );

    // The guardian's config in force lists no key the wallet holds for it, or asks for two
    // signatures: the wallet sends nothing its guardian signs, refused for that cause, and
    // records nothing. The owner alone still signs a cancel.
    let mut both_keys = vec![key_hash(1), key_hash(GUARDIAN_RECOVERY_SEED)];
    both_keys.sort();
    let changes = [
        (vec![key_hash(9)], 1, OrderError::NoGuardianKeyInForce),
        (
            both_keys,
            2,
            OrderError::GuardianThresholdInForceAboveOne { threshold: 2 },
        ),
    ];
    for (key_hashes, threshold, refusal) in changes {
        let change = DefinitionChange {
            key_hashes: Some(BoundedVec::new(key_hashes).unwrap()),
            threshold: Some(threshold),
            ..DefinitionChange::default()
        };
        let guardian_changed = recoverable_guardian_definition()
            .with_change(&change)
            .unwrap();
        wallet.observe_config(1, after_one_change(guardian_changed, None));
        for order in [Order::from(payment(100)), OVERDRAW, RECOVER] {
            assert_eq!(wallet.prepare(2, order).err(), Some(refusal));
        }
        assert_eq!(wallet.send(2, payment(100), 1_000), Err(refusal));
        assert_eq!(signers_of(&wallet, 2, CANCEL).owner, Some(key_hash(3)));
    }
    assert_eq!(wallet.stats().sent, 0);
    assert!(wallet.is_idle(2));
    assert_eq!(
        OrderError::NoGuardianKeyInForce.to_string(),
        "the guardian's config in force lists no key the wallet holds"
    );
    assert_eq!(
        OrderError::GuardianThresholdInForceAboveOne { threshold: 2 }.to_string(),
        "the guardian's config in force asks for 2 signatures, and the wallet signs with one key"
    );
}

#[test]
fn test_a_recovery_under_a_config_in_force_with_a_recovery_delay_of_never_is_refused() {
    let mut wallet = recovery_wallet(CONFIG);
    let never = recoverable_changed(&DefinitionChange {
        recovery_delay: Some(RecoveryDelay::Never),
        ..DefinitionChange::default()
    });
    wallet.observe_config(1, never.clone());
    assert_eq!(wallet.send(1, RECOVER, 1_000), Err(OrderError::RecoveryOff));
    assert!(wallet.is_idle(1));
    assert_eq!(wallet.stats().sent, 0);
    // The guardian is still named, and still co-signs the account's payments.
    assert_eq!(
        signers_of(&wallet, 1, payment(100)).custodian,
        Some(key_hash(1))
    );

    // The node refuses the recovery a wallet that did not observe the change signs.
    let mut storage = MemoryStorage::new();
    let guardian = account(1).definition().clone();
    storage.write(account_rows(
        wallet.address(0),
        1,
        AccountConfig::new(guardian),
    ));
    storage.write(account_rows(
        wallet.address(1),
        4,
        AccountConfig::new(never.definition),
    ));
    let stale_recovery = recovery_wallet(CONFIG).send(1, RECOVER, 1_000).unwrap();
    assert_eq!(
        node_check(&storage, 1_000, &stale_recovery),
        Err(TxFailure::RecoveryOff)
    );
    assert_eq!(
        OrderError::RecoveryOff.to_string(),
        "the account's config in force has a recovery delay of never"
    );
}

#[test]
fn test_a_config_in_force_naming_no_guardian_has_payments_signed_by_the_owner_alone() {
    let mut wallet = recovery_wallet(CONFIG);
    let unguarded = recoverable_changed(&DefinitionChange {
        recovery_delay: Some(RecoveryDelay::Never),
        guardian: Some(None),
        ..DefinitionChange::default()
    });
    wallet.observe_config(1, unguarded.clone());
    // The former guardian's nonce does not affect the account.
    wallet.observe(0, record(FUNDS, 0), 1_000);
    assert!(wallet.may_send(1));
    let owner_alone = wallet.prepare(1, payment(100)).unwrap().sign().unwrap();
    assert_eq!(
        body_of(&owner_alone.transaction).signer_set,
        SignerSet::Owner
    );
    assert_eq!(
        owner_alone.transaction.verify_signatures(),
        Ok(SignerKeyHashes {
            owner: Some(key_hash(3)),
            custodian: None,
        })
    );
    // A recovery has no signer.
    assert_eq!(wallet.send(1, RECOVER, 1_000), Err(OrderError::NoGuardian));
    assert_eq!(wallet.stats().sent, 0);
    // The gas counts the owner's signature alone.
    let unsigned = wallet.prepare(1, payment(100)).unwrap();
    let max_gas = action_max_gas(
        &unsigned.body,
        num_required_signatures(Some(&unguarded.definition), None),
    );
    let max_cost = action_max_cost(&unsigned.body, max_gas).unwrap().0;
    wallet.observe(1, record(max_cost - 1, 4), 1_000);
    assert_eq!(
        wallet.prepare(1, payment(100)).err(),
        Some(OrderError::BalanceNotCovered)
    );
    wallet.observe(1, record(max_cost, 4), 1_000);
    assert!(wallet.prepare(1, payment(100)).is_ok());

    // The node takes the payment the owner signs alone, and refuses the one a wallet that did
    // not observe the change signs by both.
    let mut storage = MemoryStorage::new();
    storage.write(account_rows(
        wallet.address(1),
        4,
        AccountConfig::new(unguarded.definition),
    ));
    assert_eq!(
        node_check(&storage, 1_000, &owner_alone.transaction),
        Ok(())
    );
    let stale = recovery_wallet(CONFIG);
    let by_both = stale.prepare(1, payment(100)).unwrap().sign().unwrap();
    assert_eq!(
        node_check(&storage, 1_000, &by_both.transaction),
        Err(TxFailure::SignerSetNotAllowed {
            signer_set: SignerSet::Both,
        })
    );
    assert_eq!(
        OrderError::NoGuardian.to_string(),
        "the account's config in force names no guardian to sign a recovery"
    );
}

#[test]
fn test_a_config_in_force_naming_a_guardian_the_wallet_does_not_hold_refuses_what_it_signs() {
    let other = key(9).address();
    let named_other = DefinitionChange {
        guardian: Some(Some(other)),
        ..DefinitionChange::default()
    };
    let mut wallet = recovery_wallet(CONFIG);
    wallet.observe_config(1, recoverable_changed(&named_other));
    for order in [Order::from(payment(100)), OVERDRAW, RECOVER] {
        assert_eq!(
            wallet.prepare(1, order).err(),
            Some(OrderError::GuardianNotHeld { named: other })
        );
    }
    assert_eq!(
        wallet.send(1, payment(100), 1_000),
        Err(OrderError::GuardianNotHeld { named: other })
    );
    assert!(wallet.is_idle(1));
    assert_eq!(wallet.stats().sent, 0);
    // The owner alone signs a cancel.
    assert_eq!(
        signers_of(&wallet, 1, CANCEL),
        SignerKeyHashes {
            owner: Some(key_hash(3)),
            custodian: None,
        }
    );

    // An account the wallet holds no guardian of, whose config in force names one.
    let mut unguarded = configured_wallet(vec![account(2)], CONFIG);
    unguarded.observe(0, record(FUNDS, 4), 1_000);
    let guarded = single_definition(2).with_change(&named_other).unwrap();
    unguarded.observe_config(0, after_one_change(guarded, None));
    assert_eq!(
        unguarded.prepare(0, payment(100)).err(),
        Some(OrderError::GuardianNotHeld { named: other })
    );
    assert_eq!(
        OrderError::GuardianNotHeld { named: other }.to_string(),
        format!(
            "the account's config in force names the guardian {other}, and the wallet holds no \
             key of it"
        )
    );
}

#[test]
fn test_a_config_in_force_naming_another_account_of_the_wallet_has_that_account_sign() {
    // Account 5 of the wallet is not the guardian the recoverable account was given.
    let recoverable = recoverable_account()
        .with_recovery_key(key(RECOVERY_SEED))
        .expect("a guardian and a recovery delay");
    let mut wallet = configured_wallet(vec![account(1), recoverable, account(5)], CONFIG);
    wallet.observe(0, record(FUNDS, 1), 1_000);
    wallet.observe(1, record(FUNDS, 4), 1_000);
    wallet.observe(2, record(FUNDS, 0), 1_000);
    let named_account_5 = recoverable_changed(&DefinitionChange {
        guardian: Some(Some(wallet.address(2))),
        ..DefinitionChange::default()
    });
    wallet.observe_config(1, named_account_5);
    // The new guardian signs under its initial config even at nonce zero.
    assert!(wallet.may_send(1));
    // Its key co-signs the payment and signs the recovery, not the given guardian's.
    assert_eq!(
        signers_of(&wallet, 1, payment(100)),
        SignerKeyHashes {
            owner: Some(key_hash(3)),
            custodian: Some(key_hash(5)),
        }
    );
    assert_eq!(
        signers_of(&wallet, 1, RECOVER),
        SignerKeyHashes {
            owner: None,
            custodian: Some(key_hash(5)),
        }
    );
    // Its own config in force lists another key: the order is refused for that cause.
    let rekeyed = single_definition(5)
        .with_change(&recovery_change_to(9))
        .unwrap();
    wallet.observe_config(2, after_one_change(rekeyed, None));
    assert_eq!(
        wallet.prepare(1, payment(100)).err(),
        Some(OrderError::NoGuardianKeyInForce)
    );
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
    let definition = &wallet.accounts[account].account.definition;
    let max_gas = action_max_gas(
        &unsigned.body,
        num_required_signatures(Some(definition), None),
    );
    action_max_cost(&unsigned.body, max_gas).unwrap().0
}

/// A cancel at a price of 3 and a priority of 1.
const CANCEL: Order = Order::Cancel {
    price: GasPrice(3),
    priority: GasPrice(1),
};

/// An overdraft at a price of 3 and a priority of 1.
const OVERDRAW: Order = Order::Overdraw {
    price: GasPrice(3),
    priority: GasPrice(1),
};

/// The most `body`, of `account`, which has no guardian, can cost in fees: its most gas at
/// its price.
fn most_fees(wallet: &Wallet, account: usize, body: &ActionBody) -> u128 {
    let definition = &wallet.accounts[account].account.definition;
    let max_gas = action_max_gas(body, num_required_signatures(Some(definition), None));
    max_fee(max_gas, body.price).unwrap().0
}
