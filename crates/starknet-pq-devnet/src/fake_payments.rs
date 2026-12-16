//! Fabricated payments for a development network's transaction simulator: small amounts
//! between the accounts the devnet's genesis funds ([`crate::chain_params`]), and for the
//! accounts whose transfers wait long, config changes that cancel their payments and overdrafts
//! that a release phase drops for insufficient funds unless the account received enough
//! meanwhile, and for the account with recovery on, one recovery by its guardian. They exercise
//! relay, signature verification, the pool, templates, the executor and its release phase.
//! The `MAX_FAKE_*` bounds and [`OVERDRAWN_AMOUNT`] shape the fabricated payments; they are
//! not protocol values.

use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use ledger_core::{GasAmount, GasPrice, TransactionVersion, TripletIndex};
use starknet_pq_p2p::hash::Address;
use starknet_pq_p2p::transaction::{
    Action, ActionBody, Amount, Nonce, Transfer, Transfers, action_least_gas,
};
use starknet_pq_wallet::wallet::{Order, Payment};
use starknet_pq_wallet::wallet_loop::OrderSource;

use crate::chain_params::{
    BASE_PRICE, FundedAccounts, MAX_CONFIG_CHANGE_TIP, RECOVERED_ACCOUNT_INDEX, account_index,
    has_long_delay,
};

/// Amounts are drawn from `1..=MAX_FAKE_AMOUNT`.
pub const MAX_FAKE_AMOUNT: u64 = 100;
/// Priorities per unit of gas are drawn from `1..=MAX_FAKE_PRIORITY`.
pub const MAX_FAKE_PRIORITY: u64 = 20;
// A change, a recovery included, takes the priority of the payment it stands in place of, so
// the cap of a change holds every priority drawn.
const _: () = assert!(MAX_FAKE_PRIORITY as u128 <= MAX_CONFIG_CHANGE_TIP.0);
/// The highest base price a fabricated payment can be included at with its whole priority
/// paid: twice the devnet's constant one. Its `price` is this plus its priority.
pub const FAKE_MAX_BASE_PRICE: GasPrice = GasPrice(2 * BASE_PRICE.0);
/// The amount of the payment an overdraft spends: far above the most a fabricated payment can
/// cost in fees, so that once a release phase pays it, the overdraft is short by more than
/// that most and the small payments the account may receive meanwhile. A payment of this
/// amount from another account with a long delay can cover it, and the overdraft is then
/// paid. A millionth of a funded balance.
pub const OVERDRAWN_AMOUNT: u128 = 1_000_000_000;
/// The least time between two payments of the transaction simulator: 6000 a minute.
pub const MIN_PAYMENT_INTERVAL: Duration = Duration::from_millis(10);
/// The nonce of the one recovery of [`RECOVERED_ACCOUNT_INDEX`] ([`Order::Recover`]): the one
/// after its owner installs the guardian and recovery delay.
pub const RECOVERY_NONCE: Nonce = Nonce(1);

/// The gas of a fabricated payment from an account whose transfers do not wait: one
/// transfer to a funded recipient, signed by the owner. An account whose transfers wait
/// (every other funded account) pays its guardian's signature and the weight of its
/// release on top. It is computed on a stand-in body with different sender and recipient
/// addresses, with [`action_least_gas`], which charges no record creation whatever the
/// recipient. The body's encoding is fixed-width, so the network, the sender, the recipient,
/// the nonce, the amount and the priority do not change it.
pub fn fake_payment_gas() -> GasAmount {
    let body = ActionBody {
        version: TransactionVersion::V1,
        sender: Address::default(),
        nonce: Nonce(1),
        price: GasPrice(FAKE_MAX_BASE_PRICE.0 + 1),
        priority: GasPrice(1),
        payload: Action::Transfer(
            TripletIndex::new(0).expect("the initial transfer row"),
            Transfers::new(vec![Transfer {
                recipient: Address::from([1; 32]),
                amount: Amount(1),
            }])
            .expect("one transfer is within the limit"),
        ),
        metadata: None,
    };
    action_least_gas(&body)
}

/// A deterministic source of fabricated orders: the order of an account at a nonce is a
/// function of the seed, the account and the nonce.
pub struct FakePayments {
    accounts: Arc<FundedAccounts>,
    /// The indexes of the accounts of `accounts` that pay each other; the rest are never paid.
    /// A paying account's position is its index less the range's start.
    paying_accounts: Range<usize>,
    seed: u64,
}

impl FakePayments {
    /// Payments between the accounts of `accounts` whose indexes are in `paying_accounts`;
    /// `seed` picks the amounts, priorities and recipients.
    ///
    /// # Panics
    ///
    /// If `paying_accounts` holds fewer than 2 indexes, or one past the last account: a
    /// payment needs another funded account to go to.
    pub fn new(accounts: Arc<FundedAccounts>, paying_accounts: Range<usize>, seed: u64) -> Self {
        assert!(
            paying_accounts.len() >= 2 && paying_accounts.end <= accounts.len(),
            "paying accounts {paying_accounts:?} of {} funded",
            accounts.len()
        );
        Self {
            accounts,
            paying_accounts,
            seed,
        }
    }

