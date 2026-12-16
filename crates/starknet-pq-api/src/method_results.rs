//! What the methods return, as JSON: field names in snake case, hashes and addresses as hex,
//! amounts and prices as decimal strings.

use ledger_core::{
    AlertDelays, AlertLevel, Encode, GasPrice, KeyHash, Metadata, TransactionVersion, due,
};
use serde::Serialize;
use starknet_pq_net::service::{AccountAtTip, BlockContents, BlockParts, TipWithHeader, TxStatus};
use starknet_pq_p2p::hash::{Address, TxHash};
use starknet_pq_p2p::release_outcome::{ReleaseEffect, ReleaseListEntry};
use starknet_pq_p2p::storage::{AccountRecord, ChainTip};
use starknet_pq_p2p::transaction::{Action, Nonce, TransactionBody, Transfer};
use starknet_pq_p2p::transfer_status::{DelayedState, DelayedStatus, DropReason, TransferEffect};
use starknet_pq_p2p::tx_list_entry::TxListEntry;
use starknet_pq_p2p::tx_placement::TxPlacement;
use starknet_pq_p2p::units::Height;

use starknet_pq_pow::aux_pow::AuxPow;

use crate::api_error::ApiError;
use crate::config_result::ConfigResult;
use crate::hex_param::to_hex;
use crate::network_info::DelayParamsInfo;

/// The tip a read was made at.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TipRef {
    pub hash: String,
    pub height: u64,
}

impl From<ChainTip> for TipRef {
    fn from(tip: ChainTip) -> Self {
        Self {
            hash: to_hex(tip.hash.as_bytes()),
            height: tip.height.0,
        }
    }
}

/// The result of `spq_getTip`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TipResult {
    pub hash: String,
    pub height: u64,
    /// The tip block's timestamp, in seconds since the Unix epoch.
    pub timestamp: u64,
    /// The base price the next block will carry, per unit of gas.
    pub next_base_price: String,
}

impl From<TipWithHeader> for TipResult {
    fn from(tip: TipWithHeader) -> Self {
        Self {
            hash: to_hex(tip.tip.hash.as_bytes()),
            height: tip.tip.height.0,
            timestamp: tip.header.timestamp,
            next_base_price: tip.next_base_price.to_string(),
        }
    }
}

/// The result of `spq_getAccount`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AccountResult {
    pub tip: TipRef,
    pub address: String,
    /// Whether the state holds a record for the address. Without one the balance and the
    /// nonce are zero.
    pub exists: bool,
    pub balance: String,
    pub nonce: u64,
    /// The config at the tip, initially the single key whose hash is the address.
    pub config: ConfigResult,
    /// The account's transaction in the pool; `null` when it has none.
    pub pool_tx: Option<String>,
    /// The account's last alert, active or expired; `null` for an account that never raised
    /// one. Only a watchtower of the network raises one.
    pub alert: Option<AlertResult>,
}

impl AccountResult {
    /// The account at `address` as the node read it, on a network with `delay_params`.
    ///
    /// # Errors
    ///
    /// [`ApiError::BrokenState`] for a config row that gives no config in force, or a record
    /// whose alert names no step of the network.
    pub fn new(
        address: Address,
        account: &AccountAtTip,
        delay_params: &DelayParamsInfo,
    ) -> Result<Self, ApiError> {
        let address = to_hex(address.as_bytes());
        let config = account
            .config
            .as_ref()
            .map_err(|error| ApiError::BrokenState {
                reason: format!("the config row of {address}: {error}"),
            })?;
        Ok(Self {
            tip: account.tip.into(),
            address,
            // A record exists exactly when it is not the empty one (design §4.2).
            exists: account.record != AccountRecord::default(),
            balance: account.record.balance.to_string(),
            nonce: account.record.nonce.0,
            config: ConfigResult::from(config),
            pool_tx: account.pool_tx.map(|tx_id| to_hex(tx_id.as_bytes())),
            alert: AlertResult::new(&account.record, delay_params)?,
        })
    }
}

/// An account's alert as its record holds it (`docs/agents/ACCOUNT_TX_DESIGN.md`, 6.3). The
/// record keeps an alert after it expires, since nothing lowers one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AlertResult {
    /// Its level, 1 to the number of the network's alert steps (`spq_getNetwork`'s
    /// `delay_params.alert_delays_seconds`).
    pub level: u8,
    /// The timestamp, in seconds, of the block that first raised it. An alert that rose while
    /// it was active keeps this time.
    pub raised_at: u64,
    /// The first block timestamp, in seconds, at which it is not active: `raised_at` plus its
    /// level's step. It is active in a block stamped
    /// before this time. While it is active, a transfer that an account naming it as a
    /// watchtower requests waits at least the step from its own request, and that account's
    /// pending change is held until this time if the alert was raised before the change's own
    /// due time (`docs/agents/ACCOUNT_TX_DESIGN.md`, 6.3).
    pub expires_at: u64,
}

