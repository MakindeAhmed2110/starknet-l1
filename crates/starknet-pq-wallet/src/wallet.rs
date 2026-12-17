//! The wallet's accounts and the transactions it sent, without I/O.
//!
//! The caller feeds it what the node's state says about each account ([`Wallet::observe`]) and
//! its policy in force at the node's head ([`Wallet::observe_policy_state`]), and where the node's
//! status index says each delayed transfer it follows stands ([`Wallet::observe_release`]), and
//! asks it to pay, to cancel an account's delayed transfers, to overdraw it or to recover it
//! ([`Wallet::send`] with an [`Order`]), and which transactions to announce again
//! ([`Wallet::due_rebroadcasts`]). The wallet sends nothing from an account while the node's
//! policy in force for it has a pending change that is not due: the node says when a change
//! holds the account, and the wallet does not work it out. Time is passed in as seconds, so it
//! is deterministic.

use core::fmt;
use std::cell::LazyCell;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use ledger_core::transaction::{have_positive_amounts, total_amount};
use ledger_core::transaction_kinds::{ActionBodyError, Transaction, check_recipients};
use ledger_core::{
    AccountPolicy, AccountRecord, Action, ActionBody, Address, Amount, Delay, GasPrice, KeyHash,
    Metadata, NetworkId, Nonce, PolicyRef, RoleLists, SigningError, SigningKey, TransactionVersion,
    Transfer, Transfers, Triplet, TripletIndex, TxHash, action_max_cost, action_max_gas, max_fee,
    num_required_signatures,
};
use starknet_pq_metrics::histogram::Histogram;
use starknet_pq_p2p::node::PolicyStateAtHead;
use starknet_pq_p2p::transfer_status::{DelayedState, DelayedStatus};

/// The buckets of [`WalletTimings::inclusion`], in milliseconds: 1 second to 10 minutes.
pub const INCLUSION_BOUNDS_MS: &[u64] = &[
    1_000, 2_000, 5_000, 10_000, 15_000, 20_000, 30_000, 45_000, 60_000, 90_000, 120_000, 180_000,
    300_000, 600_000,
];
/// The buckets of [`WalletTimings::signing`], in milliseconds: 1 millisecond to 10 seconds.
pub const SIGNING_BOUNDS_MS: &[u64] = &[
    1, 2, 5, 10, 25, 50, 100, 250, 500, 1_000, 2_500, 5_000, 10_000,
];

/// How long the wallet's transactions took.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WalletTimings {
    /// From sending a transaction to first observing it included, to the second and no finer
    /// than the wallet observes its accounts. A transaction a reorg takes out of the chain
    /// and a later block includes again is not counted twice.
    pub inclusion: Histogram,
    /// Signing a transaction, as the caller measured it ([`Wallet::record_signing`]).
    pub signing: Histogram,
}

/// What a payment says besides who pays it and at which nonce.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Payment {
    /// Before pricing and signing, the wallet sums amounts for each recipient
    /// and sorts by address bytes. The signed order can differ from the input.
    pub transfers: Transfers,
    /// The most the transaction pays per unit of gas, base price and priority fee together.
    pub price: GasPrice,
    /// The most of `price` that goes to the block's producer, at most `price`.
    pub priority: GasPrice,
    /// The transaction's metadata (`docs/agents/WORKING_DESIGN.md`, item 36); `None` sends none.
    pub metadata: Option<Metadata>,
}

/// What the wallet sends from an account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Order {
    Pay(Payment),
    /// Install the wallet account's policy with an owner-signed change at nonce zero.
    Configure {
        price: GasPrice,
        priority: GasPrice,
    },
    /// Resubmit the active policy with the first change row one owner can sign alone. Its new
    /// cancellation count prevents earlier queued payments. The wallet waits
    /// for activation before sending more orders ([`Wallet::observe_policy_state`]).
    Cancel {
        price: GasPrice,
        priority: GasPrice,
    },
    /// Promise the recipient the sender's balance less the maximum fee, even when some
    /// funds are already promised to delayed payments. Inclusion requires only the fee.
    /// The release fails if earlier payments leave too little for this one.
    Overdraw {
        recipient: Address,
        price: GasPrice,
        priority: GasPrice,
    },
    /// A recovery, at `price` and `priority` as in a [`Payment`]: a policy change that makes the
    /// account's recovery key ([`WalletAccount::with_recovery_key`]) its one key, at a threshold
    /// of 1, signed alone by the guardian the account's policy in force names, which must be
    /// the one the wallet holds a key of. The selected guardian-only row determines
    /// the base wait. Any applicable watcher raises can extend it. The account pays the fee.
    /// The wallet sends
    /// nothing from the account while the account's policy in force at the node's head has it
    /// pending, and signs the account's orders with the recovery key once that policy lists it
    /// ([`Wallet::observe_policy_state`]).
    Recover {
        price: GasPrice,
        priority: GasPrice,
    },
}

impl From<Payment> for Order {
    fn from(payment: Payment) -> Self {
        Self::Pay(payment)
    }
}

