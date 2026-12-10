//! The wallet's accounts and the transactions it sent, without I/O.
//!
//! The caller feeds it what the node's state says about each account ([`Wallet::observe`]) and
//! its config in force at the node's tip ([`Wallet::observe_config`]), and where the node's
//! status index says each delayed transfer it follows stands ([`Wallet::observe_release`]), and
//! asks it to pay, to cancel an account's delayed transfers, to overdraw it or to recover it
//! ([`Wallet::send`] with an [`Order`]), and which transactions to announce again
//! ([`Wallet::due_rebroadcasts`]). The wallet sends nothing from an account while the node's
//! config in force for it has a pending change that is not due: the node says when a change
//! holds the account, and the wallet does not work it out. Time is passed in as seconds, so it
//! is deterministic.

use core::fmt;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use ledger_core::transaction::total_amount;
use ledger_core::transaction_kinds::Transaction;
use ledger_core::{
    AccountAuthorization, AccountDeclaration, AccountDefinition, AccountRecord, Action, ActionBody,
    Address, Amount, BoundedVec, ConfigInForce, DefinitionChange, KeyHash, NetworkId, Nonce,
    NumRequiredSignatures, RecoveryDelay, SignerSet, SigningError, SigningKey, TransactionVersion,
    Transfer, Transfers, TxHash, action_max_cost, action_max_gas, max_fee, num_required_signatures,
};
use starknet_pq_metrics::histogram::Histogram;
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
    pub transfers: Transfers,
    /// The most the transaction pays per unit of gas, base price and priority fee together.
    pub price: Amount,
    /// The most of `price` that goes to the block's producer.
    pub priority: Amount,
}

