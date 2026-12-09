//! Protocol units: heights, work, targets, and the identifiers of networks, versions and peers.

use core::fmt;
use core::ops::{Add, Sub};

use crate::compact_target::{FULL_TARGET_BYTES, FullTarget};
use crate::hash::Digest;
use ledger_core::{Decode, DecodeError, Encode, Reader};
use ruint::aliases::U256;

/// A block height: genesis is 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct Height(pub u64);

impl Height {
    pub const GENESIS: Self = Self(0);

    /// `self + count`, saturating.
    pub const fn plus(self, count: u64) -> Self {
        Self(self.0.saturating_add(count))
    }

    /// `self - count`, or `None` below genesis.
    pub const fn minus(self, count: u64) -> Option<Self> {
        match self.0.checked_sub(count) {
            Some(height) => Some(Self(height)),
            None => None,
        }
    }
}

impl Add<u64> for Height {
    type Output = Self;

    fn add(self, count: u64) -> Self {
        self.plus(count)
    }
}

impl Sub<Height> for Height {
    type Output = u64;

    /// Blocks from `other` up to `self`; saturates at 0 when `other` is above `self`.
    fn sub(self, other: Height) -> u64 {
        self.0.saturating_sub(other.0)
    }
}

impl fmt::Display for Height {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

impl Encode for Height {
    fn encode_to(&self, out: &mut Vec<u8>) {
        self.0.encode_to(out);
    }
}

impl Decode for Height {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        reader.read_u64().map(Self)
    }
}

/// Bytes of an encoded [`Work`].
pub const WORK_BYTES: usize = 32;

/// Accumulated proof of work: the expected number of hash attempts a chain represents, summed
/// over its blocks from each block's target (design §2.0). A 256-bit number, as Bitcoin's
/// chain work is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct Work(U256);

impl Work {
    pub const ZERO: Self = Self(U256::ZERO);

    /// The work whose big-endian bytes are `bytes`.
    pub const fn from_be_bytes(bytes: [u8; WORK_BYTES]) -> Self {
        Self(U256::from_be_bytes(bytes))
    }

    /// The work as big-endian bytes.
    pub const fn to_be_bytes(self) -> [u8; WORK_BYTES] {
        self.0.to_be_bytes()
    }

    /// The work of a chain of work `self` extended by a block of work `other`.
    ///
    /// # Panics
    ///
    /// When the sum does not fit 256 bits, which no chain reaches: a block's work is at most
    /// 2^128 hashes, that of the hardest [`Target`], and a chain has fewer than 2^64 blocks.
    pub fn plus(self, other: Self) -> Self {
        Self(self.0.checked_add(other.0).expect(
            "a chain's work fits 256 bits: a block's is at most 2^128 and a chain has fewer \
             than 2^64 blocks",
        ))
    }
}

impl From<u128> for Work {
    fn from(hashes: u128) -> Self {
        Self(U256::from(hashes))
    }
}

/// As a decimal number of hashes.
impl fmt::Display for Work {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

/// 32 bytes, little-endian, as every integer of this encoding.
impl Encode for Work {
    fn encode_to(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.0.to_le_bytes::<WORK_BYTES>());
    }
}

impl Decode for Work {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        reader
            .take_array::<WORK_BYTES>()
            .map(|bytes| Self(U256::from_le_bytes(bytes)))
    }
}

/// A proof-of-work target: a seal's PoW digest ([`crate::seal::Seal::pow_digest`]) meets it
/// when the digest's first 16 bytes, as a big-endian integer, are at most the target. Larger
/// targets are easier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Target(pub u128);

impl Target {
    /// Every hash meets it.
    pub const EASIEST: Self = Self(u128::MAX);

    /// The target in full, as a 256-bit number: this target as the high 128 bits, over 128
    /// one bits. A hash is at most it exactly when the hash's first 16 bytes are at most this
    /// target.
    pub fn full(self) -> FullTarget {
        let mut bytes = [0xff; FULL_TARGET_BYTES];
        bytes[..16].copy_from_slice(&self.0.to_be_bytes());
        FullTarget::from_be_bytes(bytes)
    }

    /// Whether `pow_digest` meets this target: the whole digest against [`Self::full`].
    pub fn is_met_by(self, pow_digest: &Digest) -> bool {
        self.full().is_met_by(pow_digest)
    }

    /// Expected hash attempts to meet this target: `2^128 / (target + 1)` rounded down, 2^128
    /// for the target zero, which is the work of [`Self::full`].
    pub fn work(self) -> Work {
        self.full()
            .work()
            .expect("a target over 128 one bits is not zero")
    }
}

impl Encode for Target {
    fn encode_to(&self, out: &mut Vec<u8>) {
        self.0.encode_to(out);
    }
}

impl Decode for Target {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        reader.read_u128().map(Self)
    }
}

/// Which Starknet L1 network a node belongs to (the same value as in its discovery record). It
/// is the ledger crate's, the one a transaction names, so that a node compares the two as one
/// type.
pub use ledger_core::NetworkId;

/// A version of the peer protocol. Two peers speak the highest version both support.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ProtocolVersion(pub u16);

impl ProtocolVersion {
    /// The only version this build speaks.
    pub const V10: Self = Self(10);
}

impl Encode for ProtocolVersion {
    fn encode_to(&self, out: &mut Vec<u8>) {
        self.0.encode_to(out);
    }
}

impl Decode for ProtocolVersion {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        reader.read_u16().map(Self)
    }
}

/// A connected peer, as the transport layer numbers it. Never reused within one process.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PeerId(pub u64);

impl fmt::Display for PeerId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "peer#{}", self.0)
    }
}

#[cfg(test)]
#[path = "units_test.rs"]
mod tests;