/// Why the wallet did not send an order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrderError {
    /// The account's transaction at its current nonce is not included yet: an account has a
    /// single live transaction.
    Busy,
    /// The account's policy in force at the node's head, as the wallet last observed it
    /// ([`Wallet::observe_policy_state`]), has a pending change that is not due, whoever sent it:
    /// the node refuses the account's transfers until it is.
    ChangePending,
    /// The balance does not cover the most the transaction can cost on top of the amounts of
    /// the account's delayed transfers that await their release.
    InsufficientFunds,
    /// The body breaks a rule of [`ActionBody::check`]: its priority is above its price, or
    /// its transfer list breaks a payment rule.
    InvalidBody(ActionBodyError),
    /// A different policy needs the first nonce for its setup change.
    SetupRequired,
    /// The setup change is only for a fresh account.
    AlreadyUsed,
    /// A recovery of an account the wallet holds no recovery key of.
    NoRecoveryKey,
    /// The account's policy in force, as the wallet last observed it, lists none of the keys
    /// the wallet holds for the account: the node would refuse what the wallet signs for it.
    /// Only a recovery, which the guardian signs, may be sent.
    NoKeyInForce,
    /// The account's policy in force, as the wallet last observed it, asks for `threshold`
    /// signatures, more than 1, and the wallet signs for the account with one key: the node
    /// would refuse what it signs. Only a recovery, which the guardian signs, may be sent.
    ThresholdInForceAboveOne { threshold: u8 },
    /// The account's policy in force names `named` as its guardian, which signs every transfer
    /// and a recovery, and the wallet holds no key of it: the node would refuse the order.
    GuardianNotHeld { named: Address },
    /// The account's guardian is an account of the wallet whose own policy in force, as the
    /// wallet last observed it, lists none of the keys the wallet holds for it: the node would
    /// refuse the guardian's signature.
    NoGuardianKeyInForce,
    /// The named account has disabled guardian signatures.
    GuardianDisabled,
    /// The account's guardian is an account of the wallet whose own policy in force, as the
    /// wallet last observed it, asks for `threshold` signatures, more than 1, and the wallet
    /// signs for the guardian with one key: the node would refuse the guardian's signature.
    GuardianThresholdInForceAboveOne { threshold: u8 },
    /// A recovery of an account whose policy in force names no guardian, the one signer of a
    /// recovery. Such a policy has no guardian-only change row too.
    NoGuardian,
    /// No change row allows cancellation with one owner key and no guardian.
    NoCancelRow,
    /// A recovery of an account whose policy in force has no guardian-only change row: the
    /// node refuses every recovery of it.
    RecoveryOff,
    /// A threshold in the proposed policy cannot be met by the one recovery key.
    RecoveryThresholdAboveOne,
    /// The scheme's signing failed.
    Signing,
}

impl fmt::Display for OrderError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy => write!(
                formatter,
                "the account's last transaction is not included yet"
            ),
            Self::ChangePending => write!(formatter, "the account's policy change is not due"),
            Self::InvalidBody(error) => error.fmt(formatter),
            Self::InsufficientFunds => {
                write!(formatter, "the balance does not cover the transaction")
            }
            Self::SetupRequired => write!(
                formatter,
                "install the requested policy at nonce zero first"
            ),
            Self::AlreadyUsed => write!(formatter, "setup requires nonce zero"),
            Self::NoRecoveryKey => write!(formatter, "the wallet holds no recovery key"),
            Self::NoKeyInForce => write!(
                formatter,
                "the account's policy in force lists no key the wallet holds"
            ),
            Self::ThresholdInForceAboveOne { threshold } => write!(
                formatter,
                "the account's policy in force asks for {threshold} signatures, and the wallet \
                 signs with one key"
            ),
            Self::GuardianNotHeld { named } => write!(
                formatter,
                "the account's policy in force names the guardian {named}, and the wallet holds \
                 no key of it"
            ),
            Self::GuardianDisabled => {
                formatter.write_str("the named account has disabled guardian signatures")
            }
            Self::NoGuardianKeyInForce => write!(
                formatter,
                "the guardian's policy in force lists no key the wallet holds"
            ),
            Self::GuardianThresholdInForceAboveOne { threshold } => write!(
                formatter,
                "the guardian's policy in force asks for {threshold} signatures, and the wallet \
                 signs with one key"
            ),
            Self::NoGuardian => write!(
                formatter,
                "the account's policy in force names no guardian to sign a recovery"
            ),
            Self::NoCancelRow => {
                formatter.write_str("no change row allows cancellation with one owner key alone")
            }
            Self::RecoveryOff => write!(
                formatter,
                "the account's policy in force has no guardian-only change row"
            ),
            Self::RecoveryThresholdAboveOne => formatter
                .write_str("the replacement policy requires more than the one recovery key"),
            Self::Signing => write!(formatter, "signing failed"),
        }
    }
}

impl std::error::Error for OrderError {}

impl From<SigningError> for OrderError {
    fn from(_: SigningError) -> Self {
        Self::Signing
    }
}

/// The wallet's settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WalletConfig {
    /// The network the wallet's transactions are for: a transaction names it, and a node of
    /// another network refuses it.
    pub network: NetworkId,
    /// A transaction not included this long after it was last announced is announced again.
    pub rebroadcast_after_secs: u64,
    /// Sent transactions are remembered this many nonces back, so that a reorg that takes one
    /// out of the chain finds it again instead of a new one being signed for the same nonce.
    /// A delayed transfer is remembered further back for as long as it awaits its release:
    /// its amounts are still in its account's balance, and no other payment may spend them.
    /// Once it ended, it is remembered this many nonces past its account's nonce when the
    /// wallet saw it end.
    pub keep_nonces: u64,
}

/// A transaction the wallet sent.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Sent {
    transaction: Transaction,
    /// The sum of its amounts.
    amounts: Amount,
    /// When it was sent, in seconds.
    first_sent: u64,
    /// When it was last announced, in seconds.
    last_broadcast: u64,
    /// Whether the account's nonce is past it: some block includes it.
    confirmed: bool,
    /// Whether its time to inclusion is in the wallet's timings.
    inclusion_timed: bool,
    /// A nonzero base delay guarantees a queue entry even without watcher alerts.
    base_delayed: bool,
    /// A watched transfer reserves its amount until the node reports its inclusion result.
    /// Once observed, only a queued transfer has a delayed state.
    delayed_state: Option<DelayedState>,
    /// While it has ended: its account's nonce when the wallet saw the block that ended it
    /// end it, set again when a reorg has another block end it. Its account may have used
    /// many nonces while it waited, so `keep_nonces` counts from here: a reorg that takes out
    /// only the block that ended it finds it again.
    ended_at_nonce: Option<Nonce>,
}

impl Sent {
    /// Whether it is a delayed transfer the chain includes that no release phase has released
    /// or dropped: its amounts are in its account's balance, promised to it.
    fn awaits_release(&self) -> bool {
        self.confirmed
            && match self.delayed_state {
                Some(state) => state == DelayedState::Waiting,
                None => self.base_delayed,
            }
    }