/// What the wallet sends from an account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Order {
    Pay(Payment),
    /// A config change that changes nothing, signed by the account's owner alone, at `price`
    /// and `priority` as in a [`Payment`]. Like every change it raises the account's cancel
    /// count, which cancels the account's delayed transfers that await their release. The node
    /// refuses the account's transfers until the change is due: an owner delay after its block,
    /// rounded up to the network's time grid, or later while an alert holds it. The wallet
    /// sends nothing from the account while the account's config in force at the node's tip
    /// has it pending ([`Wallet::observe_config`]).
    Cancel {
        price: Amount,
        priority: Amount,
    },
    /// One transfer from the account to itself of all its balance but the most the transfer
    /// can cost in fees, at `price` and `priority` as in a [`Payment`]. Its block requests it,
    /// since a request needs the balance to cover only the transfer's own fee and amounts, and
    /// so it spends the amounts promised to the account's delayed transfers that await their
    /// release, which no other order does. Once one of those is paid, the release phase that
    /// reaches it drops it for insufficient funds, unless the account received enough
    /// meanwhile to cover it as well. Reached first, it pays the account itself, and leaves the
    /// balance as it was. The wallet sends nothing more from the account until the amounts
    /// promised are within its balance again.
    Overdraw {
        price: Amount,
        priority: Amount,
    },
    /// A recovery, at `price` and `priority` as in a [`Payment`]: a config change that makes the
    /// account's recovery key ([`WalletAccount::with_recovery_key`]) its one key, at a threshold
    /// of 1, signed alone by the guardian the account's config in force names, which must be
    /// the one the wallet holds a key of, under a config whose recovery delay is not "never".
    /// Like every change it cancels the account's delayed transfers and blocks its transfers
    /// until it is due: a recovery delay after its block, rounded up to the network's time
    /// grid, or later while an alert holds it. The account pays its fee. The wallet sends
    /// nothing from the account while the account's config in force at the node's tip has it
    /// pending, and signs the account's orders with the recovery key once that config lists it
    /// ([`Wallet::observe_config`]).
    Recover {
        price: Amount,
        priority: Amount,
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
    /// The account's config in force at the node's tip, as the wallet last observed it
    /// ([`Wallet::observe_config`]), has a pending change that is not due, whoever sent it:
    /// the node refuses the account's transfers until it is.
    ChangePending,
    /// The balance does not cover the most the transaction can cost on top of the amounts of
    /// the account's delayed transfers that await their release.
    BalanceNotCovered,
    /// The account's guardian is an account of the wallet that has not declared its definition
    /// yet. The node checks the guardian's signature against that definition, and refuses the
    /// payment until a block includes the guardian's first transaction, which declares it.
    GuardianUndeclared,
    /// A recovery of an account the wallet holds no recovery key of.
    NoRecoveryKey,
    /// A recovery of an account at nonce 0, which has not declared its definition yet: a
    /// recovery carries no declaration, so it is never an account's first transaction.
    AccountUndeclared,
    /// The account's config in force, as the wallet last observed it, lists none of the keys
    /// the wallet holds for the account: the node would refuse what the wallet signs for it.
    /// Only a recovery, which the guardian signs, may be sent.
    NoKeyInForce,
    /// The account's config in force, as the wallet last observed it, asks for `threshold`
    /// signatures, more than 1, and the wallet signs for the account with one key: the node
    /// would refuse what it signs. Only a recovery, which the guardian signs, may be sent.
    ThresholdInForceAboveOne { threshold: u8 },
    /// The account's config in force names `named` as its guardian, which signs every transfer
    /// and a recovery, and the wallet holds no key of it: the node would refuse the order.
    GuardianNotHeld { named: Address },
    /// The account's guardian is an account of the wallet whose own config in force, as the
    /// wallet last observed it, lists none of the keys the wallet holds for it: the node would
    /// refuse the guardian's signature.
    NoGuardianKeyInForce,
    /// The account's guardian is an account of the wallet whose own config in force, as the
    /// wallet last observed it, asks for `threshold` signatures, more than 1, and the wallet
    /// signs for the guardian with one key: the node would refuse the guardian's signature.
    GuardianThresholdInForceAboveOne { threshold: u8 },
    /// A recovery of an account whose config in force names no guardian, the one signer of a
    /// recovery. Such a config has a recovery delay of "never" too.
    NoGuardian,
    /// A recovery of an account whose config in force has a recovery delay of "never": the
    /// node refuses every recovery of it.
    RecoveryOff,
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
            Self::ChangePending => write!(formatter, "the account's config change is not due"),
            Self::BalanceNotCovered => {
                write!(formatter, "the balance does not cover the transaction")
            }
            Self::GuardianUndeclared => write!(
                formatter,
                "the account's guardian has not declared its definition yet"
            ),
            Self::NoRecoveryKey => write!(formatter, "the wallet holds no recovery key"),
            Self::AccountUndeclared => {
                write!(formatter, "the account has not declared its definition yet")
            }
            Self::NoKeyInForce => write!(
                formatter,
                "the account's config in force lists no key the wallet holds"
            ),
            Self::ThresholdInForceAboveOne { threshold } => write!(
                formatter,
                "the account's config in force asks for {threshold} signatures, and the wallet \
                 signs with one key"
            ),
            Self::GuardianNotHeld { named } => write!(
                formatter,
                "the account's config in force names the guardian {named}, and the wallet holds \
                 no key of it"
            ),
            Self::NoGuardianKeyInForce => write!(
                formatter,
                "the guardian's config in force lists no key the wallet holds"
            ),
            Self::GuardianThresholdInForceAboveOne { threshold } => write!(
                formatter,
                "the guardian's config in force asks for {threshold} signatures, and the wallet \
                 signs with one key"
            ),
            Self::NoGuardian => write!(
                formatter,
                "the account's config in force names no guardian to sign a recovery"
            ),
            Self::RecoveryOff => write!(
                formatter,
                "the account's config in force has a recovery delay of never"
            ),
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
    /// Whether it is a delayed transfer: a transfer of an account whose transfers wait, so its
    /// block requests it and a later block's release phase releases or drops it.
    waits: bool,
    /// While it is confirmed and `waits`: where it stands at the tip, as the node last said.
    /// `None` while the node has said nothing of it, or that the current chain holds no
    /// request of it.
    delayed_state: Option<DelayedState>,
    /// While it has ended: its account's nonce when the wallet saw the block that ended it
    /// end it, set again when a reorg has another block end it. Its account may have used
    /// many nonces while it waited, so `keep_nonces` counts from here: a reorg that takes out
    /// only the block that ended it finds it again.
    ended_at_nonce: Option<u64>,
}

impl Sent {
    /// Whether it is a delayed transfer the chain includes that no release phase has released
    /// or dropped: its amounts are in its account's balance, promised to it.
    fn awaits_release(&self) -> bool {
        self.confirmed && self.waits && self.end().is_none()
    }

    /// The nonce from which `keep_nonces` counts, at `nonce`: its own, or the account's nonce
    /// when the wallet saw it end, whichever is later.
    fn remembered_from(&self, nonce: u64) -> u64 {
        self.ended_at_nonce
            .map_or(nonce, |ended_at| ended_at.max(nonce))
    }

    /// What became of the delayed transfer in the end, once a release phase released or
    /// dropped it. One a config change canceled has not ended until a release phase drops it:
    /// a reorg that takes out the change before then can still pay it, so its amounts stay
    /// promised.
    fn end(&self) -> Option<TransferEnd> {
        match self.delayed_state? {
            DelayedState::Waiting
            | DelayedState::Dropped {
                block_hash: None, ..
            } => None,
            DelayedState::Released { .. } => Some(TransferEnd::Released),
            DelayedState::Dropped {
                block_hash: Some(_),
                ..
            } => Some(TransferEnd::Dropped),
        }
    }
}

/// What became of a delayed transfer in the end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferEnd {
    /// Its amounts were paid.
    Released,
    /// A config change of the account canceled it, or the balance did not cover its amounts:
    /// nothing was paid. Its fee was, in the block that requested it.
    Dropped,
}

