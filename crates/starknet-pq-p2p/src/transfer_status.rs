//! The status index: what each block of the current chain did with a delayed transfer, by the
//! transfer (`docs/agents/ACCOUNT_TX_DESIGN.md`, 4.4). A local table, not state, from which the
//! API tells whether a transfer waits, was released or was dropped, and in which block
//! ([`delayed_status`]).

use core::fmt;

use ledger_core::{Decode, DecodeError, Encode, Reader};

use crate::hash::{Address, BlockHash};
use crate::release_outcome::ReleaseEffect;

const ENTRY_REQUESTED: u8 = 0;
const ENTRY_EXAMINED: u8 = 1;

/// A transfer that waits, as the block that included its request queued it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DelayedRequest {
    /// The account that requested it.
    pub sender: Address,
    /// The account's cancel count at the request: once the account's count is another, a
    /// config change has canceled the transfer.
    pub cancel_count: u64,
    /// The first block timestamp, in seconds, at which it may be released.
    pub release_time: u64,
}

/// What one block did with a delayed transfer: it included the request, or its release phase
/// examined the transfer's row.
///
/// Encoded as one byte for the kind (0 requested, 1 examined), then for a request the sender,
/// the cancel count and the release time as `u64`s (49 bytes in all), and for an examination
/// the effect as a leaf of the release commitment encodes it (2 bytes, 10 for a reschedule).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferStatusEntry {
    /// The block included the transaction that requested the transfer, which became a row of
    /// the queue.
    Requested(DelayedRequest),
    /// The block's release phase examined the transfer's row, with this effect.
    Examined(ReleaseEffect),
}

impl Encode for TransferStatusEntry {
    fn encode_to(&self, out: &mut Vec<u8>) {
        match self {
            Self::Requested(request) => {
                out.push(ENTRY_REQUESTED);
                request.sender.encode_to(out);
                request.cancel_count.encode_to(out);
                request.release_time.encode_to(out);
            }
            Self::Examined(effect) => {
                out.push(ENTRY_EXAMINED);
                effect.encode_to(out);
            }
        }
    }
}

impl Decode for TransferStatusEntry {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match reader.read_u8()? {
            ENTRY_REQUESTED => Self::Requested(DelayedRequest {
                sender: Address::decode_from(reader)?,
                cancel_count: reader.read_u64()?,
                release_time: reader.read_u64()?,
            }),
            ENTRY_EXAMINED => Self::Examined(ReleaseEffect::decode_from(reader)?),
            tag => {
                return Err(DecodeError::UnknownTag {
                    type_name: "TransferStatusEntry",
                    tag,
                });
            }
        })
    }
}

/// Where a delayed transfer stands at the tip (`docs/agents/ACCOUNT_TX_DESIGN.md`, 4.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DelayedStatus {
    pub state: DelayedState,
    /// The release time the transfer has or last had: its request's, or its last
    /// reschedule's, in seconds.
    pub release_time: u64,
}

/// What became of a delayed transfer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DelayedState {
    /// Its row is in the queue.
    Waiting,
    /// The block `block_hash` released it.
    Released { block_hash: BlockHash },
    /// It was dropped and paid nothing: by the release phase of the block `block_hash`, or,
    /// for a transfer a config change canceled whose row no block has examined yet, by no block
    /// yet (`None`).
    Dropped {
        reason: DropReason,
        block_hash: Option<BlockHash>,
    },
}

/// Why a delayed transfer was dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropReason {
    /// A config change of the sender canceled it.
    Canceled,
    /// The sender's balance did not cover its amounts.
    InsufficientFunds,
}

/// What a block of the current chain did with a transfer it includes
/// (`docs/agents/ACCOUNT_TX_DESIGN.md`, 4.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferEffect {
    /// The block paid it: the sender was debited and every recipient credited.
    Paid,
    /// The block queued it until `release_time`, in seconds: the release time its request
    /// set. A later release phase may move that time or drop the transfer; where it stands at
    /// the tip is its [`DelayedStatus`].
    Delayed { release_time: u64 },
}

/// What a transfer's entries in the status index, or its sender's config row, should not be:
/// a broken invariant of what the node wrote.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DelayedStatusError {
    /// An entry is of the block `block_hash`, which is not on the current chain: its
    /// disconnect should have deleted it.
    OffTheChain { block_hash: BlockHash },
    /// The oldest entry is not the request: the block that included it has no entry.
    NoRequest,
    /// An entry after the oldest is a second request.
    SecondRequest { block_hash: BlockHash },
    /// An entry follows the one that released or dropped the transfer.
    AfterTheEnd { block_hash: BlockHash },
    /// The sender of a transfer that waits has no config row, which its request needed.
    NoSenderConfig { sender: Address },
}