    fn confirmed_transfer(&self) -> bool {
        self.confirmed && matches!(self.transaction.body.payload, Action::Transfer(..))
    }

    /// The nonce from which `keep_nonces` counts, at `nonce`: its own, or the account's nonce
    /// when the wallet saw it end, whichever is later.
    fn remembered_from(&self, nonce: Nonce) -> Nonce {
        self.ended_at_nonce
            .map_or(nonce, |ended_at| ended_at.max(nonce))
    }

    /// What became of the delayed transfer in the end, once a release phase released or
    /// dropped it. One a policy change canceled has not ended until a release phase drops it:
    /// a reorg that takes out the change before then can still pay it, so its amounts stay
    /// promised.
    fn end(&self) -> Option<TransferEnd> {
        match self.delayed_state? {
            DelayedState::Waiting => None,
            DelayedState::Released { .. } => Some(TransferEnd::Released),
            DelayedState::Dropped { .. } => Some(TransferEnd::Dropped),
        }
    }
}

/// What became of a delayed transfer in the end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferEnd {
    /// Its amounts were paid.
    Released,
    /// A policy change of the account canceled it, or the balance did not cover its amounts:
    /// nothing was paid. Its fee was, in the block that requested it.
    Dropped,
}

/// Why a key and a policy do not make an account the wallet can send from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WalletAccountError {
    /// The policy omits the key identified by `key_hash`.
    KeyNotInPolicy { key_hash: KeyHash },
    /// The policy asks for `threshold` signatures, and the wallet signs with one key.
    ThresholdAboveOne { threshold: u8 },
    /// The policy names `guardian`, which co-signs every transfer, and the wallet was
    /// given no key of it.
    NoGuardianKey { guardian: Address },
    /// The guardian the wallet was given, at `given`, is not the one the policy names:
    /// `named`, or none.
    NotTheGuardian {
        named: Option<Address>,
        given: Address,
    },
    /// A recovery key for an account with no guardian, the one signer of a recovery.
    RecoveryKeyWithoutGuardian,
    /// A recovery key requires a guardian-only change triplet.
    RecoveryOff,
}

impl fmt::Display for WalletAccountError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::KeyNotInPolicy { key_hash } => write!(
                formatter,
                "the requested policy does not list the key, whose hash is {key_hash}"
            ),
            Self::ThresholdAboveOne { threshold } => write!(
                formatter,
                "the requested policy asks for {threshold} signatures, and the wallet signs \
                 with one key"
            ),
            Self::NoGuardianKey { guardian } => write!(
                formatter,
                "the requested policy names the guardian {guardian}, and the wallet holds no \
                 key of it"
            ),
            Self::NotTheGuardian {
                named: Some(named),
                given,
            } => write!(
                formatter,
                "the requested policy names the guardian {named}, not {given}"
            ),
            Self::NotTheGuardian { named: None, given } => write!(
                formatter,
                "the requested policy names no guardian, and {given} was given as one"
            ),
            Self::RecoveryKeyWithoutGuardian => {
                write!(formatter, "the account has no guardian to sign a recovery")
            }
            Self::RecoveryOff => write!(
                formatter,
                "the requested policy has no guardian-only change row"
            ),
        }
    }
}

impl std::error::Error for WalletAccountError {}

/// A key and the policy to install with [`Order::Configure`]. Until that change takes
/// effect the account signs under its initial policy.
pub struct WalletAccount {
    key: Arc<SigningKey>,
    policy: AccountPolicy,
    guardian: Option<Guardian>,
}

impl WalletAccount {
    /// The account at the hash of `key`, signed for by `key`, with no guardian.
    ///
    /// # Errors
    ///
    /// The policy does not list the key, asks for more than one
    /// signature (the wallet signs with this key alone), or names a guardian, whose signature
    /// every transfer of the account needs ([`Self::with_guardian`]).
    pub fn new(
        key: impl Into<Arc<SigningKey>>,
        policy: AccountPolicy,
    ) -> Result<Self, WalletAccountError> {
        if let Some(guardian) = PolicyRef::Stored(&policy).guardian() {
            return Err(WalletAccountError::NoGuardianKey { guardian });
        }
        let key = key.into();
        check_signs_alone(&key, &policy)?;
        Ok(Self {
            key,
            policy,
            guardian: None,
        })
    }

    /// The account at the hash of `key`, signed for by `key`, whose guardian is the
    /// wallet account `guardian`: its key co-signs every payment, which is signed by `both`,
    /// while the account's policy in force names it. The wallet takes the policy `guardian`
    /// requests as the guardian's policy in force, unless `guardian` is one of the wallet's
    /// accounts too, whose policy in force the wallet observes.
    ///
    /// # Errors
    ///
    /// The policy does not list the key, asks for more than one
    /// signature, or does not name `guardian`'s address as its guardian.
    pub fn with_guardian(
        key: impl Into<Arc<SigningKey>>,
        policy: AccountPolicy,
        guardian: &Self,
    ) -> Result<Self, WalletAccountError> {
        let given = guardian.address();
        let named = PolicyRef::Stored(&policy).guardian();
        if named != Some(given) {
            return Err(WalletAccountError::NotTheGuardian { named, given });
        }
        let key = key.into();
        check_signs_alone(&key, &policy)?;
        Ok(Self {
            key,
            policy,
            guardian: Some(Guardian {
                key: Arc::clone(&guardian.key),
                address: given,

                recovery: None,
            }),
        })
    }

