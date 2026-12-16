//! What the methods return, as JSON: field names in snake case, hashes and addresses as hex,
//! every integer wider than 32 bits as a decimal string.

use ledger_core::{
    Action, Encode, GasAmount, Metadata, Nonce, PolicyRef, TransactionVersion, Transfer,
};
use serde::Serialize;
use starknet_pq_net::service::{AccountAtTip, BlockContents, BlockParts, TipWithHeader, TxStatus};
use starknet_pq_p2p::hash::{Address, BlockHash, TxHash};
use starknet_pq_p2p::release_outcome::{FinalRelease, ReleaseOutcome, outcomes_of};
use starknet_pq_p2p::storage::{AccountRecord, BlockBody, ChainTip};
use starknet_pq_p2p::transaction::ActionBody;
use starknet_pq_p2p::transfer_status::{DelayedState, DelayedStatus, DropReason, TransferEffect};
use starknet_pq_p2p::tx_list_entry::TxListEntry;
use starknet_pq_p2p::units::Height;

use starknet_pq_pow::aux_pow::AuxPow;

use crate::api_error::ApiError;
use crate::config_result::{ConfigResult, KeyResult, PolicyResult};
use crate::decimal_u64::DecimalU64;
use crate::hex_param::{HEX_PREFIX, to_hex};

/// The tip a read was made at.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TipRef {
    pub hash: String,
    pub height: Height,
}

impl From<ChainTip> for TipRef {
    fn from(tip: ChainTip) -> Self {
        Self {
            hash: to_hex(tip.hash.as_bytes()),
            height: tip.height,
        }
    }
}

/// The result of `spq_getTip`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TipResult {
    pub hash: String,
    pub height: Height,
    /// The tip block's timestamp, in seconds since the Unix epoch.
    pub timestamp: DecimalU64,
    /// The base price the next block will carry, per unit of gas.
    pub next_base_price: String,
}

impl From<TipWithHeader> for TipResult {
    fn from(tip: TipWithHeader) -> Self {
        Self {
            hash: to_hex(tip.tip.hash.as_bytes()),
            height: tip.tip.height,
            timestamp: DecimalU64(tip.header.timestamp),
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
    pub nonce: Nonce,
    /// The config at the tip, initially the single key whose hash is the address.
    pub config: ConfigResult,
    /// The active alert. Absent before the first raise or after an explicit clear.
    pub alert: Option<AlertResult>,
}

impl AccountResult {
    pub fn new(address: Address, account: &AccountAtTip) -> Self {
        Self {
            tip: account.tip.into(),
            address: to_hex(address.as_bytes()),
            exists: account.record != AccountRecord::default(),
            balance: account.record.balance.to_string(),
            nonce: account.record.nonce,
            config: ConfigResult::from(&account.config),
            alert: account.config.watcher.current().map(|alert| AlertResult {
                level: alert.level().tag(),
                level_set_at: DecimalU64(alert.level_set_at()),
            }),
        }
    }
}

/// An alert currently published by the account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AlertResult {
    /// Delay tag 3 through 9 from `ledger_core::Delay`. Tag 8 means one week.
    pub level: u8,
    /// Unix seconds when the current level took effect.
    pub level_set_at: DecimalU64,
}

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
    pub height: Height,
    pub depth: DecimalU64,
}

impl ConfirmedBlock {
    fn new(hash: BlockHash, height: Height, tip: ChainTip) -> Result<Self, ApiError> {
        let depth = tip
            .height
            .0
            .checked_sub(height.0)
            .and_then(|distance| distance.checked_add(1))
            .ok_or_else(|| ApiError::Internal {
                reason: format!(
                    "invalid depth for block at height {} with tip at {}",
                    height.0, tip.height.0
                ),
            })?;
        Ok(Self {
            hash: to_hex(hash.as_bytes()),
            height,
            depth: DecimalU64(depth),
        })
    }
}

/// The last scheduled time in Unix seconds and any final outcome at this tip.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DelayedResult {
    pub release_time: DecimalU64,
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
            release_time: DecimalU64(status.release_time),
            outcome,
            reason,
            release_block,
        })
    }
}

/// Signers come from the committed block entry, even if the body is missing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum EntrySigners {
    /// Enough to reconstruct the transaction-list commitment.
    Compact { signer_keys_hash: String },
    /// Both ordered lists for decoded or raw body requests.
    Full {
        sender_signers: Vec<KeyResult>,
        guardian_signers: Vec<KeyResult>,
    },
}

/// One transaction in block order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct EntryResult {
    /// Network-bound hash of the signed body.
    pub tx_hash: TxHash,
    #[serde(flatten)]
    pub signers: EntrySigners,
    /// Omitted unless requested. A missing body occupies a null slot.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<Option<BodyResult>>,
    /// Whether a canonical transfer paid at inclusion or entered the queue.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effect: Option<TransferEffectName>,
}

