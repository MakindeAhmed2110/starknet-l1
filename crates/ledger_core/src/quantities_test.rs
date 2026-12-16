use proptest::prelude::*;

use crate::quantities::{GasAmount, GasPrice, NonZeroGasPrice};
use crate::transaction::Amount;
use crate::{DecodeError, Encode, decode_exact};

#[test]
fn test_a_gas_amount_encodes_as_the_8_little_endian_bytes_of_its_u64() {
    let gas = GasAmount(0x0102_0304_0506_0708);
    assert_eq!(gas.encode(), vec![8, 7, 6, 5, 4, 3, 2, 1]);
    assert_eq!(gas.encode(), 0x0102_0304_0506_0708u64.encode());
    assert_eq!(decode_exact::<GasAmount>(&gas.encode()), Ok(gas));
}

#[test]
fn test_rejects_a_gas_amount_of_7_or_9_bytes() {
    assert_eq!(
        decode_exact::<GasAmount>(&[0u8; 7]),
        Err(DecodeError::UnexpectedEnd {
            needed: 8,
            remaining: 7
        })
    );
    assert_eq!(
        decode_exact::<GasAmount>(&[0u8; 9]),
        Err(DecodeError::TrailingBytes { num_bytes: 1 })
    );
}

#[test]
fn test_a_gas_amount_checked_add_gives_the_sum_up_to_the_largest_u64_and_none_past_it() {
    assert_eq!(
        GasAmount(u64::MAX - 1).checked_add(GasAmount(1)),
        Some(GasAmount(u64::MAX))
    );
    assert_eq!(GasAmount(u64::MAX).checked_add(GasAmount(1)), None);
}

#[test]
fn test_a_gas_amount_checked_sub_gives_the_difference_down_to_zero_and_none_below_it() {
    assert_eq!(GasAmount(7).checked_sub(GasAmount(7)), Some(GasAmount(0)));
    assert_eq!(GasAmount(7).checked_sub(GasAmount(8)), None);
}

#[test]
fn test_a_gas_amount_checked_mul_gives_the_fee_up_to_the_largest_u128_and_none_past_it() {
    assert_eq!(
        GasAmount(21_000).checked_mul(GasPrice(3)),
        Some(Amount(63_000))
    );
    // `u128::MAX` is `(2^64 - 1) * (2^64 + 1)`: the largest fee that fits.
    let price = GasPrice((1 << 64) + 1);
    assert_eq!(
        GasAmount(u64::MAX).checked_mul(price),
        Some(Amount(u128::MAX))
    );
    assert_eq!(
        GasAmount(u64::MAX).checked_mul(GasPrice((1 << 64) + 2)),
        None
    );
    assert_eq!(
        GasAmount(1).checked_mul(GasPrice(u128::MAX)),
        Some(Amount(u128::MAX))
    );
    assert_eq!(GasAmount(2).checked_mul(GasPrice(u128::MAX)), None);
    assert_eq!(
        GasAmount(0).checked_mul(GasPrice(u128::MAX)),
        Some(Amount(0))
    );
}

#[test]
fn test_a_gas_amount_displays_as_its_number() {
    assert_eq!(GasAmount(30_000_000).to_string(), "30000000");
    assert_eq!(GasAmount(0).to_string(), "0");
}

proptest! {
    #[test]
    fn test_a_gas_amount_round_trips_through_the_bytes_of_its_u64(gas in any::<u64>()) {
        let encoded = GasAmount(gas).encode();
        prop_assert_eq!(&encoded, &gas.to_le_bytes().to_vec());
        prop_assert_eq!(decode_exact::<GasAmount>(&encoded), Ok(GasAmount(gas)));
    }
}

#[test]
fn test_a_gas_price_encodes_as_the_16_little_endian_bytes_of_its_u128() {
    let price = GasPrice(0x0102_0304_0506_0708_090a_0b0c_0d0e_0f10);
    assert_eq!(
        price.encode(),
        vec![16, 15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1]
    );
    assert_eq!(price.encode(), Amount(price.0).encode());
    assert_eq!(decode_exact::<GasPrice>(&price.encode()), Ok(price));
}

#[test]
fn test_rejects_a_gas_price_of_15_or_17_bytes() {
    assert_eq!(
        decode_exact::<GasPrice>(&[0u8; 15]),
        Err(DecodeError::UnexpectedEnd {
            needed: 16,
            remaining: 15
        })
    );
    assert_eq!(
        decode_exact::<GasPrice>(&[0u8; 17]),
        Err(DecodeError::TrailingBytes { num_bytes: 1 })
    );
}

#[test]
fn test_a_gas_price_checked_add_gives_the_sum_up_to_the_largest_u128_and_none_past_it() {
    assert_eq!(
        GasPrice(u128::MAX - 1).checked_add(GasPrice(1)),
        Some(GasPrice(u128::MAX))
    );
    assert_eq!(GasPrice(u128::MAX).checked_add(GasPrice(1)), None);
}

#[test]
fn test_a_gas_price_checked_sub_gives_the_difference_down_to_zero_and_none_below_it() {
    assert_eq!(GasPrice(7).checked_sub(GasPrice(7)), Some(GasPrice(0)));
    assert_eq!(GasPrice(7).checked_sub(GasPrice(8)), None);
}

#[test]
fn test_a_gas_price_displays_as_its_number() {
    assert_eq!(GasPrice(u128::MAX).to_string(), u128::MAX.to_string());
    assert_eq!(GasPrice(0).to_string(), "0");
}

#[test]
fn test_a_non_zero_gas_price_holds_every_price_but_zero() {
    assert_eq!(NonZeroGasPrice::new(GasPrice(0)), None);
    assert_eq!(
        NonZeroGasPrice::new(GasPrice(1)).map(NonZeroGasPrice::get),
        Some(GasPrice(1))
    );
    assert_eq!(
        NonZeroGasPrice::new(GasPrice(u128::MAX)).map(NonZeroGasPrice::get),
        Some(GasPrice(u128::MAX))
    );
    assert_eq!(NonZeroGasPrice::MIN.get(), GasPrice(1));
}

proptest! {
    #[test]
    fn test_a_gas_price_round_trips_through_the_bytes_of_its_u128(price in any::<u128>()) {
        let encoded = GasPrice(price).encode();
        prop_assert_eq!(&encoded, &price.to_le_bytes().to_vec());
        prop_assert_eq!(decode_exact::<GasPrice>(&encoded), Ok(GasPrice(price)));
    }
}