    /// This account, whose guardian may recover it to `recovery_key` ([`Order::Recover`]):
    /// once the recovery is in force the wallet signs the account's orders with that key.
    ///
    /// # Errors
    ///
    /// [`WalletAccountError::RecoveryKeyWithoutGuardian`] for an account with no guardian, and
    /// [`WalletAccountError::RecoveryOff`] for one without a guardian-only change row.
    pub fn with_recovery_key(
        mut self,
        recovery_key: impl Into<Arc<SigningKey>>,
    ) -> Result<Self, WalletAccountError> {
        let Some(guardian) = &mut self.guardian else {
            return Err(WalletAccountError::RecoveryKeyWithoutGuardian);
        };
        if recovery_row(&self.policy).is_none() {
            return Err(WalletAccountError::RecoveryOff);
        }
        guardian.recovery = Some(Recovery {
            key: recovery_key.into(),
        });
        Ok(self)
    }

    /// The account's signing key.
    pub fn key(&self) -> &SigningKey {
        &self.key
    }

    /// The key a recovery of the account installs ([`Self::with_recovery_key`]); `None` when
    /// the wallet sends no recovery of it.
    pub fn recovery_key(&self) -> Option<&SigningKey> {
        Some(&self.guardian.as_ref()?.recovery.as_ref()?.key)
    }

    /// The hash of the original public key, unchanged by recovery.
    pub fn address(&self) -> Address {
        self.key.address()
    }

    /// The policy requested by [`Order::Configure`].
    pub fn policy(&self) -> &AccountPolicy {
        &self.policy
    }

    /// Whether payments wait under the requested policy.
    pub fn transfers_wait(&self) -> bool {
        PolicyRef::Stored(&self.policy).transfer_triplets()[0].delay() != Delay::Zero
    }
}

/// The guardian of a wallet account, as the wallet signs for it: its key, which signs alone,
/// and the policy it requests. When the guardian is not an account of the wallet, the
/// wallet does not read its policy in force: it signs with this key and takes this policy
/// as that policy. When it is one, the wallet signs as the guardian's own policy in force asks
/// instead ([`Wallet::observe_policy_state`]).
struct Guardian {
    key: Arc<SigningKey>,
    address: Address,
    /// What a recovery the guardian signs does ([`Order::Recover`]); `None` when the wallet
    /// sends no recovery of the account.
    recovery: Option<Recovery>,
}

/// A recovery of a wallet account, as the wallet sends it.
struct Recovery {
    /// The key the recovery makes the account's one key.
    key: Arc<SigningKey>,
}

/// The first change row a guardian can sign alone.
fn recovery_row(policy: &AccountPolicy) -> Option<TripletIndex> {
    change_row(policy, |row| {
        row.guardian_required() && row.owner_threshold() == 0
    })
}

fn change_row(policy: &AccountPolicy, matches: impl Fn(&Triplet) -> bool) -> Option<TripletIndex> {
    let index = PolicyRef::Stored(policy)
        .change_policy_triplets()
        .iter()
        .position(matches)?;
    TripletIndex::new(u8::try_from(index).expect("at most six change rows"))
}

/// Checks that `key` signs for an account of `policy` alone: the policy lists the key,
/// at a threshold of 1.
fn check_signs_alone(key: &SigningKey, policy: &AccountPolicy) -> Result<(), WalletAccountError> {
    let key_hash = key.public_key().key_hash();
    if !policy
        .keys()
        .iter()
        .any(|logical| logical.slots().any(|slot| slot == key.public_key()))
    {
        return Err(WalletAccountError::KeyNotInPolicy { key_hash });
    }
    let threshold = PolicyRef::Stored(policy).transfer_triplets()[0].owner_threshold();
    if threshold > 1 {
        return Err(WalletAccountError::ThresholdAboveOne { threshold });
    }
    Ok(())
}

/// One account: its key and requested policy, what the node's state says about it, and what was
/// sent from it.
struct Account {
    account: WalletAccount,
    /// The address the account pays from: the hash of its original key.
    address: Address,
    record: AccountRecord,
    sent: BTreeMap<Nonce, Sent>,
    /// The last observation, initially the single key at this address.
    policy_state: PolicyStateAtHead,
}

impl Account {
    /// The policy the account's orders are signed under: that of its policy in force, as
    /// the wallet last observed it.
    fn policy_in_force(&self) -> PolicyRef<'_> {
        self.policy_state
            .active
            .as_ref()
            .map_or(PolicyRef::Initial, PolicyRef::Stored)
    }

    fn key_in_force(&self) -> Option<&Arc<SigningKey>> {
        let policy = self.policy_in_force();
        let recovery_key = self
            .account
            .guardian
            .as_ref()
            .and_then(|guardian| Some(&guardian.recovery.as_ref()?.key));
        core::iter::once(&self.account.key)
            .chain(recovery_key)
            .find(|key| match policy {
                PolicyRef::Initial => key.address() == self.address,
                PolicyRef::Stored(policy) => policy
                    .keys()
                    .iter()
                    .any(|logical| logical.slots().any(|slot| slot == key.public_key())),
            })
    }
}

/// An order the wallet agreed to send, before its signature. Signing takes long
/// under the hash-based schemes, so it is done on this value, away from the wallet.
pub struct UnsignedOrder {
    body: ActionBody,
    /// The sum of the order's transfer amounts; zero for a change.
    amounts: Amount,
    owner: Option<Arc<SigningKey>>,
    guardian: Option<Arc<SigningKey>>,
    network: NetworkId,
}

impl UnsignedOrder {
    /// Signs the order with its account's key, and with its guardian's when the guardian
    /// co-signs it, a transfer of an account that has one; a recovery with the guardian's key
    /// alone.
    ///
    /// # Errors
    ///
    /// The scheme's signing failed.
    pub fn sign(self) -> Result<SignedOrder, OrderError> {
        let tx_hash = self.body.action_hash(self.network);
        let sign = |key: Arc<SigningKey>| key.authorize_tx(&tx_hash);
        let authorization = RoleLists::from_single_signers(
            self.owner.map(sign).transpose()?,
            self.guardian.map(sign).transpose()?,
        );
        Ok(SignedOrder {
            nonce: self.body.nonce,
            transaction: Transaction {
                body: self.body,
                authorization,
            },
            amounts: self.amounts,
        })
    }
}

