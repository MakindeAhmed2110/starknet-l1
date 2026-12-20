//! `coinbasevalue` of the answer to `createauxblock`: a candidate's credit in the unit pool
//! software expects of the field, 10^-8 of the coin, as a whole number that fits 64 bits.
//!
//! The reference chains put a 64-bit amount of 10^-8 of their coin there. Amounts here are
//! 128-bit and in base units of STRK, finer than that, so the field carries the credit
//! rounded down to a whole number of its unit, and the answer carries the exact credit
//! beside it, in base units, as a string of decimal digits ([`EXACT_CREDIT_FIELD`]).

use core::fmt;

use starknet_pq_ledger_core::Amount;

/// The decimals of the unit `coinbasevalue` is in: 10^-8 of a coin, as in Bitcoin and the
/// chains merge-mined with it.
pub const COINBASE_VALUE_DECIMALS: u32 = 8;

/// The name of the answer's field that carries the exact credit in base units, a string of
/// decimal digits of any length. It is this port's own: pool software ignores it.
pub const EXACT_CREDIT_FIELD: &str = "coinbasevaluebaseunits";

/// A broken invariant: `credit`, in base units, is more in units of 10^-8 of a coin than 64
/// bits hold, so `coinbasevalue` cannot say it. A credit is paid out of balances and the
/// block reward, so it is below the supply once its block is applied, and the bound is 2^64
/// units of 10^-8 of a coin, about 1.8 x 10^11 coins. No rule caps the supply there: a
/// network's parameters (its genesis balances and its block reward) keep it below.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CreditPastCoinbaseValueError {
    pub credit: Amount,
}

impl fmt::Display for CreditPastCoinbaseValueError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "the candidate credits {} base units, more than `coinbasevalue` can say in 64 bits",
            self.credit
        )
    }
}

impl std::error::Error for CreditPastCoinbaseValueError {}

/// `credit`, an amount in base units of a coin with `unit_decimals` decimals, in units of
/// 10^-[`COINBASE_VALUE_DECIMALS`] of the coin, rounded down.
///
/// # Errors
///
/// [`CreditPastCoinbaseValueError`] when that number is above `u64::MAX`.
pub fn coinbase_value(
    credit: Amount,
    unit_decimals: u32,
) -> Result<u64, CreditPastCoinbaseValueError> {
    let credit_past_field = CreditPastCoinbaseValueError { credit };
    let in_field_units = if unit_decimals >= COINBASE_VALUE_DECIMALS {
        // A base unit is finer than the field's unit, or the same: divide, rounding down. A
        // divisor above `u128::MAX` is above every credit, whose quotient is then 0 exactly.
        10u128
            .checked_pow(unit_decimals - COINBASE_VALUE_DECIMALS)
            .map_or(0, |base_units_per_field_unit| {
                credit.0 / base_units_per_field_unit
            })
    } else {
        // A base unit is coarser than the field's unit: multiply, which is exact.
        10u128
            .checked_pow(COINBASE_VALUE_DECIMALS - unit_decimals)
            .and_then(|field_units_per_base_unit| credit.0.checked_mul(field_units_per_base_unit))
            .ok_or(credit_past_field)?
    };
    u64::try_from(in_field_units).map_err(|_| credit_past_field)
}

#[cfg(test)]
#[path = "coinbase_value_test.rs"]
mod coinbase_value_test;
