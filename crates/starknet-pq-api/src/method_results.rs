//! What the methods return, as JSON: field names in snake case, hashes and addresses as hex,
//! every integer wider than 32 bits as a decimal string.

use ledger_core::{
    Action, Amount, Digest, Encode, GasAmount, GasPrice, Metadata, Nonce, PolicyRef,
    TransactionVersion, Transfer,
};
use serde::Serialize;
use starknet_pq_net::service::{
    AccountAtHead, BlockContents, BlockParts, HeadWithHeader, TxStatus,
};
use starknet_pq_p2p::hash::{Address, BlockHash, TxHash};
use starknet_pq_p2p::release_outcome::{FinalRelease, ReleaseOutcome, outcomes_of};
use starknet_pq_p2p::storage::{AccountRecord, BlockBody, ChainHead};
use starknet_pq_p2p::transaction::ActionBody;
use starknet_pq_p2p::transfer_status::{DelayedState, DelayedStatus, DropReason, TransferEffect};
use starknet_pq_p2p::tx_list_entry::TxListEntry;
use starknet_pq_p2p::units::Height;

use starknet_pq_pow::aux_pow::AuxPow;
use starknet_pq_pow::compact_target::CompactTarget;

use crate::api_error::ApiError;
use crate::decimal_u64::DecimalU64;
use crate::hex_param::to_hex;
use crate::policy_state_result::{KeyResult, PolicyResult, PolicyStateResult};

/// The head a read was made at.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HeadRef {
    pub hash: BlockHash,
    pub height: Height,
}

impl From<ChainHead> for HeadRef {
    fn from(head: ChainHead) -> Self {
        Self {
            hash: head.hash,
            height: head.height,
        }
    }
}

/// The result of `spq_getHead`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct HeadResult {
    pub hash: BlockHash,
    pub height: Height,
    /// The head block's timestamp, in seconds since the Unix epoch.
    pub timestamp: DecimalU64,
    /// The base price the next block will carry, per unit of gas.
    pub next_base_price: GasPrice,
}

impl From<HeadWithHeader> for HeadResult {
    fn from(head: HeadWithHeader) -> Self {
        Self {
            hash: head.head.hash,
            height: head.head.height,
            timestamp: DecimalU64(head.header.timestamp),
            next_base_price: head.next_base_price,
        }
    }
}

/// The result of `spq_getAccount`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AccountResult {
    pub head: HeadRef,
    pub address: Address,
    /// Whether the state holds a record for the address. Without one the balance and the
    /// nonce are zero.
    pub exists: bool,
    pub balance: Amount,
    pub nonce: Nonce,
    /// The policy at the head, initially the single key whose hash is the address.
    pub policy_state: PolicyStateResult,
    /// The alert issued by this account. Null when inactive.
    pub alert: Option<AlertResult>,
}

impl AccountResult {
    pub fn new(address: Address, account: &AccountAtHead) -> Self {
        Self {
            head: account.head.into(),
            address,
            exists: account.record != AccountRecord::default(),
            balance: account.record.balance,
            nonce: account.record.nonce,
            policy_state: PolicyStateResult::from(&account.policy_state),
            alert: account
                .policy_state
                .watcher
                .current()
                .map(|alert| AlertResult {
                    level: alert.level().tag(),
                    level_set_at: DecimalU64(alert.level_set_at()),
                }),
        }
    }
}

/// An alert currently published by the account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AlertResult {
    /// Active alert level as a delay tag from 3 through 9.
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
    pub hash: TxHash,
    /// [`StatusName::Pool`], [`StatusName::Waiting`] or [`StatusName::Included`].
    pub status: StatusName,
}

impl SubmitResult {
    pub fn new(tx_hash: TxHash, status: StatusName) -> Self {
        Self {
            hash: tx_hash,
            status,
        }
    }
}

/// A canonical transaction lookup at one head. Only included transactions have a delayed field.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TxStatusResult {
    pub head: HeadRef,
    pub inclusion: Option<InclusionResult>,
    /// Delayed transfer status. Null for other included transactions and omitted before inclusion.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delayed: Option<Option<DelayedResult>>,
}