impl AlertResult {
    /// The alert `record` holds, on a network with `delay_params`; `None` for a record that
    /// never raised one.
    ///
    /// # Errors
    ///
    /// [`ApiError::BrokenState`] for a record whose level names no step of the network, or a
    /// network whose parameters are not ones the node runs with.
    fn new(
        record: &AccountRecord,
        delay_params: &DelayParamsInfo,
    ) -> Result<Option<Self>, ApiError> {
        let level = record.alert_level;
        if level == AlertLevel::None {
            return Ok(None);
        }
        let broken = |reason: String| ApiError::BrokenState { reason };
        let alert_delays = AlertDelays::new(&delay_params.alert_delays_seconds)
            .map_err(|error| broken(format!("the network's alert steps: {error}")))?;
        let step_seconds = alert_delays
            .step_seconds(level)
            .ok_or_else(|| broken(format!("an alert at level {level}, which names no step")))?;
        Ok(Some(Self {
            level: level.number(),
            raised_at: record.alert_raised_at,
            expires_at: due(record.alert_raised_at, step_seconds),
        }))
    }
}

/// Where a transaction is, as `spq_submitTransaction` and `spq_getTransactionStatus` name it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StatusName {
    /// The node does not hold it: never seen, refused, dropped, or left behind by a reorg.
    Unknown,
    /// In the pool: a candidate for the next block.
    Pool,
    /// Kept beside the pool: valid, but another transaction of its account has the pool's
    /// place.
    Waiting,
    /// In a block of the current chain.
    Included,
}

/// The result of `spq_submitTransaction`: the transaction's hash and where the node put it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SubmitResult {
    pub hash: String,
    /// [`StatusName::Pool`], [`StatusName::Waiting`] or [`StatusName::Included`].
    pub status: StatusName,
}

impl SubmitResult {
    pub fn new(tx_id: TxHash, status: StatusName) -> Self {
        Self {
            hash: to_hex(tx_id.as_bytes()),
            status,
        }
    }
}

/// The result of `spq_getTransactionStatus`. `price_below_base` comes with
/// [`StatusName::Pool`] alone, and `block_hash`, `height`, `position`, `depth` and `delayed`
/// with [`StatusName::Included`] alone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TxStatusResult {
    pub tip: TipRef,
    pub status: StatusName,
    /// Whether the transaction's price is below the next block's base price, so that no block
    /// includes it until the base price falls.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price_below_base: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub block_hash: Option<String>,
    /// The height of the block that includes it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u64>,
    /// Its place in the block's transaction list, counted from 0.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<usize>,
    /// The blocks of the current chain from the one that includes it to the tip, both
    /// counted: 1 for a transaction in the tip.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub depth: Option<u64>,
    /// Where the delayed transfer it requested stands: waiting, released or dropped; `null`
    /// for a transaction that requested no delayed transfer, such as one paid at once.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delayed: Option<Option<DelayedResult>>,
}

impl TxStatusResult {
    /// The status of `tx_id` as the node read it.
    ///
    /// # Errors
    ///
    /// [`ApiError::BrokenState`] for entries of the status index, or a sender's config row,
    /// that break their rules.
    pub fn new(tx_id: TxHash, status: TxStatus) -> Result<Self, ApiError> {
        let delayed = status.delayed.map_err(|error| ApiError::BrokenState {
            reason: format!(
                "the delayed transfer of {}: {error}",
                to_hex(tx_id.as_bytes())
            ),
        })?;
        let mut result = Self {
            tip: status.tip.into(),
            status: StatusName::Unknown,
            price_below_base: None,
            block_hash: None,
            height: None,
            position: None,
            depth: None,
            delayed: None,
        };
        match status.placement {
            TxPlacement::Unknown => {}
            TxPlacement::Pool { price_below_base } => {
                result.status = StatusName::Pool;
                result.price_below_base = Some(price_below_base);
            }
            TxPlacement::Waiting => result.status = StatusName::Waiting,
            TxPlacement::Included {
                block_hash,
                height,
                position,
            } => {
                result.status = StatusName::Included;
                result.block_hash = Some(to_hex(block_hash.as_bytes()));
                result.height = Some(height.0);
                result.position = Some(position);
                // A block of the current chain is at or below the tip.
                result.depth = Some(status.tip.height.0.saturating_sub(height.0) + 1);
                result.delayed = Some(delayed.map(DelayedResult::from));
            }
        }
        Ok(result)
    }
}

