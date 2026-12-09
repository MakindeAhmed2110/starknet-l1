//! The wallet's accounts and the transactions it sent, without I/O.
//!
//! The caller feeds it the timestamp of the node's tip ([`Wallet::observe_tip`]), what the
//! node's state says about each account ([`Wallet::observe`]) and what the node's release log
//! says about each delayed transfer it follows ([`Wallet::observe_release`]), and asks it to
//! pay, to cancel an account's delayed transfers or to overdraw it ([`Wallet::pay`] with an
//! [`Order`]), and
//! which transactions to announce again ([`Wallet::due_rebroadcasts`]). Time is passed in as
//! seconds, so it is deterministic.

use core::fmt;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use ledger_core::transaction::total_amount;
use ledger_core::transaction_kinds::Transaction;
use ledger_core::{
    AccountAuthorization, AccountDeclaration, AccountDefinition, AccountRecord, Action, ActionBody,
    Address, Amount, DefinitionChange, KeyHash, NetworkId, Nonce, SignerSet, SigningError,
    SigningKey, TransactionVersion, Transfer, Transfers, TxHash, action_max_cost, action_max_gas,
    max_fee, num_required_signatures,
};
use starknet_pq_metrics::histogram::Histogram;
use starknet_pq_p2p::hash::BlockHash;
use starknet_pq_p2p::release_log::LoggedRelease;
use starknet_pq_p2p::release_outcome::ReleaseEffect;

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
    /// refuses the account's transfers until the change is due, an owner delay after its
    /// block, and the wallet sends nothing from the account until then.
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
}

impl From<Payment> for Order {
    fn from(payment: Payment) -> Self {
        Self::Pay(payment)
    }
}

/// Why the wallet did not send a payment or a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PayError {
    /// The account's transaction at its current nonce is not included yet: an account has a
    /// single live transaction.
    Busy,
    /// A change the wallet sent from the account is not due yet, by the timestamp of the
    /// node's tip: the node refuses the account's transfers until it is.
    ChangePending,
    /// The balance does not cover the most the transaction can cost on top of the amounts of
    /// the account's delayed transfers that await their release.
    BalanceNotCovered,
    /// The account's guardian is an account of the wallet that has not declared its definition
    /// yet. The node checks the guardian's signature against that definition, and refuses the
    /// payment until a block includes the guardian's first transaction, which declares it.
    GuardianUndeclared,
    /// The scheme's signing failed.
    Signing,
}

impl fmt::Display for PayError {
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
            Self::Signing => write!(formatter, "signing failed"),
        }
    }
}

impl std::error::Error for PayError {}

impl From<SigningError> for PayError {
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
    /// While it is confirmed and `waits`: what the last release phase that examined it did,
    /// with that phase's block, by the node's release log. `None` while none has.
    last_release: Option<LoggedRelease>,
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
    /// dropped it.
    fn end(&self) -> Option<TransferEnd> {
        match self.last_release?.effect {
            ReleaseEffect::Released => Some(TransferEnd::Released),
            ReleaseEffect::DroppedCanceled | ReleaseEffect::DroppedInsufficientFunds => {
                Some(TransferEnd::Dropped)
            }
            ReleaseEffect::Rescheduled { .. } => None,
        }
    }

    /// The block whose release phase released or dropped it, once one did.
    fn end_block(&self) -> Option<BlockHash> {
        self.end()?;
        self.last_release.map(|release| release.block_hash)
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

/// Why a key and a declaration do not make an account the wallet can pay from.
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
        }
    }
}

impl std::error::Error for WalletAccountError {}

/// An account the wallet pays from: a signing key, the declaration of the account of the
/// account design that the key signs for alone, and the guardian that co-signs its transfers
/// if the declaration names one.
pub struct WalletAccount {
    key: Arc<SigningKey>,
    declaration: AccountDeclaration,
    guardian: Option<Guardian>,
}