/// Why a key and a declaration do not make an account the wallet can send from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WalletAccountError {
    /// The declaration's definition does not list the hash of the key, `key_hash`.
    KeyNotInDefinition { key_hash: KeyHash },
    /// The definition asks for `threshold` signatures, and the wallet signs with one key.
    ThresholdAboveOne { threshold: u8 },
    /// The definition names `guardian`, which co-signs every transfer, and the wallet was
    /// given no key of it.
    NoGuardianKey { guardian: Address },
    /// The guardian the wallet was given, at `given`, is not the one the definition names:
    /// `named`, or none.
    NotTheGuardian {
        named: Option<Address>,
        given: Address,
    },
    /// A recovery key for an account with no guardian, the one signer of a recovery.
    RecoveryKeyWithoutGuardian,
    /// A recovery key for an account whose declared definition has a recovery delay of
    /// "never": no recovery of it is valid.
    RecoveryOff,
}

impl fmt::Display for WalletAccountError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::KeyNotInDefinition { key_hash } => write!(
                formatter,
                "the declared definition does not list the key, whose hash is {key_hash}"
            ),
            Self::ThresholdAboveOne { threshold } => write!(
                formatter,
                "the declared definition asks for {threshold} signatures, and the wallet signs \
                 with one key"
            ),
            Self::NoGuardianKey { guardian } => write!(
                formatter,
                "the declared definition names the guardian {guardian}, and the wallet holds no \
                 key of it"
            ),
            Self::NotTheGuardian {
                named: Some(named),
                given,
            } => write!(
                formatter,
                "the declared definition names the guardian {named}, not {given}"
            ),
            Self::NotTheGuardian { named: None, given } => write!(
                formatter,
                "the declared definition names no guardian, and {given} was given as one"
            ),
            Self::RecoveryKeyWithoutGuardian => {
                write!(formatter, "the account has no guardian to sign a recovery")
            }
            Self::RecoveryOff => write!(
                formatter,
                "the declared definition has a recovery delay of never"
            ),
        }
    }
}

impl std::error::Error for WalletAccountError {}

/// An account the wallet sends from: a signing key, the declaration of the account of the
/// account design that the key signs for alone, the guardian that co-signs its transfers if
/// the declaration names one, and the key a recovery by that guardian installs, if the wallet
/// holds one. The wallet signs as the account's config in force at the node's tip asks
/// ([`Wallet::observe_config`]): the guardian co-signs and recovers while that config names
/// it, and a transfer is signed by the owner alone while it names none.
pub struct WalletAccount {
    key: Arc<SigningKey>,
    declaration: AccountDeclaration,
    guardian: Option<Guardian>,
}

/// The guardian of a wallet account, as the wallet signs for it: its key, which signs alone,
/// and the definition it declares. When the guardian is not an account of the wallet, the
/// wallet does not read its config in force: it signs with this key and takes this definition
/// as that config. When it is one, the wallet signs as the guardian's own config in force asks
/// instead ([`Wallet::observe_config`]).
struct Guardian {
    key: Arc<SigningKey>,
    address: Address,
    definition: AccountDefinition,
    /// What a recovery the guardian signs does ([`Order::Recover`]); `None` when the wallet
    /// sends no recovery of the account.
    recovery: Option<Recovery>,
}

/// A recovery of a wallet account, as the wallet sends it.
struct Recovery {
    /// The key the recovery makes the account's one key.
    key: Arc<SigningKey>,
}

impl WalletAccount {
    /// The account that `declaration` declares, signed for by `key`, with no guardian.
    ///
    /// # Errors
    ///
    /// The declaration's definition does not list the key's hash, asks for more than one
    /// signature (the wallet signs with this key alone), or names a guardian, whose signature
    /// every transfer of the account needs ([`Self::with_guardian`]).
    pub fn new(
        key: impl Into<Arc<SigningKey>>,
        declaration: AccountDeclaration,
    ) -> Result<Self, WalletAccountError> {
        if let Some(guardian) = declaration.definition.guardian() {
            return Err(WalletAccountError::NoGuardianKey { guardian });
        }
        let key = key.into();
        check_signs_alone(&key, &declaration.definition)?;
        Ok(Self {
            key,
            declaration,
            guardian: None,
        })
    }

