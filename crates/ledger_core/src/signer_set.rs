//! The signer set of an action: which of an account's signers signed it.
//!
//! An account has two signers: its owner, which is its own keys at their threshold, and its
//! guardian, an account its config names (`docs/agents/ACCOUNT_TX_DESIGN.md`, part 1). An
//! action's body names its signer set ([`ActionBody`](crate::ActionBody)), and so does a
//! pending config change ([`PendingChange`](crate::PendingChange)). What comes one per signer
//! of a set (a signature, the hash of a key, a signing key) is a [`BySignerSet`].

use core::fmt;

use crate::encoding::{Decode, DecodeError, Encode, Reader};

const SIGNER_SET_OWNER: u8 = 0;
const SIGNER_SET_BOTH: u8 = 1;
const SIGNER_SET_GUARDIAN: u8 = 2;

/// Who signed an action.
///
/// Encoded as one byte: 0 for [`Self::Owner`], 1 for [`Self::Both`], 2 for [`Self::Guardian`].
/// The first two are the bytes of the flag "signed with the custodian" that this replaces.
/// As JSON, `owner`, `both` or `guardian`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize),
    serde(rename_all = "snake_case")
)]
pub enum SignerSet {
    /// The owner's keys at their threshold, and no other.
    Owner,
    /// The owner's keys at their threshold, and the guardian's at its own.
    Both,
    /// The guardian's keys at its own threshold, and no other.
    Guardian,
}

impl SignerSet {
    /// Every signer set, from the weakest to the strongest.
    pub const ALL: [Self; 3] = [Self::Guardian, Self::Owner, Self::Both];

    /// How strong the set is, for comparing two: 1 for the guardian alone, 2 for the owner
    /// alone, 3 for both. A config change replaces a pending one of a weaker set at once
    /// (design 3.4).
    pub const fn strength(self) -> u8 {
        match self {
            Self::Guardian => 1,
            Self::Owner => 2,
            Self::Both => 3,
        }
    }
}

impl fmt::Display for SignerSet {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Owner => "owner",
            Self::Both => "both",
            Self::Guardian => "guardian",
        })
    }
}

impl Encode for SignerSet {
    fn encode_to(&self, out: &mut Vec<u8>) {
        out.push(match self {
            Self::Owner => SIGNER_SET_OWNER,
            Self::Both => SIGNER_SET_BOTH,
            Self::Guardian => SIGNER_SET_GUARDIAN,
        });
    }
}

impl Decode for SignerSet {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        match reader.read_u8()? {
            SIGNER_SET_OWNER => Ok(Self::Owner),
            SIGNER_SET_BOTH => Ok(Self::Both),
            SIGNER_SET_GUARDIAN => Ok(Self::Guardian),
            tag => Err(DecodeError::UnknownTag {
                type_name: "SignerSet",
                tag,
            }),
        }
    }
}

/// One value per signer of a signer set: the owner's, the guardian's (the custodian's), or
/// both. What a transaction carries of its signers has this shape: its authorizations, the
/// hashes of the keys that signed it, the keys a wallet signs it with.
///
/// Encoded as the signer set's byte ([`SignerSet`]), then the owner's value when the set has
/// the owner, then the custodian's when it has the guardian. Bytes whose values are not those
/// of their signer set do not decode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BySignerSet<T> {
    /// The owner's alone: [`SignerSet::Owner`].
    Owner(T),
    /// The owner's, and the guardian's beside it: [`SignerSet::Both`].
    Both { owner: T, custodian: T },
    /// The guardian's alone: [`SignerSet::Guardian`], which signs a recovery.
    Guardian(T),
}

impl<T> BySignerSet<T> {
    /// The signer set whose signers these values are of.
    pub const fn signer_set(&self) -> SignerSet {
        match self {
            Self::Owner(_) => SignerSet::Owner,
            Self::Both { .. } => SignerSet::Both,
            Self::Guardian(_) => SignerSet::Guardian,
        }
    }

    /// The owner's value; `None` for the guardian's alone.
    pub const fn owner(&self) -> Option<&T> {
        match self {
            Self::Owner(owner) | Self::Both { owner, .. } => Some(owner),
            Self::Guardian(_) => None,
        }
    }

    /// The guardian's value; `None` for the owner's alone.
    pub const fn custodian(&self) -> Option<&T> {
        match self {
            Self::Both { custodian, .. } | Self::Guardian(custodian) => Some(custodian),
            Self::Owner(_) => None,
        }
    }

    /// The values, the owner's first: one or two.
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.owner().into_iter().chain(self.custodian())
    }

    /// The same signer set, with `convert` of each value, the owner's first.
    pub fn map<U>(self, mut convert: impl FnMut(T) -> U) -> BySignerSet<U> {
        match self {
            Self::Owner(owner) => BySignerSet::Owner(convert(owner)),
            Self::Both { owner, custodian } => {
                let owner = convert(owner);
                BySignerSet::Both {
                    owner,
                    custodian: convert(custodian),
                }
            }
            Self::Guardian(custodian) => BySignerSet::Guardian(convert(custodian)),
        }
    }

    /// [`Self::map`] with a `convert` that can fail: the first error, the owner's first.
    ///
    /// # Errors
    ///
    /// `convert` failed on a value.
    pub fn try_map<U, E>(
        self,
        mut convert: impl FnMut(T) -> Result<U, E>,
    ) -> Result<BySignerSet<U>, E> {
        Ok(match self {
            Self::Owner(owner) => BySignerSet::Owner(convert(owner)?),
            Self::Both { owner, custodian } => {
                let owner = convert(owner)?;
                BySignerSet::Both {
                    owner,
                    custodian: convert(custodian)?,
                }
            }
            Self::Guardian(custodian) => BySignerSet::Guardian(convert(custodian)?),
        })
    }

    /// The same signer set, with a reference to each value.
    pub const fn as_ref(&self) -> BySignerSet<&T> {
        match self {
            Self::Owner(owner) => BySignerSet::Owner(owner),
            Self::Both { owner, custodian } => BySignerSet::Both { owner, custodian },
            Self::Guardian(custodian) => BySignerSet::Guardian(custodian),
        }
    }
}

impl<T: Encode> Encode for BySignerSet<T> {
    fn encode_to(&self, out: &mut Vec<u8>) {
        self.signer_set().encode_to(out);
        for value in self.iter() {
            value.encode_to(out);
        }
    }
}

impl<T: Decode> Decode for BySignerSet<T> {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(match SignerSet::decode_from(reader)? {
            SignerSet::Owner => Self::Owner(T::decode_from(reader)?),
            SignerSet::Both => Self::Both {
                owner: T::decode_from(reader)?,
                custodian: T::decode_from(reader)?,
            },
            SignerSet::Guardian => Self::Guardian(T::decode_from(reader)?),
        })
    }
}

#[cfg(test)]
#[path = "signer_set_test.rs"]
mod signer_set_test;
