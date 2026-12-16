use ledger_core::{AccountRecord, BoundedVec, ConfigInForce, DefinitionChange, SignerKeyHashes};
use starknet_pq_p2p::scheme_set::SchemeSet;
use starknet_pq_p2p::transaction::SignatureScheme;

/// The gas of a fabricated payment signed by the owner alone: one signature verification, the
/// fee's balance change and the transfer's, and a body of 133 bytes at 16 gas a byte.
const PINNED_GAS: u64 = 50_000 + 2 * 500 + 133 * 16;

use starknet_pq_wallet::wallet::{Wallet, WalletConfig};

use super::*;
use crate::chain_params::{ChainParams, FUNDED_BALANCE};

fn accounts() -> Arc<FundedAccounts> {
    Arc::new(FundedAccounts::new(&ChainParams {
        network: NetworkId(7),
        difficulty: 2,
        schemes: SchemeSet::single(SignatureScheme::SlhBlake2s128s),
        num_funded_accounts: 32,
        block_interval_secs: 10,
        difficulty_period_blocks: None,
    }))
}

#[test]
fn the_same_seed_account_and_nonce_give_the_same_payment() {
    let accounts = accounts();
    let first = FakePayments::new(Arc::clone(&accounts), 0..accounts.len(), 2026);
    let same = FakePayments::new(Arc::clone(&accounts), 0..accounts.len(), 2026);
    let other = FakePayments::new(Arc::clone(&accounts), 0..accounts.len(), 2027);
    let payment = first.payment(3, 0);
    assert_eq!(same.payment(3, 0), payment);
    assert_ne!(other.payment(3, 0), payment);
    assert_ne!(first.payment(3, 1), payment);
    assert_ne!(first.payment(4, 0), payment);
}

#[test]
fn payments_are_within_the_fake_limits_and_go_to_another_funded_account() {
    let accounts = accounts();
    let payments = FakePayments::new(Arc::clone(&accounts), 0..accounts.len(), 1);
    for account in 0..accounts.len() {
        for nonce in 0..4 {
            let payment = payments.payment(account, nonce);
            assert!((1..=u128::from(MAX_FAKE_PRIORITY)).contains(&payment.priority.0));
            // The price leaves room for the whole priority at the highest base price.
            assert_eq!(payment.price.0, FAKE_MAX_BASE_PRICE.0 + payment.priority.0);
            assert_eq!(payment.transfers.len(), 1);
            let transfer = payment.transfers.as_slice()[0];
            assert!((1..=u128::from(MAX_FAKE_AMOUNT)).contains(&*transfer.amount));
            assert_ne!(
                transfer.recipient,
                accounts.address(account),
                "never to itself"
            );
            assert!((0..accounts.len()).any(|index| accounts.address(index) == transfer.recipient));
        }
    }
}

#[test]
fn every_payment_has_the_fake_payment_gas() {
    assert_eq!(fake_payment_gas(), GasAmount(PINNED_GAS));
    let accounts = accounts();
    let payments = FakePayments::new(Arc::clone(&accounts), 0..accounts.len(), 5);
    let body_of = |account: usize, nonce: u64| {
        let payment = payments.payment(account, nonce);
        ActionBody {
            version: TransactionVersion::V1,
            network: NetworkId(7),
            sender: accounts.address(account),
            nonce: Nonce(nonce),
            price: payment.price,
            priority: payment.priority,
            signer_set: SignerSet::Owner,
            action: Action::Transfers(payment.transfers),
            metadata: None,
        }
    };
    for account in 0..accounts.len() {
        for nonce in [0, 1, 2, 1_000_000] {
            assert_eq!(
                action_least_gas(&body_of(account, nonce)),
                fake_payment_gas()
            );
        }
    }
}

#[test]
fn splitmix_matches_the_reference_sequence() {
    // The first outputs of SplitMix64 from seed 0, as in the reference implementation.
    let mut generator = SplitMix64(0);
    assert_eq!(generator.next_u64(), 0xE220_A839_7B1D_CDAF);
    assert_eq!(generator.next_u64(), 0x6E78_9E6A_A1B9_65F4);
    assert_eq!(generator.next_u64(), 0x06C4_5D18_8009_454F);
}

