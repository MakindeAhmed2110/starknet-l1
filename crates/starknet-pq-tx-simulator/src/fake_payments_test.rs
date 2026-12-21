use starknet_pq_ledger_core::NonZeroGasPrice;
use starknet_pq_ledger_core::{AccountRecord, RoleLists};
use starknet_pq_p2p::node::PolicyStateAtHead;
use starknet_pq_p2p::scheme_set::SchemeSet;
use starknet_pq_p2p::transaction::SignatureScheme;
use starknet_pq_p2p::units::NetworkId;
use std::ops::Range;
use std::sync::Arc;

/// The gas of a fabricated payment signed by the owner alone: one signature verification, the
/// fee's balance change and the transfer's, and a body of 125 bytes at 16 gas a byte.
const PINNED_GAS: u64 = 50_000 + 2 * 500 + 125 * 16;

use super::*;
use crate::wallet::{Wallet, WalletConfig, wallet_accounts_from};
use starknet_pq_devnet::chain_params::{ChainParams, FundedAccounts, WORKER_BALANCE};

fn default_payments(accounts: Arc<FundedAccounts>, range: Range<usize>, seed: u64) -> FakePayments {
    let mut payments = FakePayments::new(seed, NonZeroGasPrice::MIN, false).unwrap();
    payments.recipients = range.map(|index| accounts.address(index)).collect();
    payments
}

fn accounts() -> Arc<FundedAccounts> {
    Arc::new(FundedAccounts::derive(
        &ChainParams {
            network: NetworkId(7),
            difficulty: 2,
            min_price: NonZeroGasPrice::MIN,
            schemes: SchemeSet::single(SignatureScheme::SlhBlake2s128s),
            block_interval_secs: 10,
            difficulty_period_blocks: None,
        },
        32,
        Some(0),
    ))
}

#[test]
#[should_panic(expected = "a payment requires a ready sender and a distinct recipient")]
fn test_a_single_ready_worker_cannot_make_a_payment() {
    let mut payments = FakePayments::new(1, NonZeroGasPrice::MIN, false).unwrap();
    payments.recipients.push(Address::from([1; 32]));
    payments.payment(0, Nonce(0));
}

#[test]
fn the_same_seed_account_and_nonce_give_the_same_payment() {
    let accounts = accounts();
    let first = default_payments(Arc::clone(&accounts), 0..accounts.len(), 2026);
    let same = default_payments(Arc::clone(&accounts), 0..accounts.len(), 2026);
    let other = default_payments(Arc::clone(&accounts), 0..accounts.len(), 2027);
    let payment = first.payment(3, Nonce(0));
    assert_eq!(same.payment(3, Nonce(0)), payment);
    assert_ne!(other.payment(3, Nonce(0)), payment);
    assert_ne!(first.payment(3, Nonce(1)), payment);
    assert_ne!(first.payment(4, Nonce(0)), payment);
}

#[test]
fn simulator_budgets_the_guardian_and_the_fees_before_the_overdraft() {
    let affordable = |price| {
        let min = NonZeroGasPrice::new(GasPrice(price)).unwrap();
        FakePayments::new(1, min, false).is_some()
    };
    // Four fees at p + 20 and one at 2p + 20, plus the outstanding amount.
    // 143,000 × (6p + 100) + 1,000,000,000 must leave at least one unit to send.
    assert!(affordable(1_165_499_983));
    assert!(!affordable(1_165_499_984));
    assert!(!affordable(u128::MAX / 2));
}

