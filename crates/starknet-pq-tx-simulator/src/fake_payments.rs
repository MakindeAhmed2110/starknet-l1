//! Fabricated payments for a development network's transaction simulator: small amounts
//! between this instance's funded workers, and for the
//! accounts whose transfers wait long, policy changes that cancel their payments and overdrafts
//! that fail at release, and for the account with recovery on, one recovery by its
//! guardian. They exercise relay, signature verification, the pool, templates, the executor
//! and its release phase.
//! The `MAX_PAYMENT_*` bounds and [`OVERDRAWN_AMOUNT`] shape the fabricated payments; they are
//! not protocol values.

use std::time::Duration;

use starknet_pq_ledger_core::{
    GasAmount, GasPrice, NonZeroGasPrice, RoleLists, TransactionVersion, TripletIndex,
    action_max_cost, action_max_gas, num_required_signatures,
};
use starknet_pq_p2p::hash::Address;
use starknet_pq_p2p::transaction::{
    Action, Amount, Nonce, Transfer, Transfers, TxBody, action_least_gas,
};

use crate::wallet::{OVERDRAFT_AMOUNT, Order, Payment};
use crate::wallet_loop::OrderSource;
use starknet_pq_devnet::chain_params::{
    BLOCK_REWARD, FUNDED_BALANCE, MAX_POLICY_CHANGE_TIP, NUM_FUNDED_ACCOUNTS,
    RECOVERED_ACCOUNT_INDEX, WORKER_BALANCE, account_index, has_long_delay,
};

/// Amounts are drawn from `1..=MAX_PAYMENT_AMOUNT`.
const MAX_PAYMENT_AMOUNT: Amount = Amount(100);
/// Priorities per unit of gas are drawn from `1..=MAX_PAYMENT_PRIORITY`.
const MAX_PAYMENT_PRIORITY: GasPrice = GasPrice(20);
// A change, a recovery included, takes the priority of the payment it stands in place of, so
// the cap of a change holds every priority drawn.
const _: () = assert!(MAX_PAYMENT_PRIORITY.0 <= MAX_POLICY_CHANGE_TIP.0);
/// The payment a release phase pays before it drops the overdraft that follows it: a
/// millionth of a worker's balance.
pub const OVERDRAWN_AMOUNT: Amount = Amount(1_000_000_000);
// No devnet account covers an overdraft at its release, whatever it receives while the
// overdraft waits: genesis funds the funded accounts, and every block of a height a header
// can name mints at most its reward. Fees move existing funds and mint nothing.
const _: () = assert!(
    FUNDED_BALANCE.0 * (NUM_FUNDED_ACCOUNTS as u128) + BLOCK_REWARD.0 * (u64::MAX as u128)
        < OVERDRAFT_AMOUNT.0
);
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
    action_least_gas(&sample_payment(MAX_PAYMENT_PRIORITY, MAX_PAYMENT_AMOUNT))
}

/// One transfer at the maximum priority for computing gas and the initial budget.
fn sample_payment(price: GasPrice, amount: Amount) -> TxBody {
    TxBody {
        version: TransactionVersion::V1,
        sender: Address::default(),
        nonce: Nonce(1),
        price,
        priority: MAX_PAYMENT_PRIORITY,
        action: Action::Transfer {
            triplet_index: TripletIndex::new(0).expect("the initial transfer row"),
            transfers: Transfers::new(vec![Transfer {
                recipient: Address::from([1; 32]),
                amount,
            }])
            .expect("one transfer is within the limit"),
        },
        metadata: None,
    }
}

/// Deterministic orders for a given seed, worker set, sender and nonce.
pub(crate) struct FakePayments {
    /// The ready prefix can be empty during funding. Sending requires two workers.
    pub(crate) recipients: Vec<Address>,
    single_key: bool,
    seed: u64,
    /// Twice the network's minimum, leaving room for the whole priority.
    max_base_price: GasPrice,
}