impl EntryResult {
    fn new(entry: &TxListEntry, parts: BlockParts, body: Option<&BlockBody>) -> Self {
        let signers = if parts.bodies || parts.raw {
            EntrySigners::Full {
                sender_signers: entry.keys.sender().iter().map(KeyResult::from).collect(),
                guardian_signers: entry.keys.guardian().iter().map(KeyResult::from).collect(),
            }
        } else {
            EntrySigners::Compact {
                signer_keys_hash: to_hex(entry.signer_keys_hash().as_bytes()),
            }
        };
        let body = parts.bodies.then_some(body);
        Self {
            tx_hash: entry.tx_hash,
            signers,
            body: body.map(|slot| slot.map(|known| BodyResult::from(&known.body))),
            effect: body
                .flatten()
                .and_then(|known| known.effect)
                .map(TransferEffectName::from),
        }
    }
}

/// How a transfer was applied by its inclusion block.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferEffectName {
    /// Balances changed immediately.
    Paid,
    /// Release processing decides the payment later.
    Delayed,
}

impl From<TransferEffect> for TransferEffectName {
    fn from(effect: TransferEffect) -> Self {
        match effect {
            TransferEffect::Paid => Self::Paid,
            TransferEffect::Delayed => Self::Delayed,
        }
    }
}

/// Decoded fields signed by the participating keys.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BodyResult {
    /// Transaction format version.
    pub version: TransactionVersion,
    /// Account issuing the action.
    pub sender: Address,
    /// Sender nonce consumed by the action.
    pub nonce: Nonce,
    /// Maximum price per gas unit in decimal.
    pub price: String,
    /// Maximum priority fee per gas unit in decimal.
    pub priority: String,
    /// Optional 32-byte transaction metadata.
    pub metadata: Option<Metadata>,
    /// Action name and its signed payload fields.
    #[serde(flatten)]
    pub action: ActionResult,
}

impl From<&ActionBody> for BodyResult {
    fn from(body: &ActionBody) -> Self {
        Self {
            version: body.version,
            sender: body.sender,
            nonce: body.nonce,
            price: body.price.to_string(),
            priority: body.priority.to_string(),
            metadata: body.metadata,
            action: match &body.payload {
                Action::Transfer(index, transfers) => ActionResult::Transfer {
                    triplet_index: index.get(),
                    transfers: transfers.as_slice().to_vec(),
                },
                Action::ChangeConfig(index, policy) => ActionResult::ChangeConfig {
                    triplet_index: index.get(),
                    proposed_config: PolicyRef::Stored(policy).into(),
                },
                Action::Alert(level) => ActionResult::Alert { level: level.tag() },
            },
        }
    }
}

/// Signed payload of a transfer, policy change or alert.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum ActionResult {
    /// Payment to one or more recipients.
    Transfer {
        /// Zero-based transfer row in the policy in force.
        triplet_index: u8,
        /// Recipients and amounts in signed order.
        transfers: Vec<Transfer>,
    },
    /// Replacement of the entire account policy.
    ChangeConfig {
        /// Zero-based change row in the policy in force.
        triplet_index: u8,
        /// Complete proposed policy, including its public keys.
        proposed_config: PolicyResult,
    },
    /// Immediate change to the sender's watcher alert.
    Alert {
        /// Wire tag from `ledger_core::Delay`. Zero clears the alert and 3 through 9 set it.
        level: u8,
    },
}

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
    pub height: Height,
    pub parent_hash: String,
    /// The block's timestamp, in seconds since the Unix epoch.
    pub timestamp: DecimalU64,
    /// The gas of the block's transactions.
    pub gas_used: GasAmount,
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
    pub tx_entries: Vec<EntryResult>,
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
    /// Encoded bodies in block order when requested with `raw`. Each hash uses
    /// the local network ID and the body at that position. Missing bodies have null
    /// slots. Submissions also require the authorization lists.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_bodies: Option<Option<Vec<Option<String>>>>,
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
            height: block.stored.height,
            parent_hash: to_hex(header.parent_hash.as_bytes()),
            timestamp: DecimalU64(header.timestamp),
            gas_used: header.gas_used,
            base_price: header.base_price.to_string(),
            reward_address: to_hex(header.reward_address.as_bytes()),
            tx_list_commitment: to_hex(header.tx_list_commitment.as_bytes()),
            release_commitment: to_hex(header.release_commitment.as_bytes()),
            difficulty_target: format!("{HEX_PREFIX}{}", header.difficulty_target),
            tx_entries: block
                .tx_list
                .iter()
                .enumerate()
                .map(|(index, entry)| {
                    let body = block
                        .bodies
                        .as_ref()
                        .and_then(|slots| slots.get(index))
                        .and_then(Option::as_ref);
                    EntryResult::new(entry, parts, body)
                })
                .collect(),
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

    /// For a raw block response, `raw_bodies` encodes each available body and keeps a null slot for any missing
    /// body. The caller reads the bodies and the stored AuxPoW together.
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
            raw_bodies: Some(block.bodies.as_ref().map(|bodies| {
                bodies
                    .iter()
                    .map(|body| body.as_ref().map(|b| to_hex(&b.body.encode())))
                    .collect()
            })),
            raw_aux_pow: Some(aux_pow.map(|aux_pow| to_hex(&aux_pow.encode()))),
            ..self
        })
    }
}

#[cfg(test)]
#[path = "method_results_test.rs"]
mod method_results_test;
