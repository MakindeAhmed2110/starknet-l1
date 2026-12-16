//! What the methods return, as JSON: field names in snake case, hashes and addresses as hex,
//! amounts and prices as decimal strings.

use ledger_core::{AlertDelays, AlertLevel, Encode, PublicKey, due};
use serde::Serialize;
use starknet_pq_net::service::{AccountAtTip, BlockContents, BlockParts, TipWithHeader, TxStatus};
use starknet_pq_p2p::hash::{Address, BlockHash, TxHash};
use starknet_pq_p2p::release_outcome::{FinalRelease, ReleaseOutcome, outcomes_of};
use starknet_pq_p2p::storage::{AccountRecord, ChainTip};
use starknet_pq_p2p::transaction::{ActionBody, TransactionBody};
use starknet_pq_p2p::transfer_status::{DelayedState, DelayedStatus, DropReason, TransferEffect};
use starknet_pq_p2p::tx_list_entry::TxListEntry;
use starknet_pq_p2p::units::Height;

use starknet_pq_pow::aux_pow::AuxPow;

use crate::api_error::ApiError;
use crate::config_result::ConfigResult;
use crate::hex_param::{HEX_PREFIX, to_hex};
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
    /// The account's last alert, active or expired; `null` for an account that never raised
    /// one. Only a watchtower of the network raises one.
    pub alert: Option<AlertResult>,
}

impl AccountResult {
    /// The account at `address` as the node read it, on a network with `delay_params`.
    ///
    /// # Errors
    ///
    /// [`ApiError::Internal`] for a config row that gives no config in force, or a record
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
            .map_err(|error| ApiError::Internal {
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
    /// [`ApiError::Internal`] for a record whose level names no step of the network, or a
    /// network whose parameters are not ones the node runs with.
    fn new(
        record: &AccountRecord,
        delay_params: &DelayParamsInfo,
    ) -> Result<Option<Self>, ApiError> {
        let level = record.alert_level;
        if level == AlertLevel::None {
            return Ok(None);
        }
        let broken = |reason: String| ApiError::Internal { reason };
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

/// Where the node placed a transaction at submission.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StatusName {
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
    pub fn new(tx_hash: TxHash, status: StatusName) -> Self {
        Self {
            hash: to_hex(tx_hash.as_bytes()),
            status,
        }
    }
}

/// A canonical transaction lookup at one tip. Only included transactions have a delayed field.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TxStatusResult {
    pub tip: TipRef,
    pub inclusion: Option<InclusionResult>,
    /// Null when the included transaction did not request a delayed transfer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delayed: Option<Option<DelayedResult>>,
}

impl TxStatusResult {
    /// # Errors
    ///
    /// Returns an internal error for inconsistent canonical status history.
    pub fn new(tx_hash: TxHash, status: TxStatus) -> Result<Self, ApiError> {
        let tip = status.tip;
        let delayed = status.delayed.map_err(|error| ApiError::Internal {
            reason: format!(
                "the delayed transfer of {}: {error}",
                to_hex(tx_hash.as_bytes())
            ),
        })?;
        let Some(entry) = status.inclusion else {
            return Ok(Self {
                tip: tip.into(),
                inclusion: None,
                delayed: None,
            });
        };
        Ok(Self {
            tip: tip.into(),
            inclusion: Some(InclusionResult {
                block: ConfirmedBlock::new(entry.block_hash, entry.height, tip)?,
                position: entry.position,
            }),
            delayed: Some(
                delayed
                    .map(|value| DelayedResult::new(value, tip))
                    .transpose()?,
            ),
        })
    }
}

/// The original inclusion block and zero-based index in its transaction list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct InclusionResult {
    #[serde(flatten)]
    pub block: ConfirmedBlock,
    pub position: u32,
}

/// Depth counts both the named block and the tip.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ConfirmedBlock {
    pub hash: String,
    pub height: u64,
    pub depth: u64,
}

impl ConfirmedBlock {
    fn new(hash: BlockHash, Height(height): Height, tip: ChainTip) -> Result<Self, ApiError> {
        let depth = tip
            .height
            .0
            .checked_sub(height)
            .and_then(|distance| distance.checked_add(1))
            .ok_or_else(|| ApiError::Internal {
                reason: format!(
                    "invalid depth for block at height {height} with tip at {}",
                    tip.height.0
                ),
            })?;
        Ok(Self {
            hash: to_hex(hash.as_bytes()),
            height,
            depth,
        })
    }
}

/// The last scheduled time in Unix seconds and any final outcome at this tip.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DelayedResult {
    pub release_time: u64,
    /// Null until a release block decides the transfer. See ACCOUNT_TX_DESIGN.md §4.4.
    pub outcome: Option<ReleaseOutcomeName>,
    /// Null unless the release was rejected.
    pub reason: Option<DropReasonName>,
    /// Null while the transfer waits.
    pub release_block: Option<ConfirmedBlock>,
}

impl DelayedResult {
    fn new(status: DelayedStatus, tip: ChainTip) -> Result<Self, ApiError> {
        let (outcome, reason, release_block) = match status.state {
            DelayedState::Waiting => (None, None, None),
            DelayedState::Released { block_hash, height } => (
                Some(ReleaseOutcomeName::Accepted),
                None,
                Some(ConfirmedBlock::new(block_hash, height, tip)?),
            ),
            DelayedState::Dropped {
                reason,
                block_hash,
                height,
            } => (
                Some(ReleaseOutcomeName::Rejected),
                Some(reason.into()),
                Some(ConfirmedBlock::new(block_hash, height, tip)?),
            ),
        };
        Ok(Self {
            release_time: status.release_time,
            outcome,
            reason,
            release_block,
        })
    }
}

