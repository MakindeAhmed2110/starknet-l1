//! The values a transaction is made of: addresses, hashes, amounts, nonces and transfers. The
//! transaction itself, with its body and its authorization, is in `transaction_kinds`.

use core::fmt;
use core::ops::{Deref, DerefMut};

use crate::decimal_string_json::decimal_string_json;
use crate::encoding::{BoundedVec, Decode, DecodeError, Encode, Reader};
use crate::hash::{DIGEST_LEN, Digest};

/// Most transfers in one transaction: a body holds 0 to 16, and longer lists are rejected when
/// built or decoded. The value is a placeholder (`docs/agents/WORKING_DESIGN.md`, item 33,
/// "Bounds on a transaction").
pub const MAX_RECIPIENTS: usize = Transfers::MAX_LEN;
/// Bytes of an encoded [`Amount`].
pub const AMOUNT_BYTES: usize = 16;
/// Bytes of an encoded [`Nonce`].
pub const NONCE_BYTES: usize = 8;
/// Bytes of an encoded [`Transfer`]: the recipient, then the amount.
pub const TRANSFER_BYTES: usize = DIGEST_LEN + AMOUNT_BYTES;

macro_rules! digest_newtype {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
        #[cfg_attr(feature = "serde", derive(serde::Serialize), serde(transparent))]
        pub struct $name(pub Digest);

        impl From<[u8; DIGEST_LEN]> for $name {
            fn from(bytes: [u8; DIGEST_LEN]) -> Self {
                Self(Digest(bytes))
            }
        }

        impl Deref for $name {
            type Target = Digest;

            fn deref(&self) -> &Self::Target {
                &self.0
            }
        }

        impl DerefMut for $name {
            fn deref_mut(&mut self) -> &mut Self::Target {
                &mut self.0
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(formatter, concat!(stringify!($name), "({})"), self.0)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Display::fmt(&self.0, formatter)
            }
        }

        impl Encode for $name {
            fn encode_to(&self, out: &mut Vec<u8>) {
                self.0.encode_to(out);
            }
        }

        impl Decode for $name {
            fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
                Digest::decode_from(reader).map(Self)
            }
        }
    };
}

digest_newtype!(
    /// An account address. Under the default policy it is the hash of the account's public
    /// key (see the `authorization` module).
    Address
);
digest_newtype!(
    /// A transaction hash. In type names here, `Tx` abbreviates "transaction".
    TxHash
);
digest_newtype!(
    /// The hash of a public key with its scheme: what the state keeps of a key that signs for
    /// an account, in place of the key (see `PublicKey::key_hash`).
    KeyHash
);

/// The decimals of the unit: one STRK is 10^`UNIT_DECIMALS` base units, as STRK has on
/// Starknet. No rule of the ledger reads it: only what says an amount in another unit than
/// the base one does.
pub const UNIT_DECIMALS: u32 = 18;

/// An amount of STRK in base units. As JSON, a decimal string: a `u128` does not fit a JSON
/// number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct Amount(pub u128);

impl Amount {
    /// `self + other`, or `None` if the sum does not fit a `u128`.
    pub const fn checked_add(self, other: Self) -> Option<Self> {
        match self.0.checked_add(other.0) {
            Some(sum) => Some(Self(sum)),
            None => None,
        }
    }

    /// `self - other`, or `None` if `other` is above `self`.
    pub const fn checked_sub(self, other: Self) -> Option<Self> {
        match self.0.checked_sub(other.0) {
            Some(difference) => Some(Self(difference)),
            None => None,
        }
    }
}

impl Deref for Amount {
    type Target = u128;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for Amount {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl fmt::Display for Amount {
    /// The amount in base units, as a plain integer.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, formatter)
    }
}

impl Encode for Amount {
    fn encode_to(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.0.to_le_bytes());
    }
}

impl Decode for Amount {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        reader.read_u128().map(Self)
    }
}

decimal_string_json!(Amount);

/// An account's sequence number. It starts at zero and advances by one with every
/// transaction of the account that executes; a transaction carries the nonce it expects.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct Nonce(pub u64);

impl Deref for Nonce {
    type Target = u64;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl fmt::Display for Nonce {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, formatter)
    }
}

impl Encode for Nonce {
    fn encode_to(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.0.to_le_bytes());
    }
}

impl Decode for Nonce {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        reader.read_u64().map(Self)
    }
}

decimal_string_json!(Nonce);

/// One transfer of a transaction: `amount` to `recipient`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Transfer {
    pub recipient: Address,
    pub amount: Amount,
}

impl Encode for Transfer {
    fn encode_to(&self, out: &mut Vec<u8>) {
        self.recipient.encode_to(out);
        self.amount.encode_to(out);
    }
}

impl Decode for Transfer {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(Self {
            recipient: Address::decode_from(reader)?,
            amount: Amount::decode_from(reader)?,
        })
    }
}

/// The transfers of one transaction, at most [`MAX_RECIPIENTS`].
pub type Transfers = BoundedVec<Transfer, 16>;

/// Whether every one of `transfers` moves a positive amount (the Amount rule); true of no
/// transfers. A zero amount would move nothing and create an empty record, which the state
/// cannot tell from no record.
pub fn have_positive_amounts(transfers: &[Transfer]) -> bool {
    transfers.iter().all(|transfer| *transfer.amount > 0)
}

/// The sum of the amounts of `transfers`, or `None` if it overflows a `u128`: what they take
/// from the sender's balance.
pub fn total_amount(transfers: &[Transfer]) -> Option<Amount> {
    transfers.iter().try_fold(Amount(0), |total, transfer| {
        total.checked_add(transfer.amount)
    })
}

#[cfg(test)]
#[path = "transaction_test.rs"]
mod transaction_test;
