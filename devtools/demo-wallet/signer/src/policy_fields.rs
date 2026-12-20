//! Validate complete wallet proposals with the same constructors as the node.
use std::fmt;

use starknet_pq_ledger_core::{
    AccountPolicy, BoundedVec, Delay, LogicalKey, MAX_TRIPLETS, PolicyError, PublicKey,
    SignatureScheme, Triplet, TripletError, decode_exact,
};

use crate::hex_bytes::{HexError, parse_address, parse_digest};
use crate::transaction_view::{KeyView, LogicalKeyView, PolicyView, TripletView};

/// Why the wallet could not turn the proposed fields into a complete account policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyFieldError {
    /// An address or public key has invalid hex or the wrong length.
    InvalidHex(HexError),
    /// A key slot names an unknown signature scheme tag.
    InvalidScheme(u8),
    /// The slot count or combination of schemes is invalid for one logical key.
    InvalidSlots,
    /// A row has an unknown delay tag.
    InvalidDelay(u8),
    /// A row requires no signer or too many owners.
    InvalidTriplet(TripletError),
    /// The named list exceeds its protocol bound.
    TooMany(&'static str),
    /// The assembled policy failed a ledger policy rule.
    Policy(PolicyError),
}

impl fmt::Display for PolicyFieldError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidHex(error) => error.fmt(f),
            Self::InvalidScheme(tag) => write!(f, "unknown signature scheme {tag}"),
            Self::InvalidSlots => {
                f.write_str("each logical key needs one or two distinct public keys")
            }
            Self::InvalidDelay(tag) => write!(f, "unknown delay tag {tag}"),
            Self::InvalidTriplet(error) => error.fmt(f),
            Self::TooMany(field) => write!(f, "too many {field}"),
            Self::Policy(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for PolicyFieldError {}

/// Reconstruct a complete policy without changing key, slot or triplet order.
///
/// # Errors
///
/// Returns an error for malformed fields, excess entries or an invalid policy.
pub fn policy_from_view(view: &PolicyView) -> Result<AccountPolicy, PolicyFieldError> {
    let keys = view
        .keys
        .iter()
        .map(logical_key)
        .collect::<Result<Vec<_>, _>>()?;
    let guardian = view
        .guardian
        .as_deref()
        .map(parse_address)
        .transpose()
        .map_err(PolicyFieldError::InvalidHex)?;
    let watchers = view
        .watchers
        .iter()
        .map(|id| parse_address(id))
        .collect::<Result<Vec<_>, _>>()
        .map_err(PolicyFieldError::InvalidHex)?;
    AccountPolicy::new(
        BoundedVec::new(keys).map_err(|_| PolicyFieldError::TooMany("keys"))?,
        triplets(&view.transfer_triplets)?,
        triplets(&view.change_policy_triplets)?,
        guardian,
        BoundedVec::new(watchers).map_err(|_| PolicyFieldError::TooMany("watchers"))?,
        view.threshold_as_guardian,
        view.threshold_as_watcher,
    )
    .map_err(PolicyFieldError::Policy)
}

fn logical_key(key: &LogicalKeyView) -> Result<LogicalKey, PolicyFieldError> {
    let (first, second) = match key.slots.as_slice() {
        [first] => (first, None),
        [first, second] => (first, Some(public_key(second)?)),
        _ => return Err(PolicyFieldError::InvalidSlots),
    };
    LogicalKey::new(public_key(first)?, second).map_err(|_| PolicyFieldError::InvalidSlots)
}

pub(crate) fn public_key(slot: &KeyView) -> Result<PublicKey, PolicyFieldError> {
    let scheme = decode_exact::<SignatureScheme>(&[slot.scheme_type])
        .map_err(|_| PolicyFieldError::InvalidScheme(slot.scheme_type))?;
    let bytes = parse_digest(&slot.public_key).map_err(PolicyFieldError::InvalidHex)?;
    PublicKey::new(scheme, bytes.as_bytes()).map_err(|error| {
        PolicyFieldError::InvalidHex(HexError::WrongLength {
            expected: error.expected,
            found: error.len,
        })
    })
}

fn triplets(rows: &[TripletView]) -> Result<BoundedVec<Triplet, MAX_TRIPLETS>, PolicyFieldError> {
    let rows = rows
        .iter()
        .map(|row| {
            let delay = decode_exact::<Delay>(&[row.delay])
                .map_err(|_| PolicyFieldError::InvalidDelay(row.delay))?;
            Triplet::new(row.guardian_required, row.owner_threshold, delay)
                .map_err(PolicyFieldError::InvalidTriplet)
        })
        .collect::<Result<Vec<_>, _>>()?;
    BoundedVec::new(rows).map_err(|_| PolicyFieldError::TooMany("triplets"))
}

#[cfg(test)]
#[path = "policy_fields_test.rs"]
mod policy_fields_test;