#[test]
fn payments_are_within_the_fake_limits_and_go_to_another_funded_account() {
    let accounts = accounts();
    let mut payments =
        FakePayments::new(1, NonZeroGasPrice::new(GasPrice(7)).unwrap(), false).unwrap();
    payments.recipients = (0..accounts.len())
        .map(|index| accounts.address(index))
        .collect();
    for account in 0..accounts.len() {
        for nonce in 0..4 {
            let payment = payments.payment(account, Nonce(nonce));
            assert!((1..=MAX_PAYMENT_PRIORITY.0).contains(&payment.priority.0));
            // The price leaves room for the whole priority at the highest base price.
            assert_eq!(payment.price.0, 14 + payment.priority.0);
            assert_eq!(payment.transfers.len(), 1);
            let transfer = payment.transfers.as_slice()[0];
            assert!((1..=*MAX_PAYMENT_AMOUNT).contains(&*transfer.amount));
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
    let payments = default_payments(Arc::clone(&accounts), 0..accounts.len(), 5);
    let body_of = |account: usize, nonce: u64| {
        let payment = payments.payment(account, Nonce(nonce));
        TxBody {
            version: TransactionVersion::V1,
            sender: accounts.address(account),
            nonce: Nonce(nonce),
            price: payment.price,
            priority: payment.priority,
            action: Action::Transfer {
                triplet_index: TripletIndex::new(0).unwrap(),
                transfers: payment.transfers,
            },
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
    let payments = default_payments(Arc::clone(&accounts), 0..num_paying_accounts, 9);
    let paying: Vec<Address> = (0..num_paying_accounts)
        .map(|index| accounts.address(index))
        .collect();
    let mut recipients_seen = vec![false; num_paying_accounts];
    for account in 0..num_paying_accounts {
        for nonce in 0..64 {
            let recipient =
                payments.payment(account, Nonce(nonce)).transfers.as_slice()[0].recipient;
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
    let mut payments = default_payments(accounts(), 0..8, 3);
    for account in 0..8 {
        let payment = payments.payment(account, Nonce(0));
        let expected = if account % 2 == 1 {
            Order::Configure {
                price: payment.price,
                priority: payment.priority,
            }
        } else {
            Order::Pay(payment)
        };
        assert_eq!(payments.next_order(account, Nonce(0)), expected);
        assert!(!payments.is_urgent(account, Nonce(0)));
    }
    for (phase, nonce) in (1..=8).enumerate() {
        // Accounts 3 and 7 wait long: a payment, a cancel, a payment of the overdrawn amount
        // and an overdraft, the last three at the price and priority of the payment at their
        // nonce. The cancel and the overdraft go ahead of the other accounts' turns.
        for account in [3, 7] {
            let payment = payments.payment(account, Nonce(nonce));
            let (price, priority) = (payment.price, payment.priority);
            let [only] = payment.transfers.as_slice() else {
                unreachable!("each fabricated payment has one transfer");
            };
            let recipient = only.recipient;
            let expected = match phase % 4 {
                0 => Order::Pay(payment),
                1 => Order::Cancel { price, priority },
                2 => Order::Pay(Payment {
                    transfers: Transfers::new(vec![Transfer {
                        recipient,
                        amount: OVERDRAWN_AMOUNT,
                    }])
                    .unwrap(),
                    ..payment
                }),
                _ => Order::Overdraw {
                    recipient,
                    price,
                    priority,
                },
            };
            assert_eq!(payments.next_order(account, Nonce(nonce)), expected);
            assert_eq!(payments.is_urgent(account, Nonce(nonce)), nonce % 2 == 0);
        }
        // The others pay at every nonce, in turn, but account 5 at its recovery's.
        for account in [0, 1, 2, 4, 6] {
            assert_eq!(
                payments.next_order(account, Nonce(nonce)),
                Order::Pay(payments.payment(account, Nonce(nonce)))
            );
            assert!(!payments.is_urgent(account, Nonce(nonce)));
        }
    }
}

#[test]
fn test_account_5_recovers_after_setup_and_then_pays() {
    let mut payments = default_payments(accounts(), 0..8, 3);
    for nonce in 1..=8 {
        // The recovery takes the price and the priority of the payment at its nonce, and waits
        // its turn like a payment.
        let payment = payments.payment(5, Nonce(nonce));
        let (price, priority) = (payment.price, payment.priority);
        let expected = if nonce == 1 {
            Order::Recover { price, priority }
        } else {
            Order::Pay(payment)
        };
        assert_eq!(payments.next_order(5, Nonce(nonce)), expected);
        assert!(!payments.is_urgent(5, Nonce(nonce)));
    }
}

#[test]
fn test_the_wallet_has_account_0_alone_recover_account_5_then_pays_with_its_recovery_key() {
    let accounts = accounts();
    let payments = default_payments(Arc::clone(&accounts), 0..accounts.len(), 3);
    let mut wallet = Wallet::new(
        wallet_accounts_from(&accounts, 0),
        WalletConfig {
            network: NetworkId(7),
            rebroadcast_after_secs: 30,
            keep_nonces: 2,
        },
    );
    let record = |nonce: u64| AccountRecord {
        balance: WORKER_BALANCE,
        nonce: Nonce(nonce),
    };
    let in_force = |policy| PolicyStateAtHead {
        active: Some(policy),
        ..PolicyStateAtHead::default()
    };
    let guardian = accounts.key(0).public_key();
    let recovery_key = accounts.recovery_key(5).unwrap().public_key();
    let schemes = SchemeSet::single(SignatureScheme::SlhBlake2s128s);
    wallet.observe_account(0, record(0), 1_000, |_| true);
    wallet.observe_account(5, record(*RECOVERY_NONCE), 1_000, |_| true);
    let policy = accounts.policy(5).clone();
    wallet.observe_policy_state(5, in_force(policy.clone()));
    // The recovery: account 0's key alone signs a change to the recovery key alone, at a
    // threshold of 1.
    let recovery = wallet
        .send(5, payments.order(5, RECOVERY_NONCE), 1_000)
        .unwrap();
    let change = policy.with_single_key(recovery_key.clone()).unwrap();
    assert_eq!(recovery.body.nonce, RECOVERY_NONCE);
    assert_eq!(
        recovery.body.action,
        Action::ChangePolicy {
            triplet_index: TripletIndex::new(1).unwrap(),
            proposed_policy: change.clone()
        }
    );
    recovery
        .authorization
        .verify_signatures(&recovery.tx_hash(NetworkId(7)), schemes)
        .unwrap();
    assert_eq!(
        recovery.authorization.signers(),
        RoleLists::from_single_signers(None, Some(guardian.clone()))
    );
    wallet.observe_account(5, record(*RECOVERY_NONCE + 1), 1_010, |_| true);
    wallet.observe_policy_state(5, in_force(change));
    let payment = wallet
        .send(5, payments.order(5, Nonce(*RECOVERY_NONCE + 1)), 1_010)
        .unwrap();
    assert_eq!(
        payment.body.action,
        Action::Transfer {
            triplet_index: TripletIndex::new(0).unwrap(),
            transfers: payments.payment(5, Nonce(*RECOVERY_NONCE + 1)).transfers
        }
    );
    payment
        .authorization
        .verify_signatures(&payment.tx_hash(NetworkId(7)), schemes)
        .unwrap();
    assert_eq!(
        payment.authorization.signers(),
        RoleLists::from_single_signers(Some(recovery_key.clone()), Some(guardian.clone()))
    );
}

#[test]
fn test_a_worker_s_overdraft_promises_the_overdraft_amount() {
    // Account 3, whose transfers wait long, overdraws at the highest price a fabricated payment
    // names: the overdraft promises more than the network holds, and a worker's balance covers
    // its fee.
    let accounts = accounts();
    let mut wallet = Wallet::new(
        wallet_accounts_from(&accounts, 0),
        WalletConfig {
            network: NetworkId(7),
            rebroadcast_after_secs: 30,
            keep_nonces: 2,
        },
    );
    let balance = starknet_pq_ledger_core::AccountRecord {
        balance: WORKER_BALANCE,
        nonce: Nonce(5),
    };
    wallet.observe_account(0, balance.clone(), 1_000, |_| true);
    wallet.observe_account(3, balance, 1_000, |_| true);
    wallet.observe_policy_state(
        3,
        PolicyStateAtHead {
            active: Some(accounts.policy(3).clone()),
            ..PolicyStateAtHead::default()
        },
    );
    let highest_price = 2 + MAX_PAYMENT_PRIORITY.0;
    let overdraft = wallet
        .send(
            3,
            Order::Overdraw {
                recipient: accounts.address(0),
                price: GasPrice(highest_price),
                priority: MAX_PAYMENT_PRIORITY,
            },
            1_000,
        )
        .unwrap();
    assert_eq!(
        overdraft.body.action,
        Action::Transfer {
            triplet_index: TripletIndex::new(0).unwrap(),
            transfers: Transfers::new(vec![Transfer {
                recipient: accounts.address(0),
                amount: OVERDRAFT_AMOUNT,
            }])
            .unwrap(),
        }
    );
}

#[test]
fn single_key_workers_only_pay_even_at_setup_recovery_and_overdraft_nonces() {
    let mut payments = FakePayments::new(1, NonZeroGasPrice::MIN, true).unwrap();
    payments.recipients = (0..6).map(|index| Address::from([index; 32])).collect();
    for account in [1, 3, 5] {
        for nonce in (0..=5).map(Nonce) {
            assert_eq!(
                payments.next_order(account, nonce),
                Order::Pay(payments.payment(account, nonce))
            );
            assert!(!payments.is_urgent(account, nonce));
        }
    }
}

#[test]
fn single_key_budget_covers_one_owner_signature_and_the_maximum_payment() {
    // The first payment reserves 93,000 gas at twice the minimum plus 20 and transfers 100.
    let affordable = |price| {
        let min = NonZeroGasPrice::new(GasPrice(price)).unwrap();
        FakePayments::new(1, min, true).is_some()
    };
    assert!(affordable(5_376_344_076));
    assert!(!affordable(5_376_344_077));
}
