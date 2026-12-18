use super::*;

/// One coin of 18 decimals, in base units.
const COIN: u128 = 1_000_000_000_000_000_000;
/// One unit of `coinbasevalue`, 10^-8 of a coin of 18 decimals, in base units.
const FIELD_UNIT: u128 = 10_000_000_000;

#[test]
fn a_credit_is_said_in_hundred_millionths_of_a_coin_rounded_down() {
    let in_field_units = |credit| coinbase_value(Amount(credit), 18);
    // Below one unit of the field: nothing.
    assert_eq!(in_field_units(0), Ok(0));
    assert_eq!(in_field_units(1), Ok(0));
    assert_eq!(in_field_units(FIELD_UNIT - 1), Ok(0));
    // One unit, and what is short of the next is dropped.
    assert_eq!(in_field_units(FIELD_UNIT), Ok(1));
    assert_eq!(in_field_units(FIELD_UNIT + 1), Ok(1));
    assert_eq!(in_field_units(2 * FIELD_UNIT - 1), Ok(1));
    assert_eq!(in_field_units(2 * FIELD_UNIT), Ok(2));
    // A coin is 10^8 units, as a bitcoin is 10^8 satoshis.
    assert_eq!(in_field_units(COIN), Ok(100_000_000));
    // A large credit: 50 coins and a fee that ends below a unit.
    assert_eq!(
        in_field_units(50 * COIN + 123_456_789_012_345_678),
        Ok(5_012_345_678)
    );
    // Ten billion coins, the order of a supply.
    assert_eq!(
        in_field_units(10_000_000_000 * COIN),
        Ok(1_000_000_000_000_000_000)
    );
}

#[test]
fn the_largest_credit_the_field_holds_is_said_and_the_first_past_it_is_a_named_error() {
    // 2^64 - 1 units and all that is short of the next one.
    let largest = u128::from(u64::MAX) * FIELD_UNIT + (FIELD_UNIT - 1);
    assert_eq!(coinbase_value(Amount(largest), 18), Ok(u64::MAX));
    assert_eq!(
        coinbase_value(Amount(largest + 1), 18),
        Err(CreditPastCoinbaseValueError {
            credit: Amount(largest + 1)
        })
    );
    assert_eq!(
        coinbase_value(Amount(u128::MAX), 18),
        Err(CreditPastCoinbaseValueError {
            credit: Amount(u128::MAX)
        })
    );
    assert_eq!(
        CreditPastCoinbaseValueError {
            credit: Amount(largest + 1)
        }
        .to_string(),
        "the candidate credits 184467440737095516160000000000 base units, more than \
         `coinbasevalue` can say in 64 bits"
    );
}

#[test]
fn the_conversion_follows_the_decimals_of_the_unit() {
    // The field's own unit: the credit as it is, up to 64 bits.
    assert_eq!(coinbase_value(Amount(5_000_000_123), 8), Ok(5_000_000_123));
    assert_eq!(
        coinbase_value(Amount(u128::from(u64::MAX)), 8),
        Ok(u64::MAX)
    );
    let past = u128::from(u64::MAX) + 1;
    assert_eq!(
        coinbase_value(Amount(past), 8),
        Err(CreditPastCoinbaseValueError {
            credit: Amount(past)
        })
    );
    // A coarser unit is multiplied, exactly.
    assert_eq!(coinbase_value(Amount(7), 6), Ok(700));
    assert_eq!(coinbase_value(Amount(3), 0), Ok(300_000_000));
    // The largest credit whose product fits, and the first whose product does not.
    let largest = u128::from(u64::MAX / 100);
    assert_eq!(
        coinbase_value(Amount(largest), 6),
        Ok(18_446_744_073_709_551_600)
    );
    assert_eq!(
        coinbase_value(Amount(largest + 1), 6),
        Err(CreditPastCoinbaseValueError {
            credit: Amount(largest + 1)
        })
    );
    // A product past 128 bits is the same error, not a wrapped number.
    assert_eq!(
        coinbase_value(Amount(u128::MAX), 0),
        Err(CreditPastCoinbaseValueError {
            credit: Amount(u128::MAX)
        })
    );
    // A unit so fine that one unit of the field is above every amount: nothing, exactly.
    assert_eq!(coinbase_value(Amount(u128::MAX), 47), Ok(0));
    assert_eq!(coinbase_value(Amount(u128::MAX), 46), Ok(3));
}