/// The guardian of a wallet account, as the wallet signs for it: its key, which signs alone,
/// and the definition it declares, which the wallet takes as its config in force.
struct Guardian {
    key: Arc<SigningKey>,
    address: Address,
    definition: AccountDefinition,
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
    /// wallet account `guardian`: its key co-signs every payment, which is signed by `both`.
    /// The wallet takes the definition `guardian` declares as the guardian's config in force.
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
            }),
        })
    }

    /// The account's signing key.
    pub fn key(&self) -> &SigningKey {
        &self.key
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
    /// The last change the wallet saw included from the account, while the account's nonce
    /// is past it.
    included_change: Option<IncludedChange>,
}

/// A change the wallet sent from an account, in the chain.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct IncludedChange {
    /// The change's nonce. The account's nonce back at or before it means a reorg took the
    /// change out, whether the wallet still remembers the change or not.
    nonce: u64,
    /// The tip timestamp from which the wallet takes the change to be due: the timestamp of
    /// the tip it was first seen in plus the account's owner delay. That tip's block is the
    /// change's or a later one, so the change is due by then on a network whose time grid is
    /// one second; on a coarser grid the node may refuse a transfer a little longer, and the
    /// wallet sends it again.
    due: u64,
}

/// A payment or a change the wallet agreed to send, before its signature. Signing takes long
/// under the hash-based schemes, so it is done on this value, away from the wallet.
pub struct UnsignedPayment {
    body: ActionBody,
    /// The sum of the payment's amounts; zero for a change.
    amounts: Amount,
    key: Arc<SigningKey>,
    /// The guardian's key, which co-signs a body signed by `both`.
    guardian_key: Option<Arc<SigningKey>>,
}

/// A signed payment or change, with the nonce of its account that it was signed at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedPayment {
    pub transaction: Transaction,
    pub nonce: Nonce,
    /// The sum of the payment's amounts; zero for a change.
    amounts: Amount,
}

