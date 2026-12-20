//! The status index: what each block of the current chain did with a delayed transfer, by the
//! transfer (`docs/agents/ACCOUNT_TX_DESIGN.md`, 4.4). A local table, not state, from which the
//! API tells whether a transfer waits, was released or was dropped, and in which block
//! ([`delayed_status`]).

use core::fmt;

use starknet_pq_ledger_core::{Decode, DecodeError, Encode, Reader};

use crate::hash::BlockHash;
use crate::release_outcome::ReleaseEffect;
use crate::units::Height;

const ENTRY_REQUESTED: u8 = 0;
const ENTRY_EXAMINED: u8 = 1;

/// What one block did with a delayed transfer: it included the request, or its release phase
/// examined the transfer's row.
///
/// A one-byte tag precedes the initial release time (0, nine bytes total)
/// or the local release effect (1, two bytes total or ten for a reschedule).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferStatusEntry {
    /// The block included the transaction that requested the transfer, which became a row of
    /// the queue.
    Requested { release_time: u64 },
    /// The block's release phase examined the transfer's row, with this effect.
    Examined(ReleaseEffect),
}

impl Encode for TransferStatusEntry {
    fn encode_to(&self, out: &mut Vec<u8>) {
        match self {
            Self::Requested { release_time } => {
                out.push(ENTRY_REQUESTED);
                release_time.encode_to(out);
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
            ENTRY_REQUESTED => Self::Requested {
                release_time: reader.read_u64()?,
            },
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

/// Where a delayed transfer stands at the head (`docs/agents/ACCOUNT_TX_DESIGN.md`, 4.4).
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
    Released {
        block_hash: BlockHash,
        height: Height,
    },
    /// The release phase of this block dropped the transfer without paying it.
    Dropped {
        reason: DropReason,
        block_hash: BlockHash,
        height: Height,
    },
}

/// Why a delayed transfer was dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropReason {
    /// A policy change of the sender canceled it.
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
    /// The block queued it. See [`DelayedStatus`] for its schedule at the head.
    Delayed,
}

/// A broken invariant of the canonical transfer status index.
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
        }
    }
}

impl std::error::Error for DelayedStatusError {}

/// Reconstruct a transfer's status from its canonical entries, in any order.
/// Only a release phase records a final outcome. A canceled transfer stays
/// waiting until that phase examines it. No entries means no delayed request.
///
/// # Errors
///
/// Returns [`DelayedStatusError`] for a block off the chain or a history other
/// than one request followed by reschedules and at most one final outcome.
pub fn delayed_status(
    entries: Vec<(BlockHash, TransferStatusEntry)>,
    height_on_chain: impl Fn(&BlockHash) -> Option<Height>,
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
    let TransferStatusEntry::Requested { release_time } = first else {
        return Err(DelayedStatusError::NoRequest);
    };
    let mut status = DelayedStatus {
        state: DelayedState::Waiting,
        release_time,
    };
    for &(height, block_hash, entry) in later {
        if status.state != DelayedState::Waiting {
            return Err(DelayedStatusError::AfterTheEnd { block_hash });
        }
        let TransferStatusEntry::Examined(effect) = entry else {
            return Err(DelayedStatusError::SecondRequest { block_hash });
        };
        status.state = match effect {
            ReleaseEffect::Released => DelayedState::Released { block_hash, height },
            ReleaseEffect::Rescheduled { release_time } => {
                status.release_time = release_time;
                DelayedState::Waiting
            }
            ReleaseEffect::DroppedCanceled => DelayedState::Dropped {
                reason: DropReason::Canceled,
                block_hash,
                height,
            },
            ReleaseEffect::DroppedInsufficientFunds => DelayedState::Dropped {
                reason: DropReason::InsufficientFunds,
                block_hash,
                height,
            },
        };
    }
    Ok(Some(status))
}

#[cfg(test)]
#[path = "transfer_status_test.rs"]
mod transfer_status_test;