/// What became of a delayed transfer, at the tip.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DelayedStateName {
    /// It waits for its release time.
    Waiting,
    /// A block released it: the sender was debited and every recipient credited.
    Released,
    /// It was dropped, and nothing was paid.
    Dropped,
}

/// Where a delayed transfer stands at the tip (`docs/agents/ACCOUNT_TX_DESIGN.md`, 4.4).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DelayedResult {
    pub state: DelayedStateName,
    /// Why it was dropped; `null` unless `state` is `dropped`.
    pub reason: Option<DropReasonName>,
    /// The release time it has or last had, in seconds: the first block timestamp at which it
    /// may be, or for a dropped transfer could have been, released; its request's, or its last
    /// reschedule's.
    pub release_time: u64,
    /// The block that released or dropped it; `null` while it waits, and for a transfer a
    /// config change canceled that no block has dropped yet.
    pub block_hash: Option<String>,
}

impl From<DelayedStatus> for DelayedResult {
    fn from(status: DelayedStatus) -> Self {
        let (state, reason, block_hash) = match status.state {
            DelayedState::Waiting => (DelayedStateName::Waiting, None, None),
            DelayedState::Released { block_hash } => {
                (DelayedStateName::Released, None, Some(block_hash))
            }
            DelayedState::Dropped { reason, block_hash } => {
                (DelayedStateName::Dropped, Some(reason.into()), block_hash)
            }
        };
        Self {
            state,
            reason,
            release_time: status.release_time,
            block_hash: block_hash.map(|hash| to_hex(hash.as_bytes())),
        }
    }
}

/// A transaction's body, decoded. Its fields are the ledger's own values, written as
/// `ledger_core` writes them: the hash, the sender and the metadata as `0x` hex, the two
/// prices and each transfer's amount as decimal strings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BodyResult {
    pub hash: TxHash,
    /// The version encoded in this transaction's signed body.
    pub version: TransactionVersion,
    pub sender: Address,
    pub nonce: Nonce,
    /// The most the transaction pays per unit of gas.
    pub price: GasPrice,
    /// The most of `price`, per unit of gas, that goes to the block's producer.
    pub priority: GasPrice,
    /// What the transaction does.
    pub action: ActionName,
    /// The transfers of a body whose `action` is `transfers`, each a `recipient` and an
    /// `amount`; empty for any other action.
    pub transfers: Vec<Transfer>,
    /// What the block did with a transfer: `paid` at once, or `delayed`, queued until
    /// `release_time`. `null` for any other action, and in a block off the current chain.
    pub effect: Option<EffectName>,
    /// For a `delayed` transfer, the release time the block queued it with, in seconds: its
    /// request's. A later reschedule moves it, which `spq_getTransactionStatus` shows. `null`
    /// for any other.
    pub release_time: Option<u64>,
    /// The body's metadata, 32 bytes; `null` for none.
    pub metadata: Option<Metadata>,
}

impl BodyResult {
    /// `body`, with what its block did with it if it transfers (`None` for any other action,
    /// and for a block off the current chain).
    pub fn new(body: &TransactionBody, effect: Option<TransferEffect>) -> Self {
        let action = body.action_body();
        let (effect, release_time) = match effect {
            None => (None, None),
            Some(TransferEffect::Paid) => (Some(EffectName::Paid), None),
            Some(TransferEffect::Delayed { release_time }) => {
                (Some(EffectName::Delayed), Some(release_time))
            }
        };
        let (action_name, transfers) = match &action.action {
            Action::Transfers(transfers) => (ActionName::Transfers, transfers.as_slice()),
            Action::ChangeDefinition(_) => (ActionName::ChangeDefinition, [].as_slice()),
            Action::Alert(_) => (ActionName::Alert, [].as_slice()),
        };
        Self {
            hash: body.tx_hash(),
            version: action.version,
            sender: action.sender,
            nonce: action.nonce,
            price: action.price,
            priority: action.priority,
            action: action_name,
            transfers: transfers.to_vec(),
            effect,
            release_time,
            metadata: action.metadata,
        }
    }
}

/// What a block did with a transfer it includes, as `spq_getBlock` names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectName {
    Paid,
    Delayed,
}

/// What a transaction does, as `spq_getBlock` names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionName {
    Transfers,
    ChangeDefinition,
    Alert,
}

