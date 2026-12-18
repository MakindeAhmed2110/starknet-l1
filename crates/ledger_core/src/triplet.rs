//! One authorization choice for a transfer or a change of policy (account design, part 1).

use core::fmt;

use crate::{Decode, DecodeError, Delay, Encode, Reader};

/// Each of the two ordered lists in an account policy has this limit.
pub const MAX_TRIPLETS: u16 = 6;
/// Limit for configurable policies. Each logical key contributes at most one signature.
/// The policy
/// containing a triplet must check the threshold against its own logical key count.
pub const MAX_LOGICAL_KEYS: u16 = 12;

/// One row, encoded as a guardian flag (0 or 1), an exact owner count and a delay tag.
/// The containing policy checks that it has enough keys, a guardian if required, and a
/// permitted delay for this action.
///
/// As JSON, `guardian_required`, `owner_threshold` and `delay`, the delay by name
/// (`"ten_minutes"`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Triplet {
    guardian_required: bool,
    owner_threshold: u8,
    delay: Delay,
}

impl Triplet {
    /// The sole row for transfers and changes before the first policy takes effect.
    pub const INITIAL: Self = Self {
        guardian_required: false,
        owner_threshold: 1,
        delay: Delay::Zero,
    };

    /// A zero owner threshold delegates the action to the guardian alone.
    ///
    /// # Errors
    ///
    /// Rejects an unsigned action or a threshold above the configurable policy limit.
    pub fn new(
        guardian_required: bool,
        owner_threshold: u8,
        delay: Delay,
    ) -> Result<Self, TripletError> {
        if !guardian_required && owner_threshold == 0 {
            return Err(TripletError::NoSigner);
        }
        if u16::from(owner_threshold) > MAX_LOGICAL_KEYS {
            return Err(TripletError::TooManyOwners {
                threshold: owner_threshold,
            });
        }
        Ok(Self {
            guardian_required,
            owner_threshold,
            delay,
        })
    }

    /// Whether the guardian must also authorize this action.
    pub const fn guardian_required(self) -> bool {
        self.guardian_required
    }

    /// Exact number of distinct owner keys that must sign.
    pub const fn owner_threshold(self) -> u8 {
        self.owner_threshold
    }

    /// The base delay before any watchtower intervention.
    pub const fn delay(self) -> Delay {
        self.delay
    }
}

impl Encode for Triplet {
    fn encode_to(&self, out: &mut Vec<u8>) {
        out.push(u8::from(self.guardian_required));
        out.push(self.owner_threshold);
        self.delay.encode_to(out);
    }
}

impl Decode for Triplet {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let guardian_required = reader.read_bool("Triplet.guardian_required")?;
        let owner_threshold = reader.read_u8()?;
        Self::new(
            guardian_required,
            owner_threshold,
            Delay::decode_from(reader)?,
        )
        .map_err(|error| DecodeError::Invalid {
            type_name: "Triplet",
            reason: error.reason(),
        })
    }
}

/// Why three valid field encodings cannot form a triplet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TripletError {
    /// Neither an owner nor a guardian would have to sign.
    NoSigner,
    /// The row requires more owners than a configurable policy can have.
    TooManyOwners { threshold: u8 },
}

impl TripletError {
    /// Shared explanation for constructor and decoding errors.
    const fn reason(self) -> &'static str {
        match self {
            Self::NoSigner => "a triplet must require at least one signer",
            Self::TooManyOwners { .. } => "owner threshold exceeds the logical key limit",
        }
    }
}

impl fmt::Display for TripletError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSigner => formatter.write_str(self.reason()),
            Self::TooManyOwners { threshold } => write!(
                formatter,
                "owner threshold {threshold} exceeds the logical key limit of {MAX_LOGICAL_KEYS}"
            ),
        }
    }
}

impl std::error::Error for TripletError {}

/// A zero-based position. Execution must also check that the active action list has that row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize), serde(transparent))]
pub struct TripletIndex(u8);

impl TripletIndex {
    /// Returns `None` if no policy could contain that position.
    pub fn new(index: u8) -> Option<Self> {
        (u16::from(index) < MAX_TRIPLETS).then_some(Self(index))
    }

    /// Zero-based position in the list for the signed action.
    pub const fn get(self) -> u8 {
        self.0
    }
}

impl Encode for TripletIndex {
    fn encode_to(&self, out: &mut Vec<u8>) {
        out.push(self.0);
    }
}

impl Decode for TripletIndex {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Self::new(reader.read_u8()?).ok_or(DecodeError::Invalid {
            type_name: "TripletIndex",
            reason: "index exceeds the triplet list limit",
        })
    }
}

#[cfg(test)]
#[path = "triplet_test.rs"]
mod triplet_test;
