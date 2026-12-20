//! A range of the proven chain as a node keeps it (design §8.4).

use starknet_pq_ledger_core::{Decode, DecodeError, Encode, Reader, decode_option, encode_option};

use crate::hash::BlockHash;
use crate::units::Height;
use starknet_pq_authorization_proof::ProofOutput;

/// A range: a run of consecutive blocks whose entries one proof of the prover covers, and that
/// the chain proof was folded over as one. Ranges chain from genesis, each starting where the
/// one before ended, so a node's ranges cover a prefix of its chain with no gap and no
/// overlap. A node never holds a range's own proof: it holds the chain proof that covers the
/// range and, while it may still need it, the range's digest, which it computes from the
/// entries it derives (design §8.3).
///
/// Encoded as its fields in declaration order: the two hashes, the height and the number of
/// entries as `u64`s, then the digest as one byte (0 absent, 1 present) and its 32 bytes when
/// present; 81 or 113 bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ProvenRange {
    /// The block before the range: genesis, or the last block of the range before.
    pub after: BlockHash,
    /// The range's last block.
    pub last: BlockHash,
    /// The height of `last`.
    pub last_height: Height,
    /// Entries of the range's blocks, one per signature the proof covers: at least one, since
    /// a prover closes no range without a signature.
    pub num_entries: u64,
    /// The output of the range's proof: the root output of the tree over its entries, in
    /// block order (design §8.1). A node needs it to verify a chain proof that ends past the
    /// range from a checkpoint that ends before it; `None` once the node no longer keeps it.
    /// A node keeps the digests of the ranges since the checkpoint before its last.
    pub digest: Option<ProofOutput>,
}

impl Encode for ProvenRange {
    fn encode_to(&self, out: &mut Vec<u8>) {
        self.after.encode_to(out);
        self.last.encode_to(out);
        self.last_height.encode_to(out);
        self.num_entries.encode_to(out);
        encode_option(self.digest.as_ref(), out);
    }
}

impl Decode for ProvenRange {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            after: BlockHash::decode_from(reader)?,
            last: BlockHash::decode_from(reader)?,
            last_height: Height::decode_from(reader)?,
            num_entries: reader.read_u64()?,
            digest: decode_option(reader, "ProvenRange.digest")?,
        })
    }
}

#[cfg(test)]
#[path = "proven_range_test.rs"]
mod proven_range_test;