impl UnsignedPayment {
    /// Signs the payment or the change with its account's key, and with its guardian's when
    /// the guardian co-signs it: a transfer of an account that has one.
    ///
    /// # Errors
    ///
    /// The scheme's signing failed.
    pub fn sign(self) -> Result<SignedPayment, PayError> {
        let tx_id = self.body.action_hash();
        let owner = self.key.authorize_tx(&tx_id)?;
        let custody = self
            .guardian_key
            .map(|guardian_key| guardian_key.authorize_tx(&tx_id))
            .transpose()?;
        let nonce = self.body.nonce;
        Ok(SignedPayment {
            transaction: Transaction::Action {
                body: Box::new(self.body),
                authorization: AccountAuthorization { owner, custody },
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
    /// The timestamp of the node's tip when last observed, in seconds; 0 until then.
    tip_timestamp: u64,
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
                included_change: None,
            })
            .collect();
        Self {
            config,
            accounts,
            tip_timestamp: 0,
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

    /// Whether account `account` can pay now: it is idle, its guardian, if it has one, has
    /// declared its definition, no change the wallet sent from it is pending, and it is not
    /// overdrawn.
    pub fn may_pay(&self, account: usize) -> bool {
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

    /// Whether a change the wallet sent from account `account` is in the chain and not due by
    /// the timestamp of the node's tip ([`IncludedChange::due`]).
    fn change_pending(&self, account: usize) -> bool {
        self.accounts[account]
            .included_change
            .is_some_and(|change| self.tip_timestamp < change.due)
    }

    /// Takes in the timestamp of the node's tip, in seconds, read after the account records
    /// that [`Self::observe`] then takes in: a change those records show included is in that
    /// tip's block or an earlier one, whose timestamp is not later.
    pub fn observe_tip(&mut self, timestamp: u64) {
        self.tip_timestamp = timestamp;
    }

    /// Whether the guardian of account `account` has declared its definition, which the node
    /// checks the guardian's signature against. A guardian that is an account of the wallet
    /// has declared once its observed nonce is past 0, since an account's first transaction
    /// carries its declaration. True of an account with no guardian, and of one whose guardian
    /// is not an account of the wallet: the wallet does not read its record.
    fn guardian_declared(&self, account: usize) -> bool {
        self.accounts[account]
            .guardian_account
            .is_none_or(|guardian| *self.accounts[guardian].record.nonce > 0)
    }

    /// Takes in the account's record at the node's tip, read at `now` in seconds. A nonce past
    /// a sent transaction confirms it; a nonce back at or before one that was confirmed means
    /// a reorg took it out of the chain, and it is pending again.
    pub fn observe(&mut self, account: usize, record: AccountRecord, now: u64) {
        let keep_nonces = self.config.keep_nonces;
        let state_nonce = *record.nonce;
        let entry = &mut self.accounts[account];
        let owner_delay_seconds = entry.account.declaration.definition.owner_delay_seconds();
        if entry
            .included_change
            .is_some_and(|change| state_nonce <= change.nonce)
        {
            // A reorg took the change out: it is pending in no block, and the account's nonce
            // is back at or before it, so the wallet sends it again first.
            entry.included_change = None;
        }
        for (nonce, sent) in &mut entry.sent {
            let included = *nonce < state_nonce;
            let is_change = matches!(
                sent.transaction.action_body().action,
                Action::ChangeDefinition(_)
            );
            if included && !sent.confirmed {
                sent.confirmed = true;
                self.confirmed += 1;
                if is_change {
                    entry.included_change = Some(IncludedChange {
                        nonce: *nonce,
                        // A local deadline of the wallet's, which decides nothing on the
                        // chain: it saturates rather than overflows on a node whose tip is
                        // near `u64::MAX`.
                        due: self.tip_timestamp.saturating_add(owner_delay_seconds),
                    });
                }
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
                sent.last_release = None;
                sent.ended_at_nonce = None;
            }
        }
        entry.sent.retain(|nonce, sent| {
            sent.remembered_from(*nonce).saturating_add(keep_nonces) >= state_nonce
                || sent.awaits_release()
        });
        entry.record = record;
    }

    /// Signs `order` from account `account` at its current nonce and records it as sent at
    /// `now`: [`Self::prepare`], [`UnsignedPayment::sign`] and [`Self::record_sent`] in one
    /// call. The caller hands the transaction to the node.
    ///
    /// # Errors
    ///
    /// As [`Self::prepare`], or signing failed.
    pub fn pay(
        &mut self,
        account: usize,
        order: impl Into<Order>,
        now: u64,
    ) -> Result<Transaction, PayError> {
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
    /// The account is not idle, its guardian has not declared its definition, a change the
    /// wallet sent from it is pending, or its balance does not cover the order. For an
    /// overdraft: its balance does not cover the most the transfer can cost in fees and an
    /// amount of 1.
    pub fn prepare(
        &self,
        account: usize,
        order: impl Into<Order>,
    ) -> Result<UnsignedPayment, PayError> {
        if !self.is_idle(account) {
            return Err(PayError::Busy);
        }
        if !self.guardian_declared(account) {
            return Err(PayError::GuardianUndeclared);
        }
        if self.change_pending(account) {
            return Err(PayError::ChangePending);
        }
        let entry = &self.accounts[account];
        let nonce = entry.record.nonce;
        let declaration = &entry.account.declaration;
        let order = order.into();
        let overdraws = matches!(order, Order::Overdraw { .. });
        // On an account with a guardian, a transfer is signed by both. A change is signed by
        // the owner alone, and waits the owner delay.
        let (action, amounts, price, priority, co_signer) = match order {
            Order::Pay(payment) => {
                let amounts = total_amount(payment.transfers.as_slice())
                    .ok_or(PayError::BalanceNotCovered)?;
                (
                    Action::Transfers(payment.transfers),
                    amounts,
                    payment.price,
                    payment.priority,
                    entry.account.guardian.as_ref(),
                )
            }
            Order::Cancel { price, priority } => (
                Action::ChangeDefinition(DefinitionChange::default()),
                Amount(0),
                price,
                priority,
                None,
            ),
            // A stand-in amount of 1: the amount is set once the most the transfer can cost in
            // fees is known.
            Order::Overdraw { price, priority } => (
                Action::Transfers(one_transfer(entry.address, Amount(1))),
                Amount(1),
                price,
                priority,
                entry.account.guardian.as_ref(),
            ),
        };
        let mut body = ActionBody {
            version: TransactionVersion::V1,
            network: self.config.network,
            sender: entry.address,
            nonce,
            price,
            priority,
            signer_set: if co_signer.is_some() {
                SignerSet::Both
            } else {
                SignerSet::Owner
            },
            // An account's first transaction declares it; no later one does.
            declaration: (*nonce == 0).then(|| declaration.clone()),
            action,
        };
        // The wallet does not know which recipients have a record: it budgets for all of
        // them being new, which is the most the gas can be. The account is under its
        // declaration, which a change of the wallet's leaves as it is: one signature, and one
        // of its guardian's when the guardian co-signs.
        let max_gas = action_max_gas(
            &body,
            num_required_signatures(
                &declaration.definition,
                co_signer.map(|guardian| &guardian.definition),
            ),
        );
        let (amounts, promised) = if overdraws {
            // The body's encoding is fixed-width, so its gas does not depend on the amount:
            // the stand-in's most is the transfer's. The overdraft is meant to spend the
            // amounts promised to the account's waiting transfers.
            let most_fees = max_fee(max_gas, price).ok_or(PayError::BalanceNotCovered)?;
            let amount = entry
                .record
                .balance
                .checked_sub(*most_fees)
                .filter(|amount| *amount > 0)
                .ok_or(PayError::BalanceNotCovered)?;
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
            _ => return Err(PayError::BalanceNotCovered),
        }
        Ok(UnsignedPayment {
            body,
            amounts,
            key: Arc::clone(&entry.account.key),
            guardian_key: co_signer.map(|guardian| Arc::clone(&guardian.key)),
        })
    }

    /// Records `signed`, signed from a [`Self::prepare`] of `account`, as sent at `now`.
    pub fn record_sent(&mut self, account: usize, signed: SignedPayment, now: u64) {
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
            last_release: None,
            ended_at_nonce: None,
        };
        if self.accounts[account].sent.insert(nonce, sent).is_none() {
            self.sent += 1;
        }
    }

    /// The delayed transfers to ask the node's release log about, each with its account and
    /// nonce: every one the chain includes that the wallet remembers, released or dropped
    /// ones too, since a reorg can take out the block that released or dropped one.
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
    /// `last_release`, the last outcome of a release phase that examined it by the node's
    /// release log, and `end_on_chain`, whether the block the wallet saw it released or
    /// dropped in is still on the node's current chain ([`Self::end_block`]). With no outcome
    /// logged, the transfer waits again, unless that block is on the chain: the log answers
    /// for the top blocks of the chain only, and the end stands below them. Returns how the
    /// transfer ended if it just did: released or dropped now, and not when the wallet last
    /// looked. Nothing changes for a transaction that is not a confirmed delayed transfer.
    pub fn observe_release(
        &mut self,
        account: usize,
        nonce: Nonce,
        last_release: Option<LoggedRelease>,
        end_on_chain: bool,
    ) -> Option<TransferEnd> {
        let state_nonce = *self.accounts[account].record.nonce;
        let sent = self.accounts[account].sent.get_mut(&*nonce)?;
        if !(sent.confirmed && sent.waits) {
            return None;
        }
        if last_release.is_none() && end_on_chain && sent.end().is_some() {
            return None;
        }
        let end_before = sent.end();
        let end_block_before = sent.end_block();
        sent.last_release = last_release;
        let end_now = sent.end();
        if sent.end_block() != end_block_before {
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

    /// The block whose release phase released or dropped the delayed transfer sent from
    /// `account` at `nonce`, as the wallet last saw: `None` while it waits, and for a
    /// transaction that is not a confirmed delayed transfer.
    pub fn end_block(&self, account: usize, nonce: Nonce) -> Option<BlockHash> {
        self.accounts[account].sent.get(&*nonce)?.end_block()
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
