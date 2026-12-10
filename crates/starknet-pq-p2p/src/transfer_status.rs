//! The status index: what each block of the current chain did with a delayed transfer, by the
//! transfer (`docs/agents/ACCOUNT_TX_DESIGN.md`, 4.4). A local table, not state, from which the
//! API tells whether a transfer waits, was released or was dropped, and in which block.

use ledger_core::{Decode, DecodeError, Encode, Reader};

use crate::hash::Address;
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

#[cfg(test)]
#[path = "transfer_status_test.rs"]
mod transfer_status_test;