impl FakePayments {
    /// Returns `None` if a fresh worker cannot cover the first cycle at `min_price`.
    pub(crate) fn new(seed: u64, min_price: NonZeroGasPrice, single_key: bool) -> Option<Self> {
        let max_base_price = min_price.get().checked_add(min_price.get())?;
        let price = max_base_price.checked_add(MAX_PAYMENT_PRIORITY)?;
        // A single-key worker only needs its first payment. In the mixed workload
        // reserve four earlier fees and the outstanding amount before the overdraft.
        let amount = if single_key {
            MAX_PAYMENT_AMOUNT
        } else {
            OVERDRAWN_AMOUNT
        };
        let body = sample_payment(price, amount);
        let roles = RoleLists::from_single_signers(Some(()), (!single_key).then_some(()));
        let gas = action_max_gas(&body, num_required_signatures(&roles));
        let mut budget = action_max_cost(&body, gas)?;
        if !single_key {
            let fee = gas.checked_mul(min_price.get().checked_add(body.priority)?)?;
            budget = budget.checked_add(Amount(fee.0.checked_mul(4)?))?;
        }
        if budget >= WORKER_BALANCE {
            return None;
        }
        Some(Self {
            recipients: Vec::new(),
            single_key,
            seed,
            max_base_price,
        })
    }

    /// A payment to another ready worker.
    fn payment(&self, account: usize, nonce: Nonce) -> Payment {
        let num_accounts = self.recipients.len();
        assert!(
            num_accounts >= 2 && account < num_accounts,
            "a payment requires a ready sender and a distinct recipient"
        );
        let sender = account_index(account);
        let mut generator = SplitMix64(
            self.seed
                ^ sender.wrapping_mul(0x9E37_79B9_7F4A_7C15)
                ^ nonce.wrapping_mul(0xBF58_476D_1CE4_E5B9),
        );
        let offset = generator.in_range(1, u128::from(account_index(num_accounts - 1)));
        let offset = usize::try_from(offset).expect("below the account count");
        let recipient = account
            .checked_add(offset)
            .expect("two bounded worker indices fit")
            % num_accounts;
        let priority = GasPrice(generator.in_range(1, MAX_PAYMENT_PRIORITY.0));
        Payment {
            transfers: Transfers::new(vec![Transfer {
                recipient: self.recipients[recipient],
                amount: Amount(generator.in_range(1, *MAX_PAYMENT_AMOUNT)),
            }])
            .expect("one transfer is within the limit"),
            price: self
                .max_base_price
                .checked_add(priority)
                .expect("the maximum priority fits at construction"),
            priority,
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
    /// 4. an overdraft ([`Order::Overdraw`]) of [`OVERDRAFT_AMOUNT`], more than the network
    ///    holds: a release phase pays that payment, then always drops the overdraft for
    ///    insufficient funds. The overdraft uses the payment's ordinary funded recipient.
    ///
    /// A recovery, a change and an overdraft take the price and the priority of the payment at
    /// their nonce.
    ///
    /// `account` is a position among the paying accounts; what an account does follows from its
    /// index.
    fn order(&self, account: usize, nonce: Nonce) -> Order {
        let mut payment = self.payment(account, nonce);
        if self.single_key {
            return Order::Pay(payment);
        }
        let (price, priority) = (payment.price, payment.priority);
        let index = account_index(account);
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
                    amount: OVERDRAWN_AMOUNT,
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
}

impl OrderSource for FakePayments {
    fn next_order(&mut self, account: usize, nonce: Nonce) -> Order {
        self.order(account, nonce)
    }

    /// True of a change and of an overdraft: each must reach a block before the account's
    /// payment at the nonce before it is released, a long delay after that payment's block,
    /// and the account's turn may come later than that.
    fn is_urgent(&self, account: usize, nonce: Nonce) -> bool {
        !self.single_key && follows_a_payment(account_index(account), nonce)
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
    fn in_range(&mut self, min: u128, max: u128) -> u128 {
        min + u128::from(self.next_u64()) % (max - min + 1)
    }
}

#[cfg(test)]
#[path = "fake_payments_test.rs"]
mod fake_payments_test;
