//! The metadata of a transaction (`docs/agents/WORKING_DESIGN.md`, item 36).

use core::fmt;
#[cfg(feature = "serde")]
use serde::{Serialize, Serializer};

use crate::encoding::{Decode, DecodeError, Encode, Reader};
#[cfg(feature = "serde")]
use crate::hash::Digest;

/// Bytes of a [`Metadata`].
pub const METADATA_BYTES: usize = 32;

/// A transaction's metadata: [`METADATA_BYTES`] bytes its sender chooses. Any value is valid,
/// and the ledger gives the bytes no meaning or byte order.
///
/// Encoded as its raw bytes, with no length.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Metadata(pub [u8; METADATA_BYTES]);

impl Metadata {
    /// The metadata's bytes.
    pub const fn as_bytes(&self) -> &[u8; METADATA_BYTES] {
        &self.0
    }
}

/// `Metadata(<hex>)`, in 64 lowercase hex digits.
impl fmt::Debug for Metadata {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Metadata(")?;
        for byte in self.0 {
            write!(formatter, "{byte:02x}")?;
        }
        formatter.write_str(")")
    }
}

impl Encode for Metadata {
    fn encode_to(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.0);
    }
}

impl Decode for Metadata {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self(reader.take_array::<METADATA_BYTES>()?))
    }
}

#[cfg(feature = "serde")]
/// `0x` and the metadata's 64 lowercase hex digits, its bytes in order.
impl Serialize for Metadata {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Digest(self.0).serialize(serializer)
    }
}

#[cfg(test)]
#[path = "metadata_test.rs"]
mod metadata_test;