/// The hashes of the keys that signed a block's copy of a transaction, as the block's
/// transaction list names them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TxKeyHashesResult {
    /// The hash of the owner's key that signed; `null` for a recovery, which the guardian
    /// signs alone.
    pub owner: Option<String>,
    /// The hash of the guardian's key that signed; `null` when the guardian did not sign.
    pub guardian: Option<String>,
}

impl From<&TxListEntry> for TxKeyHashesResult {
    fn from(entry: &TxListEntry) -> Self {
        let hex = |key_hash: &KeyHash| to_hex(key_hash.as_bytes());
        Self {
            owner: entry.keys.owner().map(hex),
            guardian: entry.keys.custodian().map(hex),
        }
    }
}

/// What the release phase did with a delayed transfer, as `spq_getBlock` names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReleaseOutcomeName {
    /// The sender was debited and every recipient credited.
    Released,
    /// An active alert of one of the sender's watchtowers moved the transfer to a later
    /// release time.
    Rescheduled,
    /// The transfer was deleted and nothing was paid.
    Dropped,
}

/// Why the release phase dropped a delayed transfer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DropReasonName {
    /// A config change of the sender canceled it.
    Canceled,
    /// The sender's balance did not cover its amounts.
    InsufficientFunds,
}

impl From<DropReason> for DropReasonName {
    fn from(reason: DropReason) -> Self {
        match reason {
            DropReason::Canceled => Self::Canceled,
            DropReason::InsufficientFunds => Self::InsufficientFunds,
        }
    }
}

/// One delayed transfer a block's release phase examined
/// (`docs/agents/ACCOUNT_TX_DESIGN.md`, 4.4).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReleaseResult {
    /// The ID of the transaction that requested the transfer.
    pub hash: String,
    /// The account that requested it.
    pub sender: String,
    /// What became of it.
    pub outcome: ReleaseOutcomeName,
    /// Why it was dropped; `null` unless `outcome` is `dropped`.
    pub reason: Option<DropReasonName>,
    /// Its new release time, the first block timestamp at which it may be released, in
    /// seconds; `null` unless `outcome` is `rescheduled`.
    pub release_time: Option<u64>,
}

impl From<&ReleaseListEntry> for ReleaseResult {
    fn from(entry: &ReleaseListEntry) -> Self {
        let (outcome, reason, release_time) = match entry.outcome.effect {
            ReleaseEffect::Released => (ReleaseOutcomeName::Released, None, None),
            ReleaseEffect::Rescheduled { release_time } => {
                (ReleaseOutcomeName::Rescheduled, None, Some(release_time))
            }
            ReleaseEffect::DroppedCanceled => (
                ReleaseOutcomeName::Dropped,
                Some(DropReasonName::Canceled),
                None,
            ),
            ReleaseEffect::DroppedInsufficientFunds => (
                ReleaseOutcomeName::Dropped,
                Some(DropReasonName::InsufficientFunds),
                None,
            ),
        };
        Self {
            hash: to_hex(entry.outcome.tx_id.as_bytes()),
            sender: to_hex(entry.sender.as_bytes()),
            outcome,
            reason,
            release_time,
        }
    }
}

/// The result of `spq_getBlock`: the header and the transaction list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BlockResult {
    pub hash: String,
    pub height: u64,
    pub parent_hash: String,
    /// The block's timestamp, in seconds since the Unix epoch.
    pub timestamp: u64,
    /// The gas of the block's transactions.
    pub gas: u64,
    /// The block's base price, per unit of gas.
    pub base_price: String,
    pub reward_address: String,
    pub tx_list_commitment: String,
    /// The root of the list of the block's releases, as the header carries it: over each
    /// entry's outcome alone (`hash`, `outcome`, `reason`, `release_time`), without its
    /// `sender`.
    pub release_commitment: String,
    /// The block's transactions, in block order.
    pub tx_hashes: Vec<String>,
    /// The keys that signed each, in the same order: those the block's transaction list names
    /// with its ID, which `tx_list_commitment` commits to.
    pub tx_key_hashes: Vec<TxKeyHashesResult>,
    /// Their bodies, in the same order: present when `bodies` was asked for, and `null` if the
    /// node does not hold them all.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transactions: Option<Option<Vec<BodyResult>>>,
    /// Each delayed transfer the block's release phase examined, in order: present when
    /// `releases` was asked for, and `null` for a block off the current chain, whose list the
    /// node does not hold.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub releases: Option<Option<Vec<ReleaseResult>>>,
    /// The header's canonical encoding, whose hash under the block hash's tag is `hash`:
    /// present when `raw` was asked for. It carries the difficulty target, which no decoded
    /// field shows, and not the block's proof of work, which is `raw_aux_pow`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_header: Option<String>,
    /// The canonical encoding of each transaction's body, in block order, whose hash under
    /// the tag of an action's hash is the entry of `tx_hashes` at the same position: present
    /// when `raw` was asked for, and `null` if the node does not hold every body. A body is
    /// a transaction without its authorization, so it is not what `spq_submitTransaction`
    /// takes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_bodies: Option<Option<Vec<String>>>,
    /// The block's AuxPoW in its canonical encoding, its merge-mined proof of work: present
    /// when `raw` was asked for, and `null` for the genesis block, which has none. It
    /// commits to `hash`, and its work is held to the difficulty target of `raw_header`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_aux_pow: Option<Option<String>>,
}

