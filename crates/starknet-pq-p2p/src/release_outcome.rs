//! The local list records every examination so disconnect can roll back status changes.
//! Only final payments and rejections enter the header and the public release list.
//! Nodes derive both lists from the parent state and block timestamp.

use ledger_core::{Decode, DecodeError, Encode, Reader};

use crate::hash::{Digest, DomainTag, TxHash};
use crate::merkle::{ListTags, PathSibling, list_path, list_root, root_of_path};

/// Domain tag of a leaf of the release commitment: `H(tag, outcome)`.
pub const RELEASE_LEAF_TAG: DomainTag = DomainTag::new("SNPQ/RELEASE-LIST/LEAF/v0");
/// Domain tag of an inner node of the release commitment: `H(tag, left || right)`.
pub const RELEASE_NODE_TAG: DomainTag = DomainTag::new("SNPQ/RELEASE-LIST/NODE/v0");
/// Domain tag of the release commitment of a block with no final releases: `H(tag)`.
pub const RELEASE_EMPTY_TAG: DomainTag = DomainTag::new("SNPQ/RELEASE-LIST/EMPTY/v0");

const RELEASE_TAGS: ListTags = ListTags {
    leaf: RELEASE_LEAF_TAG,
    node: RELEASE_NODE_TAG,
    empty: RELEASE_EMPTY_TAG,
};

const EFFECT_RELEASED: u8 = 0;
const EFFECT_RESCHEDULED: u8 = 1;
const EFFECT_DROPPED_CANCELED: u8 = 2;
const EFFECT_DROPPED_INSUFFICIENT_FUNDS: u8 = 3;

/// What the release phase did with one row of the queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ReleaseEffect {
    /// The sender was debited and every recipient credited.
    Released,
    /// An active alert of one of the sender's watchtowers moved the row to `release_time`, the
    /// first block timestamp, in seconds, at which it may be released now.
    Rescheduled { release_time: u64 },
    /// A config change of the sender canceled the transfer: the row was deleted and nothing
    /// was paid.
    DroppedCanceled,
    /// The sender's balance did not cover the amounts: the row was deleted and nothing was
    /// paid, not a part.
    DroppedInsufficientFunds,
}

/// Encoded as one byte (0 released, 1 rescheduled, 2 dropped as canceled, 3 dropped for
/// insufficient funds), then for a reschedule the new release time as a `u64`.
impl Encode for ReleaseEffect {
    fn encode_to(&self, out: &mut Vec<u8>) {
        match self {
            Self::Released => out.push(EFFECT_RELEASED),
            Self::Rescheduled { release_time } => {
                out.push(EFFECT_RESCHEDULED);
                release_time.encode_to(out);
            }
            Self::DroppedCanceled => out.push(EFFECT_DROPPED_CANCELED),
            Self::DroppedInsufficientFunds => out.push(EFFECT_DROPPED_INSUFFICIENT_FUNDS),
        }
    }
}

impl Decode for ReleaseEffect {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match reader.read_u8()? {
            EFFECT_RELEASED => Self::Released,
            EFFECT_RESCHEDULED => Self::Rescheduled {
                release_time: reader.read_u64()?,
            },
            EFFECT_DROPPED_CANCELED => Self::DroppedCanceled,
            EFFECT_DROPPED_INSUFFICIENT_FUNDS => Self::DroppedInsufficientFunds,
            tag => {
                return Err(DecodeError::UnknownTag {
                    type_name: "ReleaseEffect",
                    tag,
                });
            }
        })
    }
}

/// A local status update for every queue row examined, including reschedules.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ReleaseListEntry {
    pub tx_hash: TxHash,
    pub effect: ReleaseEffect,
}

impl Encode for ReleaseListEntry {
    fn encode_to(&self, out: &mut Vec<u8>) {
        self.tx_hash.encode_to(out);
        self.effect.encode_to(out);
    }
}

impl Decode for ReleaseListEntry {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            tx_hash: TxHash::decode_from(reader)?,
            effect: ReleaseEffect::decode_from(reader)?,
        })
    }
}

/// The last byte of a release leaf. Both reasons for rejection have the same tag.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ReleaseOutcome {
    Accepted = 0,
    Rejected = 1,
}

/// A release leaf encodes the original 32-byte transaction hash followed by one
/// outcome byte (0 accepted, 1 rejected). See ACCOUNT_TX_DESIGN.md, section 4.3.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FinalRelease {
    pub tx_hash: TxHash,
    pub outcome: ReleaseOutcome,
}

impl Encode for FinalRelease {
    fn encode_to(&self, out: &mut Vec<u8>) {
        self.tx_hash.encode_to(out);
        out.push(self.outcome as u8);
    }
}

impl Decode for FinalRelease {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let tx_hash = TxHash::decode_from(reader)?;
        let outcome = match reader.read_u8()? {
            0 => ReleaseOutcome::Accepted,
            1 => ReleaseOutcome::Rejected,
            tag => {
                return Err(DecodeError::UnknownTag {
                    type_name: "ReleaseOutcome",
                    tag,
                });
            }
        };
        Ok(Self { tx_hash, outcome })
    }
}

/// Select the same final releases, in examination order, for the header and the RPC.
pub fn outcomes_of(entries: &[ReleaseListEntry]) -> Vec<FinalRelease> {
    entries
        .iter()
        .filter_map(|entry| {
            let outcome = match entry.effect {
                ReleaseEffect::Released => ReleaseOutcome::Accepted,
                ReleaseEffect::DroppedCanceled | ReleaseEffect::DroppedInsufficientFunds => {
                    ReleaseOutcome::Rejected
                }
                ReleaseEffect::Rescheduled { .. } => return None,
            };
            Some(FinalRelease {
                tx_hash: entry.tx_hash,
                outcome,
            })
        })
        .collect()
}

/// A header's `release_commitment` for a block whose release phase gave `outcomes`, in the
/// order they happened: a Merkle root with the shape of the transaction list's tree
/// ([`crate::merkle`]), under tags of its own. A block with no final releases has the constant
/// root of the empty list.
pub fn release_commitment(outcomes: &[FinalRelease]) -> Digest {
    list_root(leaves(outcomes).iter().map(Vec::as_slice), RELEASE_TAGS)
}

/// A proof that one outcome is among those a header's `release_commitment` commits to. It
/// says nothing about the outcome's position: a header does not carry the number of outcomes.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ReleasePath {
    /// The sibling of each node from the outcome's leaf up to the root, lowest first.
    pub siblings: Vec<PathSibling>,
}

impl ReleasePath {
    /// The path of the outcome at `outcome_index` of `outcomes`; `None` when `outcomes` has
    /// none there.
    pub fn of(outcomes: &[FinalRelease], outcome_index: usize) -> Option<Self> {
        list_path(
            leaves(outcomes).iter().map(Vec::as_slice),
            outcome_index,
            RELEASE_TAGS,
        )
        .map(|siblings| Self { siblings })
    }

    /// Whether the path shows `outcome` to be among the outcomes that `release_commitment`,
    /// the field of a header, commits to.
    pub fn verifies(&self, outcome: &FinalRelease, release_commitment: Digest) -> bool {
        root_of_path(&outcome.encode(), &self.siblings, RELEASE_TAGS) == release_commitment
    }
}

/// The encoded leaves of `outcomes`, in their order.
fn leaves(outcomes: &[FinalRelease]) -> Vec<Vec<u8>> {
    outcomes.iter().map(Encode::encode).collect()
}

#[cfg(test)]
#[path = "release_outcome_test.rs"]
mod release_outcome_test;
