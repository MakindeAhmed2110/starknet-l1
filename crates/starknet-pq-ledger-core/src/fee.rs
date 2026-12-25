//! Network gas prices and fee accounting.

use core::fmt;

use crate::transaction::Amount;
use crate::{Encode, GasPrice};

/// Inclusive gas prices in STRK base units per gas, fixed at genesis (design item 19).
/// Alerts are exempt from the maximum.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct FeeParams {
    min_price: GasPrice,
    max_price: GasPrice,
}

impl FeeParams {
    /// Sets the inclusive gas price bounds.
    ///
    /// # Errors
    ///
    /// Returns [`PriceBoundsError`] if the minimum is zero or exceeds the maximum.
    pub const fn new(min_price: GasPrice, max_price: GasPrice) -> Result<Self, PriceBoundsError> {
        if min_price.0 == 0 || min_price.0 > max_price.0 {
            return Err(PriceBoundsError);
        }
        Ok(Self {
            min_price,
            max_price,
        })
    }

    /// Minimum bid per gas for every action.
    pub const fn min_price(&self) -> GasPrice {
        self.min_price
    }

    /// Maximum bid per gas for transfers and policy changes.
    pub const fn max_price(&self) -> GasPrice {
        self.max_price
    }
}

impl Encode for FeeParams {
    fn encode_to(&self, out: &mut Vec<u8>) {
        let Self {
            min_price,
            max_price,
        } = self;
        min_price.encode_to(out);
        max_price.encode_to(out);
    }
}

/// The minimum price is zero or exceeds the maximum.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PriceBoundsError;

impl fmt::Display for PriceBoundsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("the minimum gas price must be positive and at most the maximum")
    }
}

impl std::error::Error for PriceBoundsError {}

/// Why the Balance rule leaves a transaction's payer no balance ([`balance_after`]): the
/// transaction is then invalid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BalanceError {
    /// The balance does not cover the amounts sent and the fee.
    NotCovered,
    /// The amounts sent and the fee do not sum to a `u128`.
    Overflow,
}

impl fmt::Display for BalanceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NotCovered => "the balance does not cover the amounts sent and the fee",
            Self::Overflow => "a sum of the balance rule does not fit a u128",
        })
    }
}

impl std::error::Error for BalanceError {}

/// Returns the payer's balance after deducting immediate payments and the fee.
/// A queued transfer only deducts its fee at inclusion.
///
/// # Errors
///
/// [`BalanceError::Overflow`] when `amounts_sent + fee` does not fit a `u128`, and otherwise
/// [`BalanceError::NotCovered`] when `balance` is below it.
pub fn balance_after(
    balance: Amount,
    amounts_sent: Amount,
    fee: Amount,
) -> Result<Amount, BalanceError> {
    let taken = amounts_sent
        .checked_add(fee)
        .ok_or(BalanceError::Overflow)?;
    balance.checked_sub(taken).ok_or(BalanceError::NotCovered)
}

#[cfg(test)]
#[path = "fee_test.rs"]
mod fee_test;