#[test]
fn in_range_stays_within_bounds() {
    let mut generator = SplitMix64(7);
    for _ in 0..10_000 {
        assert!((3..=5).contains(&generator.in_range(3, 5)));
    }
    assert_eq!(generator.in_range(4, 4), 4);
}

#[test]
fn payments_stay_between_the_paying_accounts() {
    let accounts = accounts();
    let num_paying_accounts = 5;
    let payments = FakePayments::new(Arc::clone(&accounts), 0..num_paying_accounts, 9);
    let paying: Vec<Address> = (0..num_paying_accounts)
        .map(|index| accounts.address(index))
        .collect();
    let mut recipients_seen = vec![false; num_paying_accounts];
    for account in 0..num_paying_accounts {
        for nonce in 0..64 {
            let recipient = payments.payment(account, nonce).transfers.as_slice()[0].recipient;
            assert_ne!(recipient, paying[account], "never to itself");
            let index = paying
                .iter()
                .position(|address| *address == recipient)
                .expect("the recipient is one of the paying accounts");
            recipients_seen[index] = true;
        }
    }
    // Every paying account is paid by some payment, so none is left out by the limit.
    assert_eq!(recipients_seen, vec![true; num_paying_accounts]);
}

#[test]
fn test_an_account_with_a_long_delay_cancels_a_payment_and_overdraws_another() {
    let mut payments = FakePayments::new(accounts(), 0..8, 3);
    for account in 0..8 {
        let payment = payments.payment(account, 0);
        let expected = if account % 2 == 1 {
            Order::Configure {
                price: payment.price,
                priority: payment.priority,
            }
        } else {
            Order::Pay(payment)
        };
        assert_eq!(payments.next_order(account, 0), expected);
        assert!(!payments.is_urgent(account, 0));
    }
    for (phase, nonce) in (1..=8).enumerate() {
        // Accounts 3 and 7 wait long: a payment, a cancel, a payment of the overdrawn amount
        // and an overdraft, the last three at the price and priority of the payment at their
        // nonce. The cancel and the overdraft go ahead of the other accounts' turns.
        for account in [3, 7] {
            let payment = payments.payment(account, nonce);
            let (price, priority) = (payment.price, payment.priority);
            let expected = match phase % 4 {
                0 => Order::Pay(payment),
                1 => Order::Cancel { price, priority },
                2 => Order::Pay(Payment {
                    transfers: Transfers::new(vec![Transfer {
                        recipient: payment.transfers.as_slice()[0].recipient,
                        amount: Amount(OVERDRAWN_AMOUNT),
                    }])
                    .unwrap(),
                    ..payment
                }),
                _ => Order::Overdraw { price, priority },
            };
            assert_eq!(payments.next_order(account, nonce), expected);
            assert_eq!(payments.is_urgent(account, nonce), nonce % 2 == 0);
        }
        // The others pay at every nonce, in turn, but account 5 at its recovery's.
        for account in [0, 1, 2, 4, 6] {
            assert_eq!(
                payments.next_order(account, nonce),
                Order::Pay(payments.payment(account, nonce))
            );
            assert!(!payments.is_urgent(account, nonce));
        }
    }
}

#[test]
fn test_account_5_recovers_after_setup_and_then_pays() {
    let mut payments = FakePayments::new(accounts(), 0..8, 3);
    for nonce in 1..=8 {
        // The recovery takes the price and the priority of the payment at its nonce, and waits
        // its turn like a payment.
        let payment = payments.payment(5, nonce);
        let (price, priority) = (payment.price, payment.priority);
        let expected = if nonce == 1 {
            Order::Recover { price, priority }
        } else {
            Order::Pay(payment)
        };
        assert_eq!(payments.next_order(5, nonce), expected);
        assert!(!payments.is_urgent(5, nonce));
    }
}