/// A signed transaction ready to hand to the node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedOrder {
    pub transaction: Transaction,
    pub nonce: Nonce,
    /// The sum of the order's transfer amounts; zero for a change.
    amounts: Amount,
}

/// The wallet's figures.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WalletStats {
    pub num_accounts: usize,
    /// The sum of the accounts' balances at the node's head.
    pub balance: Amount,
    /// Transactions signed and sent.
    pub sent: u64,
    /// Sent transactions the chain includes now.
    pub confirmed: u64,
    /// Sent transactions waiting for a block.
    pub pending: u64,
    /// Announcements repeated because a transaction was not included in time.
    pub rebroadcasts: u64,
    /// Times a reorg took a confirmed transaction out of the chain.
    pub reverted: u64,
    /// Confirmed delayed transfers that no release phase released or dropped yet.
    pub waiting: u64,
    /// Delayed transfers the chain released now.
    pub released: u64,
    /// Delayed transfers the chain dropped now.
    pub dropped: u64,
}

impl fmt::Display for WalletStats {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "accounts={} balance={} sent={} confirmed={} pending={} rebroadcasts={} reverted={} \
             waiting={} released={} dropped={}",
            self.num_accounts,
            self.balance,
            self.sent,
            self.confirmed,
            self.pending,
            self.rebroadcasts,
            self.reverted,
            self.waiting,
            self.released,
            self.dropped,
        )
    }
}

/// Accounts with their keys, and the transactions sent from them.
pub struct Wallet {
    config: WalletConfig,
    accounts: Vec<Account>,
    sent: u64,
    confirmed: u64,
    rebroadcasts: u64,
    reverted: u64,
    released: u64,
    dropped: u64,
    timings: WalletTimings,
}

impl Wallet {
    pub(crate) const fn network(&self) -> NetworkId {
        self.config.network
    }

    /// A wallet over `accounts`, numbered in that order. Every account starts with the record
    /// of an address the state does not know; [`Self::observe`] sets the real one.
    pub fn new(accounts: impl IntoIterator<Item = WalletAccount>, config: WalletConfig) -> Self {
        let accounts = accounts
            .into_iter()
            .map(|account| {
                let address = account.address();
                Account {
                    address,
                    account,
                    record: AccountRecord::default(),
                    sent: BTreeMap::new(),
                    policy_state: PolicyStateAtHead::default(),
                }
            })
            .collect();
        Self {
            config,
            accounts,
            sent: 0,
            confirmed: 0,
            rebroadcasts: 0,
            reverted: 0,
            released: 0,
            dropped: 0,
            timings: WalletTimings {
                inclusion: Histogram::new(INCLUSION_BOUNDS_MS),
                signing: Histogram::new(SIGNING_BOUNDS_MS),
            },
        }
    }

    pub fn num_accounts(&self) -> usize {
        self.accounts.len()
    }

    /// The address of account `account`.
    pub fn address(&self, account: usize) -> Address {
        self.accounts[account].address
    }

    /// What the node's state said about account `account` when last observed.
    pub fn record(&self, account: usize) -> &AccountRecord {
        &self.accounts[account].record
    }

    /// Whether the account has no transaction waiting at its current nonce.
    pub fn is_idle(&self, account: usize) -> bool {
        let account = &self.accounts[account];
        !account.sent.contains_key(&account.record.nonce)
    }

    /// An idle account may send unless a pending change or overdraft holds it.
    pub fn may_send(&self, account: usize) -> bool {
        self.is_idle(account) && !self.change_pending(account) && !self.overdrawn(account)
    }

    /// The sum of the amounts of account `account`'s delayed transfers that await their
    /// release: still in its balance, and promised to them. `None` if it does not fit a
    /// `u128`.
    fn promised(&self, account: usize) -> Option<Amount> {
        self.accounts[account]
            .sent
            .values()
            .filter(|sent| sent.awaits_release())
            .try_fold(Amount(0), |sum, sent| sum.checked_add(sent.amounts))
    }

    /// Whether the amounts promised to account `account`'s delayed transfers are above its
    /// balance, or above any `u128`: an overdraft ([`Order::Overdraw`]) spent them, and the
    /// account has not received enough since to cover them. No order of the account's is
    /// covered until they end or its balance covers them again.
    fn overdrawn(&self, account: usize) -> bool {
        self.promised(account)
            .is_none_or(|promised| promised > self.accounts[account].record.balance)
    }

    /// Whether the policy in force of account `account` at the node's head, as last observed
    /// ([`Self::observe_policy_state`]), has a pending change that is not due: the node refuses the
    /// account's transfers while it does, whoever sent the change and whatever holds it, its
    /// own due time or an alert. False until the wallet observes a policy of the account, and
    /// while the node holds none: an account that set no policy has no pending change.
    fn change_pending(&self, account: usize) -> bool {
        self.accounts[account].policy_state.pending.is_some()
    }

    /// The account of the wallet at `address`, if it has one.
    fn account_at(&self, address: Address) -> Option<&Account> {
        self.accounts
            .iter()
            .find(|account| account.address == address)
    }

    /// Use the named guardian's own opt-in threshold and active key when it
    /// belongs to this wallet. Otherwise only the configured external key is available.
    fn guardian_signer(&self, account: usize) -> Result<&Arc<SigningKey>, OrderError> {
        let entry = &self.accounts[account];
        let named = entry
            .policy_in_force()
            .guardian()
            .ok_or(OrderError::NoGuardian)?;
        if let Some(guardian) = self.account_at(named) {
            let threshold = guardian
                .policy_in_force()
                .threshold_as_guardian()
                .ok_or(OrderError::GuardianDisabled)?;
            if threshold > 1 {
                return Err(OrderError::GuardianThresholdInForceAboveOne { threshold });
            }
            return guardian
                .key_in_force()
                .ok_or(OrderError::NoGuardianKeyInForce);
        }
        entry
            .account
            .guardian
            .as_ref()
            .filter(|guardian| guardian.address == named)
            .map(|guardian| &guardian.key)
            .ok_or(OrderError::GuardianNotHeld { named })
    }

