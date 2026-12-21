use proptest::prelude::*;

use super::*;

#[test]
fn only_positive_ordered_price_bounds_are_valid() {
    assert_eq!(
        FeeParams::new(GasPrice(0), GasPrice(5)),
        Err(PriceBoundsError)
    );
    assert_eq!(
        FeeParams::new(GasPrice(5), GasPrice(4)),
        Err(PriceBoundsError)
    );
    FeeParams::new(GasPrice(5), GasPrice(5)).unwrap();
    let bounds = FeeParams::new(GasPrice(5), GasPrice(9)).unwrap();
    assert_eq!(
        bounds.encode(),
        [5_u128.to_le_bytes(), 9_u128.to_le_bytes()].concat()
    );
}

#[test]
fn the_balance_covers_what_is_sent_and_the_fee() {
    assert_eq!(
        balance_after(Amount(1_000), Amount(300), Amount(50)),
        Ok(Amount(650))
    );
    // To the last unit.
    assert_eq!(
        balance_after(Amount(350), Amount(300), Amount(50)),
        Ok(Amount(0))
    );
    assert_eq!(
        balance_after(Amount(349), Amount(300), Amount(50)),
        Err(BalanceError::NotCovered)
    );
    assert_eq!(
        balance_after(Amount(0), Amount(0), Amount(0)),
        Ok(Amount(0))
    );
}

#[test]
fn test_with_no_balance_no_fee_can_be_paid() {
    assert_eq!(
        balance_after(Amount(0), Amount(0), Amount(1)),
        Err(BalanceError::NotCovered)
    );
}

#[test]
fn test_amounts_and_a_fee_that_do_not_sum_are_an_overflow() {
    // The largest amounts sent with the fee, and the first past them.
    assert_eq!(
        balance_after(Amount(u128::MAX), Amount(u128::MAX), Amount(0)),
        Ok(Amount(0))
    );
    assert_eq!(
        balance_after(Amount(u128::MAX), Amount(u128::MAX), Amount(1)),
        Err(BalanceError::Overflow)
    );
}

/// An amount anywhere, or near 0, 2^127 or `u128::MAX`: where the sums of the Balance rule
/// cross zero or the top.
fn any_balance_amount() -> impl Strategy<Value = u128> {
    prop_oneof![
        any::<u128>(),
        0u128..=1_000,
        (u128::MAX - 1_000)..=u128::MAX,
        ((1u128 << 127) - 1_000)..=((1u128 << 127) + 1_000),
    ]
}

proptest! {
    #[test]
    fn the_balance_rule_is_exact(
        balance in 0u128..(1 << 100),
        amounts_sent in 0u128..(1 << 100),
        fee in 0u128..(1 << 100),
    ) {
        let after = balance_after(Amount(balance), Amount(amounts_sent), Amount(fee));
        let taken = amounts_sent + fee;
        let expected = if balance >= taken {
            Ok(Amount(balance - taken))
        } else {
            Err(BalanceError::NotCovered)
        };
        prop_assert_eq!(after, expected);
    }

    /// Over every amount, up to the top: an overflow exactly when the sum passes `u128::MAX`,
    /// stated by subtraction so that the expectation itself cannot overflow.
    #[test]
    fn the_balance_rule_is_exact_up_to_the_top(
        balance in any_balance_amount(),
        amounts_sent in any_balance_amount(),
        fee in any_balance_amount(),
    ) {
        let expected = if fee > u128::MAX - amounts_sent {
            Err(BalanceError::Overflow)
        } else if balance < amounts_sent + fee {
            Err(BalanceError::NotCovered)
        } else {
            Ok(Amount(balance - amounts_sent - fee))
        };
        prop_assert_eq!(
            balance_after(Amount(balance), Amount(amounts_sent), Amount(fee)),
            expected
        );
    }
}