#[test]
fn test_the_wallet_has_account_0_alone_recover_account_5_then_pays_with_its_recovery_key() {
    let accounts = accounts();
    let payments = FakePayments::new(Arc::clone(&accounts), 0..accounts.len(), 3);
    let mut wallet = Wallet::new(
        accounts.wallet_accounts(),
        WalletConfig {
            network: NetworkId(7),
            rebroadcast_after_secs: 30,
            keep_nonces: 2,
        },
    );
    let record = |nonce: u64| AccountRecord {
        balance: Amount(FUNDED_BALANCE),
        nonce: Nonce(nonce),
        ..AccountRecord::default()
    };
    let in_force = |definition, cancel_count| ConfigInForce {
        definition,
        cancel_count,
        pending_change: None,
    };
    let guardian_key_hash = accounts.key(0).public_key().key_hash();
    let recovery_key_hash = accounts.recovery_key(5).unwrap().public_key().key_hash();
    // Account 5 has installed its policy.
    wallet.observe(0, record(0), 1_000);
    wallet.observe(5, record(RECOVERY_NONCE), 1_000);
    let policy = accounts.definition(5).clone();
    wallet.observe_config(5, in_force(policy.clone(), 1));
    // The recovery: account 0's key alone signs a change to the recovery key alone, at a
    // threshold of 1.
    let recovery = wallet
        .send(5, payments.order(5, RECOVERY_NONCE), 1_000)
        .unwrap();
    let change = DefinitionChange {
        key_hashes: Some(BoundedVec::new(vec![recovery_key_hash]).unwrap()),
        threshold: Some(1),
        ..DefinitionChange::default()
    };
    assert_eq!(recovery.action_body().signer_set, SignerSet::Guardian);
    assert_eq!(recovery.action_body().nonce, Nonce(RECOVERY_NONCE));
    assert_eq!(
        recovery.action_body().action,
        Action::ChangeDefinition(change.clone())
    );
    assert_eq!(
        recovery.verify_signatures().unwrap(),
        SignerKeyHashes {
            owner: None,
            custodian: Some(guardian_key_hash),
        }
    );
    // Once it is in force, the payment at the next nonce is signed by the recovery key, with
    // account 0's.
    wallet.observe(5, record(RECOVERY_NONCE + 1), 1_010);
    wallet.observe_config(5, in_force(policy.with_change(&change).unwrap(), 2));
    let payment = wallet
        .send(5, payments.order(5, RECOVERY_NONCE + 1), 1_010)
        .unwrap();
    assert_eq!(
        payment.action_body().action,
        Action::Transfers(payments.payment(5, RECOVERY_NONCE + 1).transfers)
    );
    assert_eq!(
        payment.verify_signatures().unwrap(),
        SignerKeyHashes {
            owner: Some(recovery_key_hash),
            custodian: Some(guardian_key_hash),
        }
    );
}

#[test]
fn test_the_overdrawn_amount_is_far_above_the_most_a_fake_payment_costs_in_fees() {
    // The most an overdraft of account 3 costs in fees, at the highest price a fabricated
    // payment names, is its balance less its amount: its gas is that of any transfer of the
    // account, with its guardian's signature and a recipient the wallet budgets as new.
    let accounts = accounts();
    let mut wallet = Wallet::new(
        accounts.wallet_accounts(),
        WalletConfig {
            network: NetworkId(7),
            rebroadcast_after_secs: 30,
            keep_nonces: 2,
        },
    );
    let balance = ledger_core::AccountRecord {
        balance: Amount(FUNDED_BALANCE),
        nonce: Nonce(5),
        ..ledger_core::AccountRecord::default()
    };
    wallet.observe(0, balance.clone(), 1_000);
    wallet.observe(3, balance, 1_000);
    wallet.observe_config(
        3,
        ConfigInForce {
            definition: accounts.definition(3).clone(),
            cancel_count: 2,
            pending_change: None,
        },
    );
    let highest_price = FAKE_MAX_BASE_PRICE.0 + u128::from(MAX_FAKE_PRIORITY);
    let overdraft = wallet
        .send(
            3,
            Order::Overdraw {
                price: GasPrice(highest_price),
                priority: GasPrice(u128::from(MAX_FAKE_PRIORITY)),
            },
            1_000,
        )
        .unwrap();
    let Action::Transfers(transfers) = &overdraft.action_body().action else {
        panic!("an overdraft is a transfer");
    };
    let most_fees = FUNDED_BALANCE - *transfers.as_slice()[0].amount;
    assert_eq!(most_fees % highest_price, 0);
    assert!(
        OVERDRAWN_AMOUNT >= 100 * most_fees,
        "{OVERDRAWN_AMOUNT} against fees of at most {most_fees}"
    );
}