    /// The payment of the paying account at position `account` at `nonce`: one transfer to
    /// another paying account.
    pub fn payment(&self, account: usize, nonce: Nonce) -> Payment {
        let num_accounts = self.paying_accounts.len();
        let sender = self.index(account);
        let mut generator = SplitMix64(
            self.seed
                ^ sender.wrapping_mul(0x9E37_79B9_7F4A_7C15)
                ^ nonce.wrapping_mul(0xBF58_476D_1CE4_E5B9),
        );
        let offset = generator.in_range(1, account_index(num_accounts - 1));
        let offset = usize::try_from(offset).expect("below the account count");
        let recipient = self.paying_accounts.start + (account + offset) % num_accounts;
        let priority = u128::from(generator.in_range(1, MAX_FAKE_PRIORITY));
        Payment {
            transfers: Transfers::new(vec![Transfer {
                recipient: self.accounts.address(recipient),
                amount: Amount(u128::from(generator.in_range(1, MAX_FAKE_AMOUNT))),
            }])
            .expect("one transfer is within the limit"),
            price: GasPrice(FAKE_MAX_BASE_PRICE.0 + priority),
            priority: GasPrice(priority),
            // The simulator has nothing to say to a reader of its payments.
            metadata: None,
        }
    }

    /// Odd accounts first install their policy at nonce zero. Account [`RECOVERED_ACCOUNT_INDEX`]
    /// sends, at [`RECOVERY_NONCE`], a recovery ([`Order::Recover`]): its guardian alone makes the
    /// account's recovery key its one key, and the transaction simulator's wallet signs its later
    /// payments with that key once the recovery is in force. One whose transfers wait long
    /// ([`has_long_delay`]) runs a cycle of four nonces:
    ///
    /// 1. the payment;
    /// 2. a config change that changes nothing, which cancels that payment while it waits
    ///    ([`Order::Cancel`]);
    /// 3. the payment, of [`OVERDRAWN_AMOUNT`];
    /// 4. an overdraft ([`Order::Overdraw`]), which spends that payment's amount while it
    ///    waits: a release phase pays that payment, then drops the overdraft for insufficient
    ///    funds, unless the account received enough meanwhile to cover it as well.
    ///    The overdraft uses the payment's ordinary funded recipient.
    ///
    /// A recovery, a change and an overdraft take the price and the priority of the payment at
    /// their nonce.
    ///
    /// `account` is a position among the paying accounts; what an account does follows from its
    /// index.
    pub fn order(&self, account: usize, nonce: Nonce) -> Order {
        let mut payment = self.payment(account, nonce);
        let (price, priority) = (payment.price, payment.priority);
        let index = self.index(account);
        if *nonce == 0 && index % 2 == 1 {
            return Order::Configure { price, priority };
        }
        if index == RECOVERED_ACCOUNT_INDEX && nonce == RECOVERY_NONCE {
            return Order::Recover { price, priority };
        }
        if !has_long_delay(index) {
            return Order::Pay(payment);
        }
        let [only] = payment.transfers.as_slice() else {
            unreachable!("each fabricated payment has one transfer");
        };
        let recipient = only.recipient;
        match *nonce % 4 {
            1 => Order::Pay(payment),
            2 => Order::Cancel { price, priority },
            3 => {
                payment.transfers = Transfers::new(vec![Transfer {
                    recipient,
                    amount: Amount(OVERDRAWN_AMOUNT),
                }])
                .expect("one transfer is within the limit");
                Order::Pay(payment)
            }
            _ => Order::Overdraw {
                recipient,
                price,
                priority,
            },
        }
    }

    /// The index among the funded accounts of the paying account at position `account`.
    fn index(&self, account: usize) -> u64 {
        account_index(self.paying_accounts.start + account)
    }
}

impl OrderSource for FakePayments {
    fn next_order(&mut self, account: usize, nonce: Nonce) -> Order {
        self.order(account, nonce)
    }

    /// True of a change and of an overdraft: each must reach a block before the account's
    /// payment at the nonce before it is released, a long delay after that payment's block,
    /// and the account's turn may come later than that.
    fn is_urgent(&self, account: usize, nonce: Nonce) -> bool {
        follows_a_payment(self.index(account), nonce)
    }
}

/// Whether the order of the funded account of index `index` at `nonce` follows a payment of
/// the account that it must reach a block before: a change or an overdraft
/// ([`FakePayments::order`]).
fn follows_a_payment(index: u64, nonce: Nonce) -> bool {
    has_long_delay(index) && *nonce != 0 && nonce.is_multiple_of(2)
}

/// SplitMix64, the generator of Steele, Lea and Flood (2014); its output is uniform enough
/// for fabricated amounts and priorities.
#[derive(Clone, Debug, PartialEq, Eq)]
struct SplitMix64(u64);

impl SplitMix64 {
    const fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        mixed ^ (mixed >> 31)
    }

    /// A value in `min..=max`, with a slight bias towards low values that does not matter
    /// here.
    const fn in_range(&mut self, min: u64, max: u64) -> u64 {
        min + self.next_u64() % (max - min + 1)
    }
}

#[cfg(test)]
#[path = "fake_payments_test.rs"]
mod fake_payments_test;
