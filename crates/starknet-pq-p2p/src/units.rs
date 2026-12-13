//! Protocol units: the identifiers of networks, versions and peers, beside the ledger crate's
//! height. Work and targets are `starknet-pq-pow`'s.

use core::fmt;

use ledger_core::{Decode, DecodeError, Encode, Reader};

/// A block height: the ledger crate's, which wallets and miners name blocks by too.
pub use ledger_core::Height;

/// Which Starknet L1 network a node belongs to (the same value as in its discovery record). It
/// is the ledger crate's, the one a transaction names, so that a node compares the two as one
/// type.
pub use ledger_core::NetworkId;

/// A version of the peer protocol. Two peers speak the highest version both support.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ProtocolVersion(pub u16);

impl ProtocolVersion {
    /// The only version this build speaks. Version 1 had the two messages of a miner that
    /// was a peer, `Candidate` and `CandidateSeal`, and a flag for it in the handshake.
    /// Version 2 had no form of a transaction's authorization or of a block's entry for the
    /// guardian's signatures alone, and version 3 had them and refused every recovery.
    /// Version 4 relayed a block's AuxPoW in an encoding of this repository's own, where this
    /// one has the layout of Namecoin's `CAuxPow`. The count restarted at 1 with the
    /// connection's magic (`starknet-pq-net`'s `framing::MAGIC`), which keeps out every build
    /// before that.
    pub const V5: Self = Self(5);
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
