//! Fabricated payments for a development network's transaction simulator: small amounts
//! between the accounts the devnet's genesis funds ([`crate::chain_params`]), and for the
//! accounts whose transfers wait long, policy changes that cancel their payments and overdrafts
//! that can fail at release, and for the account with recovery on, one recovery by its
//! guardian. They exercise relay, signature verification, the pool, templates, the executor
//! and its release phase.
//! The `MAX_PAYMENT_*` bounds and [`OVERDRAWN_AMOUNT`] shape the fabricated payments; they are
//! not protocol values.

use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use ledger_core::{
    GasAmount, GasPrice, NonZeroGasPrice, RoleLists, TransactionVersion, TripletIndex,
    action_max_cost, action_max_gas, num_required_signatures,
};
use starknet_pq_p2p::hash::Address;
use starknet_pq_p2p::transaction::{
    Action, ActionBody, Amount, Nonce, Transfer, Transfers, action_least_gas,
};
use starknet_pq_wallet::wallet::{Order, Payment};
use starknet_pq_wallet::wallet_loop::OrderSource;

use crate::chain_params::{
    FUNDED_BALANCE, FundedAccounts, MAX_POLICY_CHANGE_TIP, RECOVERED_ACCOUNT_INDEX, account_index,
    has_long_delay,
};

/// Amounts are drawn from `1..=MAX_PAYMENT_AMOUNT`.
pub const MAX_PAYMENT_AMOUNT: u64 = 100;
/// Priorities per unit of gas are drawn from `1..=MAX_PAYMENT_PRIORITY`.
pub const MAX_PAYMENT_PRIORITY: u64 = 20;
// A change, a recovery included, takes the priority of the payment it stands in place of, so
// the cap of a change holds every priority drawn.
const _: () = assert!(MAX_PAYMENT_PRIORITY as u128 <= MAX_POLICY_CHANGE_TIP.0);
/// A millionth of a funded balance. At the default price this far exceeds the fees on a
/// payment, so paying it leaves the following overdraft short unless another payment
/// covers the difference. At higher prices the unused fee budget can cover it too.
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
    action_least_gas(&sample_payment(GasPrice(u128::from(MAX_PAYMENT_PRIORITY))))
}

/// One transfer at the maximum priority, reserving the amount promised before an overdraft.
fn sample_payment(price: GasPrice) -> ActionBody {
    ActionBody {
        version: TransactionVersion::V1,
        sender: Address::default(),
        nonce: Nonce(1),
        price,
        priority: GasPrice(u128::from(MAX_PAYMENT_PRIORITY)),
        payload: Action::Transfer(
            TripletIndex::new(0).expect("the initial transfer row"),
            Transfers::new(vec![Transfer {
                recipient: Address::from([1; 32]),
                amount: Amount(OVERDRAWN_AMOUNT),
            }])
            .expect("one transfer is within the limit"),
        ),
        metadata: None,
    }
}

/// A deterministic source of fabricated orders: the order of an account at a nonce is a
/// function of the seed, the account and the nonce.
pub struct FakePayments {
    accounts: Arc<FundedAccounts>,
    /// The indexes of the accounts of `accounts` that pay each other; the rest are never paid.
    /// A paying account's position is its index less the range's start.
    paying_accounts: Range<usize>,
    seed: u64,
    /// Twice the network's minimum, leaving room for the whole priority.
    max_base_price: GasPrice,
}

impl FakePayments {
    /// Payments between the accounts of `accounts` whose indexes are in `paying_accounts`;
    /// `seed` picks the amounts, priorities and recipients. Returns `None` if a fresh
    /// funded account cannot cover the startup budget for the first cycle at `min_price`.
    ///
    /// # Panics
    ///
    /// If `paying_accounts` holds fewer than 2 indexes, or one past the last account: a
    /// payment needs another funded account to go to.
    pub fn new(
        accounts: Arc<FundedAccounts>,
        paying_accounts: Range<usize>,
        seed: u64,
        min_price: NonZeroGasPrice,
    ) -> Option<Self> {
        assert!(
            paying_accounts.len() >= 2 && paying_accounts.end <= accounts.len(),
            "paying accounts {paying_accounts:?} of {} funded",
            accounts.len()
        );
        let max_base_price = min_price.get().checked_add(min_price.get())?;
        let price = max_base_price.checked_add(GasPrice(u128::from(MAX_PAYMENT_PRIORITY)))?;
        // Budget every range for the longest startup sequence. The guardian-signed transfer
        // costs more gas than the simulator's single-key policy changes. Before the overdraft,
        // setup, payment, cancellation and the next payment have paid at most the fixed
        // price plus priority. The wallet reserves the full bid for the next fee.
        let body = sample_payment(price);
        let both = RoleLists::from_single_signers(Some(()), Some(()));
        let gas = action_max_gas(&body, num_required_signatures(&both));
        let fee = gas.checked_mul(min_price.get().checked_add(body.priority)?)?;
        let previous_fees = Amount(fee.0.checked_mul(4)?);
        let budget = previous_fees.checked_add(action_max_cost(&body, gas)?)?;
        if budget >= Amount(FUNDED_BALANCE) {
            return None;
        }
        Some(Self {
            accounts,
            paying_accounts,
            seed,
            max_base_price,
        })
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
        let priority = u128::from(generator.in_range(1, MAX_PAYMENT_PRIORITY));
        Payment {
            transfers: Transfers::new(vec![Transfer {
                recipient: self.accounts.address(recipient),
                amount: Amount(u128::from(generator.in_range(1, MAX_PAYMENT_AMOUNT))),
            }])
            .expect("one transfer is within the limit"),
            price: self
                .max_base_price
                .checked_add(GasPrice(priority))
                .expect("the maximum priority fits at construction"),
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
    /// 2. a policy change that changes nothing, which cancels that payment while it waits
    ///    ([`Order::Cancel`]);
    /// 3. the payment, of [`OVERDRAWN_AMOUNT`];
    /// 4. an overdraft ([`Order::Overdraw`]), which spends that payment's amount while it
    ///    waits: a release phase pays that payment, then drops the overdraft for insufficient
    ///    funds, unless incoming payments or unused fee budget cover it as well.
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