impl BlockResult {
    /// `block` as the node read it, with the `parts` that were asked for.
    ///
    /// # Errors
    ///
    /// [`ApiError::BrokenState`] for a block of the current chain whose list of releases,
    /// which was asked for, is not stored.
    pub fn new(block: &BlockContents, parts: BlockParts) -> Result<Self, ApiError> {
        let releases = block
            .releases
            .as_ref()
            .map_err(|error| ApiError::BrokenState {
                reason: error.to_string(),
            })?;
        let header = &block.stored.header;
        Ok(Self {
            hash: to_hex(block.hash.as_bytes()),
            height: block.stored.height.0,
            parent_hash: to_hex(header.parent_hash.as_bytes()),
            timestamp: header.timestamp,
            gas: header.gas.0,
            base_price: header.base_price.to_string(),
            reward_address: to_hex(header.reward_address.as_bytes()),
            tx_list_commitment: to_hex(header.tx_list_commitment.as_bytes()),
            release_commitment: to_hex(header.release_commitment.as_bytes()),
            tx_hashes: block
                .tx_list
                .iter()
                .map(|entry| to_hex(entry.tx_id.as_bytes()))
                .collect(),
            tx_key_hashes: block.tx_list.iter().map(TxKeyHashesResult::from).collect(),
            transactions: parts.bodies.then(|| {
                block
                    .bodies
                    .as_ref()
                    .map(|bodies| match &block.transfer_effects {
                        Some(effects) => bodies
                            .iter()
                            .zip(effects)
                            .map(|(body, effect)| BodyResult::new(body, *effect))
                            .collect(),
                        None => bodies
                            .iter()
                            .map(|body| BodyResult::new(body, None))
                            .collect(),
                    })
            }),
            releases: parts.releases.then(|| {
                releases
                    .as_ref()
                    .map(|releases| releases.iter().map(ReleaseResult::from).collect())
            }),
            raw_header: None,
            raw_bodies: None,
            raw_aux_pow: None,
        })
    }

    /// This result with the raw form of `block`, the block it was made of, which must have
    /// been read with its bodies whether or not their decoded form was asked for:
    /// `raw_bodies` encodes them, and is `null` when the node does not hold them all. Not
    /// public, since a block read without its bodies looks the same as one whose bodies the
    /// node does not hold: `spq_getBlock`, the one caller, reads them whenever it asks for
    /// this form. `aux_pow` is the AuxPoW the node stores for `block`, `None` if it stores
    /// none.
    ///
    /// # Errors
    ///
    /// [`ApiError::BrokenState`] for a block other than genesis with no AuxPoW, and for a
    /// genesis block with one: every stored block but genesis has an AuxPoW.
    pub(crate) fn with_raw(
        self,
        block: &BlockContents,
        aux_pow: Option<&AuxPow>,
    ) -> Result<Self, ApiError> {
        let is_genesis = block.stored.height == Height::GENESIS;
        if is_genesis == aux_pow.is_some() {
            return Err(ApiError::BrokenState {
                reason: format!(
                    "block {} at height {} is stored {} an AuxPoW",
                    to_hex(block.hash.as_bytes()),
                    block.stored.height.0,
                    if is_genesis { "with" } else { "without" },
                ),
            });
        }
        Ok(Self {
            raw_header: Some(to_hex(&block.stored.header.encode())),
            raw_bodies: Some(
                block
                    .bodies
                    .as_ref()
                    .map(|bodies| bodies.iter().map(|body| to_hex(&body.encode())).collect()),
            ),
            raw_aux_pow: Some(aux_pow.map(|aux_pow| to_hex(&aux_pow.encode()))),
            ..self
        })
    }
}

#[cfg(test)]
#[path = "method_results_test.rs"]
mod method_results_test;
