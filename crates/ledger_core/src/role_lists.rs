//! Sender and guardian entries always travel in this order. A signed transaction carries
//! the signatures, a block commits the same lists of public keys (account design, part 1).

use core::cmp::Ordering;
use core::fmt;

use crate::{
    Authorization, BoundedVec, Decode, DecodeError, Encode, MAX_LOGICAL_KEYS, PublicKey, Reader,
    TxHash,
};

/// Up to twelve entries in each list. An alert has sender entries only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoleLists<T> {
    sender: BoundedVec<T, MAX_LOGICAL_KEYS>,
    guardian: BoundedVec<T, MAX_LOGICAL_KEYS>,
}

impl AsRef<PublicKey> for PublicKey {
    fn as_ref(&self) -> &PublicKey {
        self
    }
}

impl AsRef<PublicKey> for Authorization {
    fn as_ref(&self) -> &PublicKey {
        self.public_key()
    }
}

/// Zero-based position in a role list. The sender acts as a watcher for alerts
/// and as an owner for the other actions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignaturePosition {
    /// Index in the first list.
    Sender(usize),
    /// Index in the second list, independent of the sender count.
    Guardian(usize),
}

impl fmt::Display for SignaturePosition {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sender(index) => write!(formatter, "sender signature {index}"),
            Self::Guardian(index) => write!(formatter, "guardian signature {index}"),
        }
    }
}

/// Invalid before looking up any account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoleListError {
    /// Neither role supplied an entry.
    NoSignatures,
    /// The indicated entry repeats the previous key.
    DuplicateSigner(SignaturePosition),
    /// The indicated entry sorts before the previous key.
    InvalidOrder(SignaturePosition),
    /// Verification failed at this position.
    InvalidSignature(SignaturePosition),
}

impl fmt::Display for RoleListError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSignatures => formatter.write_str("at least one signature is required"),
            Self::DuplicateSigner(at) => write!(formatter, "duplicate signer at {at}"),
            Self::InvalidOrder(at) => write!(formatter, "out-of-order key at {at}"),
            Self::InvalidSignature(at) => write!(formatter, "invalid {at}"),
        }
    }
}

impl std::error::Error for RoleListError {}

impl<T: AsRef<PublicKey>> RoleLists<T> {
    /// Checks each role independently. A public key may occur once in each role.
    ///
    /// # Errors
    ///
    /// Rejects two empty lists or a list out of order, including duplicate public keys.
    pub fn new(
        sender: BoundedVec<T, MAX_LOGICAL_KEYS>,
        guardian: BoundedVec<T, MAX_LOGICAL_KEYS>,
    ) -> Result<Self, RoleListError> {
        if sender.is_empty() && guardian.is_empty() {
            return Err(RoleListError::NoSignatures);
        }
        Self::check_order(sender.as_slice(), SignaturePosition::Sender)?;
        Self::check_order(guardian.as_slice(), SignaturePosition::Guardian)?;
        Ok(Self { sender, guardian })
    }

    /// Check adjacent public keys without using signature bytes to break ties.
    fn check_order(
        list: &[T],
        position: fn(usize) -> SignaturePosition,
    ) -> Result<(), RoleListError> {
        for (index, pair) in list.windows(2).enumerate() {
            match pair[0].as_ref().cmp(pair[1].as_ref()) {
                Ordering::Less => {}
                Ordering::Equal => return Err(RoleListError::DuplicateSigner(position(index + 1))),
                Ordering::Greater => return Err(RoleListError::InvalidOrder(position(index + 1))),
            }
        }
        Ok(())
    }

    /// The owner or watchtower entries, in canonical order.
    pub fn sender(&self) -> &[T] {
        self.sender.as_slice()
    }

    /// The guardian entries, in canonical order.
    pub fn guardian(&self) -> &[T] {
        self.guardian.as_slice()
    }

    /// Transaction order for verification and proof inputs. Keeps shared keys in both roles.
    pub fn entries(&self) -> impl Iterator<Item = (SignaturePosition, &T)> {
        self.sender()
            .iter()
            .enumerate()
            .map(|(index, entry)| (SignaturePosition::Sender(index), entry))
            .chain(
                self.guardian()
                    .iter()
                    .enumerate()
                    .map(|(index, entry)| (SignaturePosition::Guardian(index), entry)),
            )
    }
}

impl RoleLists<Authorization> {
    /// Checks the cryptography only. The policy in force determines eligibility separately.
    ///
    /// # Errors
    ///
    /// Returns the first signature failure. Every entry must verify over the same hash.
    pub fn verify_signatures(&self, tx_hash: &TxHash) -> Result<(), RoleListError> {
        for (position, entry) in self.entries() {
            entry
                .verify_tx_signature(tx_hash)
                .map_err(|_| RoleListError::InvalidSignature(position))?;
        }
        Ok(())
    }

    /// The public keys a block commits, in the same order and roles.
    pub fn signers(&self) -> RoleLists<PublicKey> {
        let keys = |entries: &[Authorization]| {
            BoundedVec::new(
                entries
                    .iter()
                    .map(|entry| entry.public_key().clone())
                    .collect(),
            )
            .expect("one public key per bounded signature")
        };
        RoleLists {
            sender: keys(self.sender()),
            guardian: keys(self.guardian()),
        }
    }
}

impl<T: Encode> Encode for RoleLists<T> {
    fn encode_to(&self, out: &mut Vec<u8>) {
        self.sender.encode_to(out);
        self.guardian.encode_to(out);
    }
}

impl<T: Decode + AsRef<PublicKey>> Decode for RoleLists<T> {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Self::new(
            BoundedVec::decode_named(reader, "RoleLists.sender")?,
            BoundedVec::decode_named(reader, "RoleLists.guardian")?,
        )
        .map_err(DecodeError::InvalidRoleList)
    }
}

#[cfg(test)]
#[path = "role_lists_test.rs"]
mod role_lists_test;