    /// The account that `declaration` declares, signed for by `key`, whose guardian is the
    /// wallet account `guardian`: its key co-signs every payment, which is signed by `both`,
    /// while the account's config in force names it. The wallet takes the definition `guardian`
    /// declares as the guardian's config in force, unless `guardian` is one of the wallet's
    /// accounts too, whose config in force the wallet observes.
    ///
    /// # Errors
    ///
    /// The declaration's definition does not list the key's hash, asks for more than one
    /// signature, or does not name `guardian`'s address as its guardian.
    pub fn with_guardian(
        key: impl Into<Arc<SigningKey>>,
        declaration: AccountDeclaration,
        guardian: &Self,
    ) -> Result<Self, WalletAccountError> {
        let given = guardian.declaration.address();
        let named = declaration.definition.guardian();
        if named != Some(given) {
            return Err(WalletAccountError::NotTheGuardian { named, given });
        }
        let key = key.into();
        check_signs_alone(&key, &declaration.definition)?;
        Ok(Self {
            key,
            declaration,
            guardian: Some(Guardian {
                key: Arc::clone(&guardian.key),
                address: given,
                definition: guardian.declaration.definition.clone(),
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
    /// [`WalletAccountError::RecoveryOff`] for one whose declared definition has a recovery
    /// delay of "never".
    pub fn with_recovery_key(
        mut self,
        recovery_key: impl Into<Arc<SigningKey>>,
    ) -> Result<Self, WalletAccountError> {
        let Some(guardian) = &mut self.guardian else {
            return Err(WalletAccountError::RecoveryKeyWithoutGuardian);
        };
        if self.declaration.definition.recovery_delay() == RecoveryDelay::Never {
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

    /// The declaration of the account: what its first action carries, and what its address
    /// under the account design is the hash of.
    pub fn declaration(&self) -> &AccountDeclaration {
        &self.declaration
    }

    /// Whether the account's transfers wait: its declaration, which the wallet never changes,
    /// has a transfer delay. One of an account without a delay pays in its block, unless an
    /// alert of one of its watchtowers is active; the wallet does not follow that wait.
    pub fn transfers_wait(&self) -> bool {
        self.declaration.definition.transfer_delay_seconds() > 0
    }
}

/// Checks that `key` signs for an account of `definition` alone: the definition lists its hash,
/// at a threshold of 1.
fn check_signs_alone(
    key: &SigningKey,
    definition: &AccountDefinition,
) -> Result<(), WalletAccountError> {
    let key_hash = key.public_key().key_hash();
    if !definition.key_hashes().contains(&key_hash) {
        return Err(WalletAccountError::KeyNotInDefinition { key_hash });
    }
    let threshold = definition.threshold();
    if threshold != 1 {
        return Err(WalletAccountError::ThresholdAboveOne { threshold });
    }
    Ok(())
}

/// One account: its key and declaration, what the node's state says about it, and what was
/// sent from it.
struct Account {
    account: WalletAccount,
    /// The address the account pays from: the address of its declaration.
    address: Address,
    /// The number of the account's guardian when the guardian is one of the wallet's accounts.
    guardian_account: Option<usize>,
    record: AccountRecord,
    sent: BTreeMap<u64, Sent>,
    /// The account's config in force at the node's tip when last observed
    /// ([`Wallet::observe_config`]), with its pending change while that change is not due;
    /// `None` until then, and while the node holds no config of the account.
    config_in_force: Option<ConfigInForce>,
}

impl Account {
    /// The definition the account's orders are signed under: that of its config in force, as
    /// the wallet last observed it.
    fn config_in_force(&self) -> &AccountDefinition {
        // The rule, not a substitute: an account the node holds no config of has declared
        // nothing, and its first transaction declares the wallet's declaration.
        self.config_in_force
            .as_ref()
            .map_or(&self.account.declaration.definition, |config| {
                &config.definition
            })
    }

    /// The key that signs for the account alone under its config in force: its declared key
    /// or its recovery key, whichever that config lists, the declared key first.
    ///
    /// # Errors
    ///
    /// [`NoSoleKey`] when the config asks for more than one signature, or lists neither key.
    fn key_in_force(&self) -> Result<&Arc<SigningKey>, NoSoleKey> {
        let definition = self.config_in_force();
        let threshold = definition.threshold();
        if threshold != 1 {
            return Err(NoSoleKey::ThresholdAboveOne { threshold });
        }
        let recovery_key = self
            .account
            .guardian
            .as_ref()
            .and_then(|guardian| Some(&guardian.recovery.as_ref()?.key));
        core::iter::once(&self.account.key)
            .chain(recovery_key)
            .find(|key| {
                definition
                    .key_hashes()
                    .contains(&key.public_key().key_hash())
            })
            .ok_or(NoSoleKey::NotListed)
    }

    /// [`Self::key_in_force`], for the account's own signature.
    ///
    /// # Errors
    ///
    /// [`OrderError::ThresholdInForceAboveOne`] when the account's config in force asks for
    /// more than one signature, and [`OrderError::NoKeyInForce`] when it lists neither key.
    fn owner_key(&self) -> Result<&Arc<SigningKey>, OrderError> {
        self.key_in_force()
            .map_err(|no_sole_key| match no_sole_key {
                NoSoleKey::ThresholdAboveOne { threshold } => {
                    OrderError::ThresholdInForceAboveOne { threshold }
                }
                NoSoleKey::NotListed => OrderError::NoKeyInForce,
            })
    }
}

/// Why no key the wallet holds for an account signs for it alone under its config in force
/// ([`Account::key_in_force`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NoSoleKey {
    /// The config asks for `threshold` signatures, more than 1.
    ThresholdAboveOne { threshold: u8 },
    /// The config lists none of the keys the wallet holds for the account.
    NotListed,
}

/// The guardian that signs an order of an account, as the account's config in force names it:
/// the key the wallet signs for it with, and the definition the node checks that key under,
/// whose threshold the gas counts.
struct GuardianSigner<'a> {
    key: &'a Arc<SigningKey>,
    definition: &'a AccountDefinition,
}

/// An order the wallet agreed to send, before its signature. Signing takes long
/// under the hash-based schemes, so it is done on this value, away from the wallet.
pub struct UnsignedOrder {
    body: ActionBody,
    /// The sum of the order's transfer amounts; zero for a change.
    amounts: Amount,
    signers: OrderSigners,
}

/// The keys that sign an order, one per signature of its body's signer set.
enum OrderSigners {
    /// [`SignerSet::Owner`]: the account's key that its config in force lists.
    Owner(Arc<SigningKey>),
    /// [`SignerSet::Both`]: that key, and the guardian's.
    Both {
        owner: Arc<SigningKey>,
        guardian: Arc<SigningKey>,
    },
    /// [`SignerSet::Guardian`]: the guardian's key alone, for a recovery.
    Guardian(Arc<SigningKey>),
}

impl OrderSigners {
    /// The signer set whose signatures these keys make.
    const fn signer_set(&self) -> SignerSet {
        match self {
            Self::Owner(_) => SignerSet::Owner,
            Self::Both { .. } => SignerSet::Both,
            Self::Guardian(_) => SignerSet::Guardian,
        }
    }
}

/// A signed order, with the nonce of its account that it was signed at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedOrder {
    pub transaction: Transaction,
    pub nonce: Nonce,
    /// The sum of the order's transfer amounts; zero for a change.
    amounts: Amount,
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
        let tx_id = self.body.action_hash();
        let authorization = match self.signers {
            OrderSigners::Owner(owner) => AccountAuthorization::Owner(owner.authorize_tx(&tx_id)?),
            OrderSigners::Both { owner, guardian } => AccountAuthorization::Both {
                owner: owner.authorize_tx(&tx_id)?,
                custody: guardian.authorize_tx(&tx_id)?,
            },
            OrderSigners::Guardian(guardian) => {
                AccountAuthorization::Guardian(guardian.authorize_tx(&tx_id)?)
            }
        };
        let nonce = self.body.nonce;
        Ok(SignedOrder {
            transaction: Transaction::Action {
                body: Box::new(self.body),
                authorization,
            },
            nonce,
            amounts: self.amounts,
        })
    }
}

/// The wallet's figures.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WalletStats {
    pub num_accounts: usize,
    /// The sum of the accounts' balances at the node's tip.
    pub balance: u128,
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
    /// A wallet over `accounts`, numbered in that order. Every account starts with the record
    /// of an address the state does not know; [`Self::observe`] sets the real one.
    pub fn new(accounts: impl IntoIterator<Item = WalletAccount>, config: WalletConfig) -> Self {
        let accounts: Vec<WalletAccount> = accounts.into_iter().collect();
        let addresses: Vec<Address> = accounts
            .iter()
            .map(|account| account.declaration.address())
            .collect();
        let accounts = accounts
            .into_iter()
            .zip(&addresses)
            .map(|(account, address)| Account {
                address: *address,
                guardian_account: account.guardian.as_ref().and_then(|guardian| {
                    addresses
                        .iter()
                        .position(|address| *address == guardian.address)
                }),
                account,
                record: AccountRecord::default(),
                sent: BTreeMap::new(),
                config_in_force: None,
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
        !account.sent.contains_key(&*account.record.nonce)
    }

    /// Whether account `account` may send an order now: it is idle, the guardian its config in
    /// force names, if any, has declared its definition, that config has no pending change
    /// that is not due ([`Self::observe_config`]), and it is not overdrawn.
    pub fn may_send(&self, account: usize) -> bool {
        self.is_idle(account)
            && self.guardian_declared(account)
            && !self.change_pending(account)
            && !self.overdrawn(account)
    }

    /// The sum of the amounts of account `account`'s delayed transfers that await their
    /// release: still in its balance, and promised to them. `None` if it does not fit a
    /// `u128`.
    fn promised(&self, account: usize) -> Option<u128> {
        self.accounts[account]
            .sent
            .values()
            .filter(|sent| sent.awaits_release())
            .try_fold(0u128, |sum, sent| sum.checked_add(*sent.amounts))
    }

    /// Whether the amounts promised to account `account`'s delayed transfers are above its
    /// balance, or above any `u128`: an overdraft ([`Order::Overdraw`]) spent them, and the
    /// account has not received enough since to cover them. No order of the account's is
    /// covered until they end or its balance covers them again.
    fn overdrawn(&self, account: usize) -> bool {
        self.promised(account)
            .is_none_or(|promised| promised > *self.accounts[account].record.balance)
    }

    /// Whether the config in force of account `account` at the node's tip, as last observed
    /// ([`Self::observe_config`]), has a pending change that is not due: the node refuses the
    /// account's transfers while it does, whoever sent the change and whatever holds it, its
    /// own due time or an alert. False until the wallet observes a config of the account, and
    /// while the node holds none: an account that set no definition has no pending change.
    fn change_pending(&self, account: usize) -> bool {
        self.accounts[account]
            .config_in_force
            .as_ref()
            .is_some_and(|config| config.pending_change.is_some())
    }

    /// Whether the guardian that the config in force of account `account` names has declared
    /// its definition, which the node checks the guardian's signature against. A guardian that
    /// is an account of the wallet has declared once its observed nonce is past 0, since an
    /// account's first transaction carries its declaration. True of an account whose config in
    /// force names no guardian, and of one whose guardian is not an account of the wallet: the
    /// wallet does not read its record.
    fn guardian_declared(&self, account: usize) -> bool {
        let entry = &self.accounts[account];
        let named = entry.config_in_force().guardian();
        entry
            .guardian_account
            .filter(|guardian| named == Some(self.accounts[*guardian].address))
            .is_none_or(|guardian| *self.accounts[guardian].record.nonce > 0)
    }

    /// The guardian that signs for account `account`, with its owner or alone: the one the
    /// account's config in force, as last observed, names; `None` when that config names none.
    /// A guardian that is an account of the wallet signs with the key its own config in force
    /// lists ([`Account::key_in_force`]), under that config. One that is not signs with the
    /// key the wallet was given, under the definition it declares
    /// ([`WalletAccount::with_guardian`]).
    ///
    /// # Errors
    ///
    /// [`OrderError::GuardianNotHeld`] when the config names a guardian the wallet holds no key
    /// of. When the guardian is an account of the wallet:
    /// [`OrderError::GuardianThresholdInForceAboveOne`] when its own config in force asks for
    /// more than one signature, and [`OrderError::NoGuardianKeyInForce`] when that config lists
    /// none of its keys.
    fn guardian_signer(&self, account: usize) -> Result<Option<GuardianSigner<'_>>, OrderError> {
        let entry = &self.accounts[account];
        let Some(named) = entry.config_in_force().guardian() else {
            return Ok(None);
        };
        let guardian = entry
            .account
            .guardian
            .as_ref()
            .filter(|guardian| guardian.address == named)
            .ok_or(OrderError::GuardianNotHeld { named })?;
        let Some(guardian_account) = entry.guardian_account else {
            return Ok(Some(GuardianSigner {
                key: &guardian.key,
                definition: &guardian.definition,
            }));
        };
        let guardian_entry = &self.accounts[guardian_account];
        let key = guardian_entry
            .key_in_force()
            .map_err(|no_sole_key| match no_sole_key {
                NoSoleKey::ThresholdAboveOne { threshold } => {
                    OrderError::GuardianThresholdInForceAboveOne { threshold }
                }
                NoSoleKey::NotListed => OrderError::NoGuardianKeyInForce,
            })?;
        Ok(Some(GuardianSigner {
            key,
            definition: guardian_entry.config_in_force(),
        }))
    }

    /// Takes in the account's record at the node's tip, read at `now` in seconds. A nonce past
    /// a sent transaction confirms it; a nonce back at or before one that was confirmed means
    /// a reorg took it out of the chain, and it is pending again. Whether a change holds the
    /// account is not the record's to say but its config in force's, which the caller passes
    /// in with [`Self::observe_config`], read from the same tip.
    pub fn observe(&mut self, account: usize, record: AccountRecord, now: u64) {
        let keep_nonces = self.config.keep_nonces;
        let state_nonce = *record.nonce;
        let entry = &mut self.accounts[account];
        for (nonce, sent) in &mut entry.sent {
            let included = *nonce < state_nonce;
            if included && !sent.confirmed {
                sent.confirmed = true;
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
            sent.remembered_from(*nonce).saturating_add(keep_nonces) >= state_nonce
                || sent.awaits_release()
        });
        entry.record = record;
    }

    /// Takes in the config in force of account `account` at the node's tip, as the node shows
    /// it (`ConfigAtTip::in_force` of `Node::account_config`): `None` for an account that has
    /// not declared its definition yet, whose first transaction declares the wallet's
    /// declaration.
    ///
    /// The wallet signs the account's orders with whichever of its keys that config's
    /// definition lists, so a recovery in force has them signed with the recovery key, and a
    /// reorg that takes the recovery out has them signed with the declared key again. While
    /// the config has a pending change that is not due (`ConfigInForce::pending_change`), the
    /// node refuses the account's transfers, and the wallet sends nothing from the account
    /// ([`OrderError::ChangePending`]): a change it sent or not, held by its own due time or by
    /// an alert. The next config the node shows says when that ends, or, after a reorg, that
    /// a change holds the account again.
    pub fn observe_config(&mut self, account: usize, config_in_force: Option<ConfigInForce>) {
        self.accounts[account].config_in_force = config_in_force;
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
    /// The account is not idle, the guardian its config in force names has not declared its
    /// definition, that config has a pending change that is not due
    /// ([`OrderError::ChangePending`]), or its balance does not cover the order. For an
    /// overdraft: its balance does not cover the most the transfer can cost in fees and an
    /// amount of 1. For a recovery: the wallet holds no recovery key of the account
    /// ([`OrderError::NoRecoveryKey`]), the account is at nonce 0
    /// ([`OrderError::AccountUndeclared`]), or its config in force names no guardian
    /// ([`OrderError::NoGuardian`]) or has a recovery delay of "never"
    /// ([`OrderError::RecoveryOff`]). For every other order: the account's config in force
    /// asks for more than one signature ([`OrderError::ThresholdInForceAboveOne`]) or lists
    /// none of its keys ([`OrderError::NoKeyInForce`]). For a transfer or a recovery, which
    /// the guardian signs: that config names a guardian the wallet holds no key of
    /// ([`OrderError::GuardianNotHeld`]), or one of the wallet's accounts whose own config in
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
        if !self.guardian_declared(account) {
            return Err(OrderError::GuardianUndeclared);
        }
        if self.change_pending(account) {
            return Err(OrderError::ChangePending);
        }
        let entry = &self.accounts[account];
        let nonce = entry.record.nonce;
        let declaration = &entry.account.declaration;
        let order = order.into();
        let overdraws = matches!(order, Order::Overdraw { .. });
        // Who signs, and the signatures the state asks of it, which gas counts: the account's
        // threshold under its config in force, one since the wallet signs with one key, unless
        // the guardian signs alone, and the guardian's own when it signs.
        let in_force = entry.config_in_force();
        let owner_alone = || -> Result<(OrderSigners, NumRequiredSignatures), OrderError> {
            Ok((
                OrderSigners::Owner(Arc::clone(entry.owner_key()?)),
                num_required_signatures(Some(in_force), None),
            ))
        };
        // A transfer is signed by both while the account's config in force names a guardian,
        // and by the owner alone while it names none, as the node allows.
        let transfer_signers = || match self.guardian_signer(account)? {
            None => owner_alone(),
            Some(guardian) => Ok((
                OrderSigners::Both {
                    owner: Arc::clone(entry.owner_key()?),
                    guardian: Arc::clone(guardian.key),
                },
                num_required_signatures(Some(in_force), Some(guardian.definition)),
            )),
        };
        let (action, amounts, price, priority, signing) = match order {
            Order::Pay(payment) => {
                let amounts = total_amount(payment.transfers.as_slice())
                    .ok_or(OrderError::BalanceNotCovered)?;
                (
                    Action::Transfers(payment.transfers),
                    amounts,
                    payment.price,
                    payment.priority,
                    transfer_signers()?,
                )
            }
            // A change is signed by the owner alone.
            Order::Cancel { price, priority } => (
                Action::ChangeDefinition(DefinitionChange::default()),
                Amount(0),
                price,
                priority,
                owner_alone()?,
            ),
            // A stand-in amount of 1: the amount is set once the most the transfer can cost in
            // fees is known.
            Order::Overdraw { price, priority } => (
                Action::Transfers(one_transfer(entry.address, Amount(1))),
                Amount(1),
                price,
                priority,
                transfer_signers()?,
            ),
            // A recovery is signed by the guardian alone: the one the account's config in force
            // names, under that config's recovery delay.
            Order::Recover { price, priority } => {
                let recovery = entry
                    .account
                    .guardian
                    .as_ref()
                    .and_then(|guardian| guardian.recovery.as_ref())
                    .ok_or(OrderError::NoRecoveryKey)?;
                if *nonce == 0 {
                    return Err(OrderError::AccountUndeclared);
                }
                let guardian = self
                    .guardian_signer(account)?
                    .ok_or(OrderError::NoGuardian)?;
                if in_force.recovery_delay() == RecoveryDelay::Never {
                    return Err(OrderError::RecoveryOff);
                }
                let change = DefinitionChange {
                    key_hashes: Some(
                        BoundedVec::new(vec![recovery.key.public_key().key_hash()])
                            .expect("one key hash is within `MAX_KEYS`"),
                    ),
                    threshold: Some(1),
                    ..DefinitionChange::default()
                };
                (
                    Action::ChangeDefinition(change),
                    Amount(0),
                    price,
                    priority,
                    (
                        OrderSigners::Guardian(Arc::clone(guardian.key)),
                        num_required_signatures(None, Some(guardian.definition)),
                    ),
                )
            }
        };
        let (signers, num_signatures) = signing;
        let mut body = ActionBody {
            version: TransactionVersion::V1,
            network: self.config.network,
            sender: entry.address,
            nonce,
            price,
            priority,
            signer_set: signers.signer_set(),
            // An account's first transaction declares it; no later one does.
            declaration: (*nonce == 0).then(|| declaration.clone()),
            action,
        };
        // The wallet does not know which recipients have a record: it budgets for all of
        // them being new, which is the most the gas can be.
        let max_gas = action_max_gas(&body, num_signatures);
        let (amounts, promised) = if overdraws {
            // The body's encoding is fixed-width, so its gas does not depend on the amount:
            // the stand-in's most is the transfer's. The overdraft is meant to spend the
            // amounts promised to the account's waiting transfers.
            let most_fees = max_fee(max_gas, price).ok_or(OrderError::BalanceNotCovered)?;
            let amount = entry
                .record
                .balance
                .checked_sub(*most_fees)
                .filter(|amount| *amount > 0)
                .ok_or(OrderError::BalanceNotCovered)?;
            body.action = Action::Transfers(one_transfer(entry.address, Amount(amount)));
            (Amount(amount), Some(0))
        } else {
            // The amounts of the account's delayed transfers that await their release are
            // still in its balance: they are promised, and the order may not spend them.
            (amounts, self.promised(account))
        };
        let needed = action_max_cost(&body, max_gas)
            .zip(promised)
            .and_then(|(max_cost, promised)| max_cost.checked_add(promised));
        match needed {
            Some(needed) if needed <= *entry.record.balance => {}
            _ => return Err(OrderError::BalanceNotCovered),
        }
        Ok(UnsignedOrder {
            body,
            amounts,
            signers,
        })
    }

    /// Records `signed`, signed from a [`Self::prepare`] of `account`, as sent at `now`.
    pub fn record_sent(&mut self, account: usize, signed: SignedOrder, now: u64) {
        let nonce = *signed.nonce;
        let is_transfer = matches!(
            signed.transaction.action_body().action,
            Action::Transfers(_)
        );
        let sent = Sent {
            transaction: signed.transaction,
            amounts: signed.amounts,
            first_sent: now,
            last_broadcast: now,
            confirmed: false,
            inclusion_timed: false,
            waits: is_transfer && self.accounts[account].account.transfers_wait(),
            delayed_state: None,
            ended_at_nonce: None,
        };
        if self.accounts[account].sent.insert(nonce, sent).is_none() {
            self.sent += 1;
        }
    }

    /// The delayed transfers to ask the node about ([`Self::observe_release`]), each with its
    /// account and nonce: every one the chain includes that the wallet remembers, released or
    /// dropped ones too, since a reorg can take out the block that released or dropped one.
    pub fn followed_transfers(&self) -> Vec<(usize, Nonce, TxHash)> {
        self.accounts
            .iter()
            .enumerate()
            .flat_map(|(index, account)| {
                account
                    .sent
                    .iter()
                    .filter(|(_, sent)| sent.confirmed && sent.waits)
                    .map(move |(nonce, sent)| (index, Nonce(*nonce), sent.transaction.tx_hash()))
            })
            .collect()
    }

    /// Takes in what the node says of the delayed transfer sent from `account` at `nonce`:
    /// `status`, where it stands at the tip by the node's status index (`Node::delayed_status`).
    /// With `None`, the current chain holds no request of it, as for a moment after a reorg,
    /// and it waits again. Returns how the transfer ended if it just did: released or dropped
    /// now, and not when the wallet last looked. Nothing changes for a transaction that is not
    /// a confirmed delayed transfer.
    pub fn observe_release(
        &mut self,
        account: usize,
        nonce: Nonce,
        status: Option<DelayedStatus>,
    ) -> Option<TransferEnd> {
        let state_nonce = *self.accounts[account].record.nonce;
        let sent = self.accounts[account].sent.get_mut(&*nonce)?;
        if !(sent.confirmed && sent.waits) {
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
        if self.accounts[account].sent.remove(&*nonce).is_some() {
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
            let Some(sent) = account.sent.get_mut(&*account.record.nonce) else {
                continue;
            };
            if sent.last_broadcast.saturating_add(after) <= now {
                sent.last_broadcast = now;
                due.push((index, sent.transaction.clone()));
            }
        }
        self.rebroadcasts += due.len() as u64;
        due
    }

    /// Makes every pending transaction due for [`Self::due_rebroadcasts`] now: for when a peer
    /// connected that has not heard of them.
    pub fn announce_pending_again(&mut self) {
        for account in &mut self.accounts {
            if let Some(sent) = account.sent.get_mut(&*account.record.nonce) {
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
            balance: self.accounts.iter().fold(0u128, |sum, account| {
                sum.saturating_add(*account.record.balance)
            }),
            sent: self.sent,
            confirmed: self.confirmed,
            pending: self
                .accounts
                .iter()
                .filter(|account| account.sent.contains_key(&*account.record.nonce))
                .count() as u64,
            rebroadcasts: self.rebroadcasts,
            reverted: self.reverted,
            waiting: self
                .accounts
                .iter()
                .flat_map(|account| account.sent.values())
                .filter(|sent| sent.awaits_release())
                .count() as u64,
            released: self.released,
            dropped: self.dropped,
        }
    }
}

/// One transfer of `amount` to `recipient`.
fn one_transfer(recipient: Address, amount: Amount) -> Transfers {
    Transfers::new(vec![Transfer { recipient, amount }]).expect("one transfer is within the limit")
}

#[cfg(test)]
#[path = "wallet_test.rs"]
mod tests;