    /// Takes in the account's record at the node's head, read at `now` in seconds. A nonce past
    /// a sent transaction confirms it; a nonce back at or before one that was confirmed means
    /// a reorg took it out of the chain, and it is pending again. Whether a change holds the
    /// account is not the record's to say but its policy in force's, which the caller passes
    /// in with [`Self::observe_policy_state`], read from the same head.
    pub fn observe(&mut self, account: usize, record: AccountRecord, now: u64) {
        let keep_nonces = self.config.keep_nonces;
        let state_nonce = record.nonce;
        let entry = &mut self.accounts[account];
        let watched = !entry.policy_in_force().watchers().is_empty();
        for (nonce, sent) in &mut entry.sent {
            let included = *nonce < state_nonce;
            if included && !sent.confirmed {
                sent.confirmed = true;
                // A watcher can delay even a zero-delay transfer. Keep it through pruning
                // until the first successful status read, including after reinclusion.
                if watched && sent.confirmed_transfer() {
                    sent.delayed_state = Some(DelayedState::Waiting);
                }
                self.confirmed += 1;
                if !sent.inclusion_timed {
                    sent.inclusion_timed = true;
                    let inclusion_secs = now.saturating_sub(sent.first_sent);
                    self.timings
                        .inclusion
                        .observe_ms(inclusion_secs.saturating_mul(1_000));
                }
            } else if !included && sent.confirmed {
                sent.confirmed = false;
                self.confirmed -= 1;
                self.reverted += 1;
                // The request left the chain, and every release phase after it with it.
                match sent.end() {
                    Some(TransferEnd::Released) => self.released -= 1,
                    Some(TransferEnd::Dropped) => self.dropped -= 1,
                    None => {}
                }
                sent.delayed_state = None;
                sent.ended_at_nonce = None;
            }
        }
        entry.sent.retain(|nonce, sent| {
            sent.remembered_from(*nonce).saturating_add(keep_nonces) >= *state_nonce
                || sent.awaits_release()
        });
        entry.record = record;
    }

    /// Takes in the policy in force of account `account` at the node's head, as the node shows
    /// it. With no policy row the account is back to its initial key.
    ///
    /// The wallet signs the account's orders with whichever of its keys that policy's
    /// policy lists, so a recovery in force has them signed with the recovery key, and a
    /// reorg that takes the recovery out has them signed with the original key again. While
    /// the policy has a pending change that is not due (`PolicyStateAtHead::pending_change`), the
    /// node refuses the account's transfers, and the wallet sends nothing from the account
    /// ([`OrderError::ChangePending`]): a change it sent or not, held by its own due time or by
    /// an alert. The next policy the node shows says when that ends, or, after a reorg, that
    /// a change holds the account again.
    pub fn observe_policy_state(&mut self, account: usize, policy_state: PolicyStateAtHead) {
        self.accounts[account].policy_state = policy_state;
    }

    /// Signs `order` from account `account` at its current nonce and records it as sent at
    /// `now`: [`Self::prepare`], [`UnsignedOrder::sign`] and [`Self::record_sent`] in one
    /// call. The caller hands the transaction to the node.
    ///
    /// # Errors
    ///
    /// As [`Self::prepare`], or signing failed.
    pub fn send(
        &mut self,
        account: usize,
        order: impl Into<Order>,
        now: u64,
    ) -> Result<Transaction, OrderError> {
        let signed = self.prepare(account, order)?.sign()?;
        let transaction = signed.transaction.clone();
        self.record_sent(account, signed, now);
        Ok(transaction)
    }

