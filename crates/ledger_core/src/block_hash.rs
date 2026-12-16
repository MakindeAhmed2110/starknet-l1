//! The hash that identifies a block. The block header it is the hash of is the peer protocol's
//! (`starknet-pq-p2p`); this crate holds the identifier alone, which wallets, miners and nodes
//! all name blocks by.

use core::fmt;

use crate::{DIGEST_LEN, Decode, DecodeError, Digest, Encode, Reader};

/// A block hash: `H` over the block header. As JSON, `0x` and its 64 lowercase hex digits, as
/// a [`Digest`].
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize), serde(transparent))]
pub struct BlockHash(pub Digest);

impl BlockHash {
    /// The hash's raw bytes.
    pub const fn as_bytes(&self) -> &[u8; DIGEST_LEN] {
        self.0.as_bytes()
    }
}

impl fmt::Debug for BlockHash {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "BlockHash({})", self.0)
    }
}

impl fmt::Display for BlockHash {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, formatter)
    }
}

impl From<[u8; DIGEST_LEN]> for BlockHash {
    fn from(bytes: [u8; DIGEST_LEN]) -> Self {
        Self(Digest(bytes))
    }
}

impl Encode for BlockHash {
    fn encode_to(&self, out: &mut Vec<u8>) {
        self.0.encode_to(out);
    }
}

impl Decode for BlockHash {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Digest::decode_from(reader).map(Self)
    }
}

#[cfg(test)]
#[path = "block_hash_test.rs"]
mod block_hash_test;
