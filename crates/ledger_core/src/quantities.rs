//! The protocol's quantities that are one number each, every one a type of its own so that
//! none is taken for another: an amount of gas, a price per unit of gas and a price that is not
//! zero. A price is not a
//! balance or a fee, which are amounts of STRK ([`Amount`]); the fee of some gas at a price is
//! [`GasAmount::checked_mul`].

use core::fmt;
use core::num::NonZeroU128;
#[cfg(feature = "serde")]
use serde::{Serialize, Serializer};

use crate::encoding::{Decode, DecodeError, Encode, Reader};
use crate::transaction::Amount;

/// An amount of gas, in gas units.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct GasAmount(pub u64);

impl GasAmount {
    /// `self + other`, or `None` if the sum does not fit a `u64`.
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

    /// The fee of this much gas at `price` per unit, or `None` if it does not fit a `u128`.
    pub const fn checked_mul(self, price: GasPrice) -> Option<Amount> {
        // Lossless: a `u64` widens to a `u128`.
        match price.0.checked_mul(self.0 as u128) {
            Some(fee) => Some(Amount(fee)),
            None => None,
        }
    }
}

impl fmt::Display for GasAmount {
    /// The amount in gas units, as a plain integer.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, formatter)
    }
}

/// As a `u64`: 8 bytes, little-endian.
impl Encode for GasAmount {
    fn encode_to(&self, out: &mut Vec<u8>) {
        self.0.encode_to(out);
    }
}

impl Decode for GasAmount {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        reader.read_u64().map(Self)
    }
}

/// Bytes of an encoded [`GasPrice`].
pub const GAS_PRICE_BYTES: usize = 16;

/// A price per unit of gas, in base units of STRK.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct GasPrice(pub u128);

impl GasPrice {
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

impl fmt::Display for GasPrice {
    /// The price in base units per unit of gas, as a plain integer.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, formatter)
    }
}

/// As a `u128`: 16 bytes, little-endian, the bytes of an `Amount` of the same number.
impl Encode for GasPrice {
    fn encode_to(&self, out: &mut Vec<u8>) {
        self.0.encode_to(out);
    }
}

impl Decode for GasPrice {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        reader.read_u128().map(Self)
    }
}

#[cfg(feature = "serde")]
/// The price in base units per unit of gas, as a decimal string.
impl Serialize for GasPrice {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&self.0)
    }
}

/// A [`GasPrice`] that is not zero, such as the least base price of a network.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NonZeroGasPrice(NonZeroU128);

impl NonZeroGasPrice {
    /// One base unit per unit of gas, the least price there is.
    pub const MIN: Self = Self(NonZeroU128::MIN);

    /// `price`, or `None` if it is zero.
    pub const fn new(price: GasPrice) -> Option<Self> {
        match NonZeroU128::new(price.0) {
            Some(price) => Some(Self(price)),
            None => None,
        }
    }

    /// The price.
    pub const fn get(self) -> GasPrice {
        GasPrice(self.0.get())
    }
}

#[cfg(test)]
#[path = "quantities_test.rs"]
mod quantities_test;