    /// `order` from account `account` at its current nonce, to be signed. Nothing is recorded
    /// until [`Self::record_sent`].
    ///
    /// # Errors
    ///
    /// A priority above the price, a zero amount or a self-payment returns
    /// [`OrderError::InvalidBody`].
    /// At nonce zero, a requested policy different from the one in force must be
    /// installed first ([`OrderError::SetupRequired`]) with [`Order::Configure`].
    /// Cancel requires a change row one owner can sign alone ([`OrderError::NoCancelRow`]).
    /// Setup requires nonce zero ([`OrderError::AlreadyUsed`]). The account is busy,
    /// its policy has a pending change
    /// ([`OrderError::ChangePending`]), or its balance does not cover the order. For an
    /// overdraft: its balance does not cover the most the transfer can cost in fees and an
    /// amount of 1. For a recovery: the wallet holds no recovery key of the account
    /// ([`OrderError::NoRecoveryKey`]), or its policy in force names no guardian
    /// ([`OrderError::NoGuardian`]) or has no guardian-only change row
    /// ([`OrderError::RecoveryOff`]), or a threshold needs more than the one replacement key
    /// ([`OrderError::RecoveryThresholdAboveOne`]). For every other order: the account's policy in force
    /// asks for more than one signature ([`OrderError::ThresholdInForceAboveOne`]) or lists
    /// none of its keys ([`OrderError::NoKeyInForce`]). For a transfer or a recovery, which
    /// the guardian signs: that policy names a guardian the wallet holds no key of
    /// ([`OrderError::GuardianNotHeld`]), or one of the wallet's accounts whose own policy in
    /// force asks for more than one signature
    /// ([`OrderError::GuardianThresholdInForceAboveOne`]) or lists none of its keys
    /// ([`OrderError::NoGuardianKeyInForce`]).
    pub fn prepare(
        &self,
        account: usize,
        order: impl Into<Order>,
    ) -> Result<UnsignedOrder, OrderError> {
        if !self.is_idle(account) {
            return Err(OrderError::Busy);
        }
        if self.change_pending(account) {
            return Err(OrderError::ChangePending);
        }
        let entry = &self.accounts[account];
        let nonce = entry.record.nonce;
        let order = order.into();
        let initial =
            LazyCell::new(|| AccountPolicy::single_key(entry.account.key.public_key().clone()));
        let current_policy = || {
            entry
                .policy_state
                .active
                .as_ref()
                .unwrap_or_else(|| &initial)
        };
        if *nonce == 0
            && !matches!(order, Order::Configure { .. })
            && current_policy() != entry.account.policy()
        {
            return Err(OrderError::SetupRequired);
        }
        let mut overdraft_recipient = None;
        let active = entry.policy_in_force();
        let first = TripletIndex::new(0).expect("first row");
        let (payload, amounts, price, priority, metadata) = match order {
            Order::Pay(payment) => {
                let transfers = combine_transfers(payment.transfers)?;
                let total =
                    total_amount(transfers.as_slice()).ok_or(OrderError::InsufficientFunds)?;
                (
                    Action::Transfer(first, transfers),
                    total,
                    payment.price,
                    payment.priority,
                    payment.metadata,
                )
            }
            Order::Configure { price, priority } => {
                if *nonce != 0 {
                    return Err(OrderError::AlreadyUsed);
                }
                (
                    Action::ChangePolicy(first, entry.account.policy().clone()),
                    Amount(0),
                    price,
                    priority,
                    None,
                )
            }
            Order::Cancel { price, priority } => {
                let policy = current_policy();
                let index = change_row(policy, |row| {
                    !row.guardian_required() && row.owner_threshold() == 1
                })
                .ok_or(OrderError::NoCancelRow)?;
                (
                    Action::ChangePolicy(index, policy.clone()),
                    Amount(0),
                    price,
                    priority,
                    None,
                )
            }
            Order::Overdraw {
                recipient,
                price,
                priority,
            } => {
                overdraft_recipient = Some(recipient);
                (
                    Action::Transfer(first, one_transfer(recipient, Amount(1))),
                    Amount(1),
                    price,
                    priority,
                    None,
                )
            }
            Order::Recover { price, priority } => {
                let recovery = entry
                    .account
                    .guardian
                    .as_ref()
                    .and_then(|g| g.recovery.as_ref())
                    .ok_or(OrderError::NoRecoveryKey)?;
                let policy = entry
                    .policy_state
                    .active
                    .as_ref()
                    .ok_or(OrderError::NoGuardian)?;
                let index = recovery_row(policy).ok_or(OrderError::RecoveryOff)?;
                let proposal = policy
                    .with_single_key(recovery.key.public_key().clone())
                    .map_err(|_| OrderError::RecoveryThresholdAboveOne)?;
                (
                    Action::ChangePolicy(index, proposal),
                    Amount(0),
                    price,
                    priority,
                    None,
                )
            }
        };
        let triplet = match &payload {
            Action::Transfer(index, _) => active.transfer_triplets()[usize::from(index.get())],
            Action::ChangePolicy(index, _) => {
                active.change_policy_triplets()[usize::from(index.get())]
            }
            Action::Alert(_) => unreachable!("simulator orders are transfers or policy changes"),
        };
        let owner = match triplet.owner_threshold() {
            0 => None,
            1 => Some(Arc::clone(
                entry.key_in_force().ok_or(OrderError::NoKeyInForce)?,
            )),
            threshold => return Err(OrderError::ThresholdInForceAboveOne { threshold }),
        };
        let guardian = if triplet.guardian_required() {
            Some(Arc::clone(self.guardian_signer(account)?))
        } else {
            None
        };
        let keys = RoleLists::from_single_signers(
            owner.as_ref().map(|key| key.public_key().clone()),
            guardian.as_ref().map(|key| key.public_key().clone()),
        );
        let num_signatures = num_required_signatures(&keys);
        let mut body = ActionBody {
            version: TransactionVersion::V1,
            sender: entry.address,
            nonce,
            price,
            priority,
            payload,
            metadata,
        };
        if priority > price {
            return Err(OrderError::InvalidBody(ActionBodyError::PriorityAbovePrice));
        }
        if let Action::Transfer(_, transfers) = &body.payload {
            check_recipients(entry.address, transfers).map_err(OrderError::InvalidBody)?;
        }
        let max_gas = action_max_gas(&body, num_signatures);
        let (amounts, promised) = if let Some(recipient) = overdraft_recipient {
            // The body's encoding is fixed-width, so its gas does not depend on the amount:
            // the stand-in's most is the transfer's. The overdraft is meant to spend the
            // amounts promised to the account's waiting transfers.
            let most_fees = max_fee(max_gas, price).ok_or(OrderError::InsufficientFunds)?;
            let amount = entry
                .record
                .balance
                .checked_sub(most_fees)
                .filter(|amount| *amount > Amount(0))
                .ok_or(OrderError::InsufficientFunds)?;
            body.payload = Action::Transfer(first, one_transfer(recipient, amount));
            (amount, Some(Amount(0)))
        } else {
            // The amounts of the account's delayed transfers that await their release are
            // still in its balance: they are promised, and the order may not spend them.
            (amounts, self.promised(account))
        };
        // Inclusion charges a delayed payment only its fee. Budget for release as well.
        let needed = action_max_cost(&body, max_gas)
            .zip(promised)
            .and_then(|(max_cost, promised)| max_cost.checked_add(promised));
        match needed {
            Some(needed) if needed <= entry.record.balance => {}
            _ => return Err(OrderError::InsufficientFunds),
        }
        Ok(UnsignedOrder {
            body,
            amounts,
            owner,
            guardian,
            network: self.config.network,
        })
    }

    /// Records `signed`, signed from a [`Self::prepare`] of `account`, as sent at `now`.
    pub fn record_sent(&mut self, account: usize, signed: SignedOrder, now: u64) {
        let nonce = signed.nonce;
        let is_transfer = matches!(signed.transaction.body.payload, Action::Transfer(..));
        let sent = Sent {
            transaction: signed.transaction,
            amounts: signed.amounts,
            first_sent: now,
            last_broadcast: now,
            confirmed: false,
            inclusion_timed: false,
            base_delayed: is_transfer
                && self.accounts[account].policy_in_force().transfer_triplets()[0].delay()
                    != Delay::Zero,
            delayed_state: None,
            ended_at_nonce: None,
        };
        if self.accounts[account].sent.insert(nonce, sent).is_none() {
            self.sent += 1;
        }
    }