impl TxStatusResult {
    /// Reports the canonical inclusion and delayed transfer status of `tx_hash`.
    ///
    /// # Errors
    ///
    /// Returns an internal error for inconsistent canonical status history.
    pub fn new(tx_hash: TxHash, status: TxStatus) -> Result<Self, ApiError> {
        let head = status.head;
        let delayed = status.delayed.map_err(|error| ApiError::Internal {
            reason: format!(
                "the delayed transfer of {}: {error}",
                to_hex(tx_hash.as_bytes())
            ),
        })?;
        let Some(entry) = status.inclusion else {
            return Ok(Self {
                head: head.into(),
                inclusion: None,
                delayed: None,
            });
        };
        Ok(Self {
            head: head.into(),
            inclusion: Some(InclusionResult {
                block: ConfirmedBlock::new(entry.block_hash, entry.height, head)?,
                position: entry.position,
            }),
            delayed: Some(
                delayed
                    .map(|value| DelayedResult::new(value, head))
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

/// A block on the current chain and its confirmation depth.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ConfirmedBlock {
    pub hash: BlockHash,
    pub height: Height,
    /// Number of blocks from this block through the head, inclusive.
    pub depth: DecimalU64,
}

impl ConfirmedBlock {
    fn new(hash: BlockHash, height: Height, head: ChainHead) -> Result<Self, ApiError> {
        let depth = head
            .height
            .0
            .checked_sub(height.0)
            .and_then(|distance| distance.checked_add(1))
            .ok_or_else(|| ApiError::Internal {
                reason: format!(
                    "invalid depth for block at height {} with head at {}",
                    height.0, head.height.0
                ),
            })?;
        Ok(Self {
            hash,
            height,
            depth: DecimalU64(depth),
        })
    }
}

/// The release schedule and outcome of a delayed transfer at this head.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DelayedResult {
    /// Last scheduled release time in Unix seconds.
    pub release_at: DecimalU64,
    /// Final release outcome. Null while the transfer waits.
    pub outcome: Option<ReleaseOutcomeName>,
    /// Reason for dropping the transfer. Null otherwise.
    pub reason: Option<DropReasonName>,
    /// Block that released or dropped the transfer. Null while it waits.
    pub release_block: Option<ConfirmedBlock>,
}

impl DelayedResult {
    fn new(status: DelayedStatus, head: ChainHead) -> Result<Self, ApiError> {
        let (outcome, reason, release_block) = match status.state {
            DelayedState::Waiting => (None, None, None),
            DelayedState::Released { block_hash, height } => (
                Some(ReleaseOutcomeName::Released),
                None,
                Some(ConfirmedBlock::new(block_hash, height, head)?),
            ),
            DelayedState::Dropped {
                reason,
                block_hash,
                height,
            } => (
                Some(ReleaseOutcomeName::Dropped),
                Some(reason.into()),
                Some(ConfirmedBlock::new(block_hash, height, head)?),
            ),
        };
        Ok(Self {
            release_at: DecimalU64(status.release_time),
            outcome,
            reason,
            release_block,
        })
    }
}

/// The signer keys committed by a block entry, returned in full or as a digest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum EntrySigners {
    /// A single digest of the ordered sender and guardian key lists.
    Compact { signer_keys_hash: Digest },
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
    /// Decoded transaction body when requested. Null if unavailable.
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
                signer_keys_hash: entry.signer_keys_hash(),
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
    /// The transfer settled in its inclusion block.
    Paid,
    /// The transfer entered the release queue.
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
    /// Maximum price per gas unit.
    pub price: GasPrice,
    /// Maximum priority fee per gas unit.
    pub priority: GasPrice,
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
            price: body.price,
            priority: body.priority,
            metadata: body.metadata,
            action: match &body.payload {
                Action::Transfer(index, transfers) => ActionResult::Transfer {
                    triplet_index: index.get(),
                    transfers: transfers.as_slice().to_vec(),
                },
                Action::ChangePolicy(index, policy) => ActionResult::ChangePolicy {
                    triplet_index: index.get(),
                    proposed_policy: PolicyRef::Stored(policy).into(),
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
    /// A request to pay the listed recipients as one batch.
    Transfer {
        /// Zero-based transfer row in the policy in force.
        triplet_index: u8,
        /// Recipients and amounts in signed order. The list may be empty.
        transfers: Vec<Transfer>,
    },
    /// A proposal to replace the sender's entire account policy.
    ChangePolicy {
        /// Zero-based change row in the policy in force.
        triplet_index: u8,
        /// Complete proposed policy, including its public keys.
        proposed_policy: PolicyResult,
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
    Released,
    Dropped,
}

/// Why the release phase dropped a delayed transfer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DropReasonName {
    /// A policy change of the sender canceled it.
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
    pub tx_hash: TxHash,
    pub outcome: ReleaseOutcomeName,
}

impl From<FinalRelease> for ReleaseResult {
    fn from(release: FinalRelease) -> Self {
        Self {
            tx_hash: release.tx_hash,
            outcome: match release.outcome {
                ReleaseOutcome::Released => ReleaseOutcomeName::Released,
                ReleaseOutcome::Dropped => ReleaseOutcomeName::Dropped,
            },
        }
    }
}

/// The result of `spq_getBlock`: the header and the transaction list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct BlockResult {
    pub hash: BlockHash,
    pub height: Height,
    pub parent_hash: BlockHash,
    /// The block's timestamp, in seconds since the Unix epoch.
    pub timestamp: DecimalU64,
    /// The gas of the block's transactions.
    pub gas_used: GasAmount,
    /// The block's base price, per unit of gas.
    pub base_price: GasPrice,
    pub reward_address: Address,
    pub tx_list_commitment: Digest,
    /// The header commits to each final transaction hash and outcome, in order.
    pub release_commitment: Digest,
    /// The header's difficulty target in Bitcoin's compact form, `bits`, as eight hex digits:
    /// the first byte is the target's size in bytes and the other three its most significant
    /// bytes.
    pub difficulty_target: CompactTarget,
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
            hash: block.hash,
            height: block.stored.height,
            parent_hash: header.parent_hash,
            timestamp: DecimalU64(header.timestamp),
            gas_used: header.gas_used,
            base_price: header.base_price,
            reward_address: header.reward_address,
            tx_list_commitment: header.tx_list_commitment,
            release_commitment: header.release_commitment,
            difficulty_target: header.difficulty_target,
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

    /// Adds the encoded header, transaction bodies and AuxPoW for `block`.
    /// Missing bodies retain their positions as null entries.
    ///
    /// # Errors
    ///
    /// Returns [`ApiError::Internal`] if the genesis block has an `aux_pow`
    /// or any other block lacks one.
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
