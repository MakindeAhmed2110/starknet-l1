//! The JSON form of the ledger's values, as the node API writes them: a hash, an address and
//! any other digest as `0x` and lowercase hex. The values made of others derive theirs where
//! they are defined, so a field added to one is in its JSON without a second type to keep in
//! step.
//!
//! Serialization alone. A transaction enters a node as its canonical encoding ([`Encode`] and
//! [`Decode`]), which is what its hash and its signatures cover, and never as JSON.
//!
//! [`Encode`]: crate::Encode
//! [`Decode`]: crate::Decode

use serde::{Serialize, Serializer};

use crate::account_delays::RecoveryDelay;
use crate::hash::Digest;

/// `0x` and the digest's 64 lowercase hex digits.
impl Serialize for Digest {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&format_args!("0x{self}"))
    }
}

/// The delay in seconds, or `null` for never.
impl Serialize for RecoveryDelay {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Never => serializer.serialize_none(),
            Self::After(recovery_delay_seconds) => {
                serializer.serialize_u64(*recovery_delay_seconds)
            }
        }
    }
}