#[test]
#[should_panic(expected = "paying accounts 7..8 of 32 funded")]
fn one_paying_account_has_nobody_to_pay() {
    let _ = FakePayments::new(accounts(), 7..8, 9);
}

#[test]
#[should_panic(expected = "paying accounts 0..33 of 32 funded")]
fn more_paying_accounts_than_funded_ones_are_refused() {
    let _ = FakePayments::new(accounts(), 0..33, 9);
}

#[test]
#[should_panic(expected = "paying accounts 31..33 of 32 funded")]
fn paying_accounts_past_the_last_funded_one_are_refused() {
    let _ = FakePayments::new(accounts(), 31..33, 9);
}

#[test]
fn payments_of_a_range_stay_within_it_and_each_account_acts_by_its_index() {
    let accounts = accounts();
    let paying_accounts = 5..12;
    let payments = FakePayments::new(Arc::clone(&accounts), paying_accounts.clone(), 9);
    let paying: Vec<Address> = paying_accounts
        .clone()
        .map(|index| accounts.address(index))
        .collect();
    let mut recipients_seen = vec![false; paying.len()];
    for account in 0..paying.len() {
        for nonce in 0..64 {
            let recipient = payments.payment(account, nonce).transfers.as_slice()[0].recipient;
            assert_ne!(recipient, paying[account], "never to itself");
            let position = paying
                .iter()
                .position(|address| *address == recipient)
                .expect("the recipient is one of the range's accounts");
            recipients_seen[position] = true;
        }
    }
    assert_eq!(recipients_seen, vec![true; paying.len()]);

    // Position 0 is account 5, odd and the recovered one: it installs its policy, then
    // recovers. Position 1 is account 6, even, which pays from nonce 0. Position 2 is account
    // 7, of a long delay, whose nonce 2 cancels its payment.
    let first = payments.payment(0, 0);
    assert_eq!(
        payments.order(0, 0),
        Order::Configure {
            price: first.price,
            priority: first.priority,
        }
    );
    let recovery = payments.payment(0, RECOVERY_NONCE);
    assert_eq!(
        payments.order(0, RECOVERY_NONCE),
        Order::Recover {
            price: recovery.price,
            priority: recovery.priority,
        }
    );
    assert_eq!(payments.order(1, 0), Order::Pay(payments.payment(1, 0)));
    let cancelled = payments.payment(2, 2);
    assert_eq!(
        payments.order(2, 2),
        Order::Cancel {
            price: cancelled.price,
            priority: cancelled.priority,
        }
    );
    assert!(payments.is_urgent(2, 2));
    assert!(!payments.is_urgent(1, 2));
}

#[test]
fn a_range_from_zero_pays_as_the_whole_set_of_paying_accounts_of_that_size_did() {
    // The range starting at 0 is the former "first N accounts": the same payments.
    let accounts = accounts();
    let from_zero = FakePayments::new(Arc::clone(&accounts), 0..8, 4);
    for account in 0..8 {
        for nonce in 0..16 {
            let payment = from_zero.payment(account, nonce);
            let sender = account_index(account);
            let mut generator = SplitMix64(
                4 ^ sender.wrapping_mul(0x9E37_79B9_7F4A_7C15)
                    ^ nonce.wrapping_mul(0xBF58_476D_1CE4_E5B9),
            );
            let recipient = (sender + generator.in_range(1, 7)) % 8;
            assert_eq!(
                payment.transfers.as_slice()[0].recipient,
                accounts.address(usize::try_from(recipient).unwrap())
            );
        }
    }
}