    /// Query every remembered confirmed transfer. A watcher may change the outcome
    /// between signing and inclusion, or the same transfer may land on a different branch.
    pub fn followed_transfers(&self) -> Vec<(usize, Nonce, TxHash)> {
        self.accounts
            .iter()
            .enumerate()
            .flat_map(|(index, account)| {
                account
                    .sent
                    .iter()
                    .filter(|(_, sent)| sent.confirmed_transfer())
                    .map(move |(nonce, sent)| {
                        (index, *nonce, sent.transaction.tx_hash(self.config.network))
                    })
            })
            .collect()
    }

    /// Apply the node's delayed status to a confirmed transfer. With no queued request
    /// an immediate transfer reserves nothing. A transfer with a nonzero base delay
    /// stays reserved if a reorg temporarily removes its request. Report a new end once.
    pub fn observe_release(
        &mut self,
        account: usize,
        nonce: Nonce,
        status: Option<DelayedStatus>,
    ) -> Option<TransferEnd> {
        let state_nonce = self.accounts[account].record.nonce;
        let sent = self.accounts[account].sent.get_mut(&nonce)?;
        if !sent.confirmed_transfer() {
            return None;
        }
        let end_before = sent.end();
        let state_before = sent.delayed_state;
        sent.delayed_state = status.map(|status| status.state);
        let end_now = sent.end();
        if sent.delayed_state != state_before {
            // It ended, waits again, or ended again in another block once a reorg took out the
            // one that ended it: `keep_nonces` counts from the account's nonce now.
            sent.ended_at_nonce = end_now.map(|_| state_nonce);
        }
        if end_now == end_before {
            return None;
        }
        match end_before {
            Some(TransferEnd::Released) => self.released -= 1,
            Some(TransferEnd::Dropped) => self.dropped -= 1,
            None => {}
        }
        match end_now {
            Some(TransferEnd::Released) => self.released += 1,
            Some(TransferEnd::Dropped) => self.dropped += 1,
            None => {}
        }
        end_now
    }

    /// Forgets the transaction sent from `account` at `nonce`: the node did not take it.
    pub fn forget(&mut self, account: usize, nonce: Nonce) {
        if self.accounts[account].sent.remove(&nonce).is_some() {
            self.sent -= 1;
        }
    }

    /// The transactions to announce again at `now`, each with the number of its account: for
    /// each account, the one sent at its current nonce, if it was last announced at least
    /// `rebroadcast_after_secs` ago. They are marked as announced at `now`.
    pub fn due_rebroadcasts(&mut self, now: u64) -> Vec<(usize, Transaction)> {
        let after = self.config.rebroadcast_after_secs;
        let mut due = Vec::new();
        for (index, account) in self.accounts.iter_mut().enumerate() {
            let Some(sent) = account.sent.get_mut(&account.record.nonce) else {
                continue;
            };
            if sent.last_broadcast.saturating_add(after) <= now {
                sent.last_broadcast = now;
                due.push((index, sent.transaction.clone()));
            }
        }
        self.rebroadcasts += u64::try_from(due.len()).expect("a rebroadcast count fits in u64");
        due
    }

    /// Makes every pending transaction due for [`Self::due_rebroadcasts`] now: for when a peer
    /// connected that has not heard of them.
    pub fn announce_pending_again(&mut self) {
        for account in &mut self.accounts {
            if let Some(sent) = account.sent.get_mut(&account.record.nonce) {
                sent.last_broadcast = 0;
            }
        }
    }

    /// Takes in how long signing a transaction took, to the millisecond.
    pub fn record_signing(&mut self, elapsed: Duration) {
        self.timings
            .signing
            .observe_ms(u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX));
    }

    /// How long the wallet's transactions took so far.
    pub const fn timings(&self) -> &WalletTimings {
        &self.timings
    }

    pub fn stats(&self) -> WalletStats {
        WalletStats {
            num_accounts: self.accounts.len(),
            balance: Amount(self.accounts.iter().fold(0u128, |sum, account| {
                sum.saturating_add(*account.record.balance)
            })),
            sent: self.sent,
            confirmed: self.confirmed,
            pending: u64::try_from(
                self.accounts
                    .iter()
                    .filter(|account| account.sent.contains_key(&account.record.nonce))
                    .count(),
            )
            .expect("wallet entries fit in u64"),
            rebroadcasts: self.rebroadcasts,
            reverted: self.reverted,
            waiting: u64::try_from(
                self.accounts
                    .iter()
                    .flat_map(|account| account.sent.values())
                    .filter(|sent| sent.awaits_release())
                    .count(),
            )
            .expect("wallet entries fit in u64"),
            released: self.released,
            dropped: self.dropped,
        }
    }
}

/// Combine amounts in address order before pricing and signing. The common single
/// payment needs no allocation.
fn combine_transfers(transfers: Transfers) -> Result<Transfers, OrderError> {
    if !have_positive_amounts(transfers.as_slice()) {
        return Err(OrderError::InvalidBody(ActionBodyError::ZeroTransferAmount));
    }
    if transfers.len() <= 1 {
        return Ok(transfers);
    }
    let mut totals = BTreeMap::new();
    for transfer in transfers.as_slice() {
        let total = totals.entry(transfer.recipient).or_insert(Amount(0));
        *total = total
            .checked_add(transfer.amount)
            .ok_or(OrderError::InsufficientFunds)?;
    }
    let entries = totals
        .into_iter()
        .map(|(recipient, amount)| Transfer { recipient, amount })
        .collect();
    Ok(Transfers::new(entries).expect("combining recipients cannot increase the list length"))
}

/// One transfer of `amount` to `recipient`.
fn one_transfer(recipient: Address, amount: Amount) -> Transfers {
    Transfers::new(vec![Transfer { recipient, amount }]).expect("one transfer is within the limit")
}

#[cfg(test)]
#[path = "wallet_test.rs"]
mod tests;