impl fmt::Display for DelayedStatusError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OffTheChain { block_hash } => write!(
                formatter,
                "an entry of the status index is of block 0x{block_hash}, off the current chain"
            ),
            Self::NoRequest => write!(
                formatter,
                "the oldest entry of the status index is not the transfer's request"
            ),
            Self::SecondRequest { block_hash } => write!(
                formatter,
                "block 0x{block_hash} has a second request of the transfer in the status index"
            ),
            Self::AfterTheEnd { block_hash } => write!(
                formatter,
                "block 0x{block_hash} has an entry of the transfer after the one that ended it"
            ),
            Self::NoSenderConfig { sender } => write!(
                formatter,
                "the sender 0x{sender} of a transfer that waits has no config row"
            ),
        }
    }
}

impl std::error::Error for DelayedStatusError {}

/// Where the transfer whose entries in the status index are `entries`, in any order, stands
/// at the tip: `None` for no entry, a transaction that requested no delayed transfer on the
/// current chain. `height_on_chain` gives the height of a block of the current chain (`None`
/// for a block off it), by which the entries are put in order, and `cancel_count_at_tip` the
/// sender's cancel count (`None` for an account without a config row). The latest entry
/// decides, except that a transfer still waiting is dropped as canceled at once, with no
/// block, once its sender's count is no longer the one at its request
/// (`docs/agents/ACCOUNT_TX_DESIGN.md`, 4.4).
///
/// # Errors
///
/// [`DelayedStatusError`] when an entry is of a block off the chain, when the entries are not
/// a request followed by reschedules and at most one release or drop, or when the sender of a
/// transfer still waiting has no config row.
pub fn delayed_status(
    entries: Vec<(BlockHash, TransferStatusEntry)>,
    height_on_chain: impl Fn(&BlockHash) -> Option<u64>,
    cancel_count_at_tip: impl FnOnce(Address) -> Option<u64>,
) -> Result<Option<DelayedStatus>, DelayedStatusError> {
    let mut entries = entries
        .into_iter()
        .map(|(block_hash, entry)| match height_on_chain(&block_hash) {
            Some(height) => Ok((height, block_hash, entry)),
            None => Err(DelayedStatusError::OffTheChain { block_hash }),
        })
        .collect::<Result<Vec<_>, _>>()?;
    entries.sort_unstable_by_key(|&(height, _, _)| height);
    let Some((&(_, _, first), later)) = entries.split_first() else {
        return Ok(None);
    };
    let TransferStatusEntry::Requested(request) = first else {
        return Err(DelayedStatusError::NoRequest);
    };
    let mut status = DelayedStatus {
        state: DelayedState::Waiting,
        release_time: request.release_time,
    };
    for &(_, block_hash, entry) in later {
        if status.state != DelayedState::Waiting {
            return Err(DelayedStatusError::AfterTheEnd { block_hash });
        }
        let TransferStatusEntry::Examined(effect) = entry else {
            return Err(DelayedStatusError::SecondRequest { block_hash });
        };
        status.state = match effect {
            ReleaseEffect::Released => DelayedState::Released { block_hash },
            ReleaseEffect::Rescheduled { release_time } => {
                status.release_time = release_time;
                DelayedState::Waiting
            }
            ReleaseEffect::DroppedCanceled => DelayedState::Dropped {
                reason: DropReason::Canceled,
                block_hash: Some(block_hash),
            },
            ReleaseEffect::DroppedInsufficientFunds => DelayedState::Dropped {
                reason: DropReason::InsufficientFunds,
                block_hash: Some(block_hash),
            },
        };
    }
    if status.state == DelayedState::Waiting {
        let cancel_count =
            cancel_count_at_tip(request.sender).ok_or(DelayedStatusError::NoSenderConfig {
                sender: request.sender,
            })?;
        if cancel_count != request.cancel_count {
            status.state = DelayedState::Dropped {
                reason: DropReason::Canceled,
                block_hash: None,
            };
        }
    }
    Ok(Some(status))
}

#[cfg(test)]
#[path = "transfer_status_test.rs"]
mod transfer_status_test;