/// A transaction of a block: its body as `ledger_core` writes it, with what only the block
/// knows of it. The body's fields sit beside `hash` and `effect`. They include its
/// `version`, `sender`, `nonce`, `price`, `priority` and `signer_set`, its `action`, an object
/// of one field named for the action (`transfers`, `change_definition` or `alert`) that holds
/// what the action carries, and its `metadata`, `null` for none.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BodyResult {
    pub hash: TxHash,
    /// The body. The API has no type of its own for it, so a field `ledger_core` adds to a
    /// body, or to an action, is in this result.
    #[serde(flatten)]
    pub body: ActionBody,
    /// The inclusion effect is `paid` or `delayed` for canonical transfers and null otherwise.
    pub effect: Option<EffectName>,
}

impl BodyResult {
    /// `body`, with what its block did with it if it transfers (`None` for any other action,
    /// and for a block off the current chain).
    pub fn new(body: &TransactionBody, effect: Option<TransferEffect>) -> Self {
        Self {
            hash: body.tx_hash(),
            body: body.action_body().clone(),
            effect: effect.map(|effect| match effect {
                TransferEffect::Paid => EffectName::Paid,
                TransferEffect::Delayed => EffectName::Delayed,
            }),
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

/// Hash the public keys in the block entry for the current signer-set response.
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
        let hex = |key: &PublicKey| to_hex(key.key_hash().as_bytes());
        Self {
            owner: entry.keys.sender().first().map(hex),
            guardian: entry.keys.guardian().first().map(hex),
        }
    }
}

/// The two outcomes committed by a block.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReleaseOutcomeName {
    Accepted,
    Rejected,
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

/// One final transfer in the order used to compute the release commitment.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReleaseResult {
    pub tx_hash: String,
    pub outcome: ReleaseOutcomeName,
}

impl From<FinalRelease> for ReleaseResult {
    fn from(release: FinalRelease) -> Self {
        Self {
            tx_hash: to_hex(release.tx_hash.as_bytes()),
            outcome: match release.outcome {
                ReleaseOutcome::Accepted => ReleaseOutcomeName::Accepted,
                ReleaseOutcome::Rejected => ReleaseOutcomeName::Rejected,
            },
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
    pub gas_used: u64,
    /// The block's base price, per unit of gas.
    pub base_price: String,
    pub reward_address: String,
    pub tx_list_commitment: String,
    /// The header commits to each final transaction hash and outcome, in order.
    pub release_commitment: String,
    /// The header's difficulty target in Bitcoin's compact form, `bits`, as eight hex digits:
    /// the first byte is the target's size in bytes and the other three its most significant
    /// bytes.
    pub difficulty_target: String,
    /// The block's transactions, in block order.
    pub tx_hashes: Vec<String>,
    /// The keys that signed each, in the same order: those the block's transaction list names
    /// with its hash, which `tx_list_commitment` commits to.
    pub tx_key_hashes: Vec<TxKeyHashesResult>,
    /// Their bodies, in the same order: present when `bodies` was asked for, and `null` if the
    /// node does not hold them all.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transactions: Option<Option<Vec<BodyResult>>>,
    /// Each final release in commitment order, present when
    /// `releases` was asked for, and `null` for a block off the current chain, whose list the
    /// node does not hold.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub releases: Option<Option<Vec<ReleaseResult>>>,
    /// The header's canonical encoding, whose hash under the block hash's tag is `hash`:
    /// present when `raw` was asked for. It does not carry the block's proof of work, which
    /// is `raw_aux_pow`.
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
    /// [`ApiError::Internal`] for a block of the current chain whose list of releases,
    /// which was asked for, is not stored.
    pub fn new(block: &BlockContents, parts: BlockParts) -> Result<Self, ApiError> {
        let releases = block
            .releases
            .as_ref()
            .map_err(|error| ApiError::Internal {
                reason: error.to_string(),
            })?;
        let header = &block.stored.header;
        Ok(Self {
            hash: to_hex(block.hash.as_bytes()),
            height: block.stored.height.0,
            parent_hash: to_hex(header.parent_hash.as_bytes()),
            timestamp: header.timestamp,
            gas_used: header.gas_used.0,
            base_price: header.base_price.to_string(),
            reward_address: to_hex(header.reward_address.as_bytes()),
            tx_list_commitment: to_hex(header.tx_list_commitment.as_bytes()),
            release_commitment: to_hex(header.release_commitment.as_bytes()),
            difficulty_target: format!("{HEX_PREFIX}{}", header.difficulty_target),
            tx_hashes: block
                .tx_list
                .iter()
                .map(|entry| to_hex(entry.tx_hash.as_bytes()))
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
                releases.as_ref().map(|releases| {
                    outcomes_of(releases)
                        .into_iter()
                        .map(ReleaseResult::from)
                        .collect()
                })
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
    /// [`ApiError::Internal`] for a block other than genesis with no AuxPoW, and for a
    /// genesis block with one: every stored block but genesis has an AuxPoW.
    pub(crate) fn with_raw(
        self,
        block: &BlockContents,
        aux_pow: Option<&AuxPow>,
    ) -> Result<Self, ApiError> {
        let is_genesis = block.stored.height == Height::GENESIS;
        if is_genesis == aux_pow.is_some() {
            return Err(ApiError::Internal {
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
