use proptest::prelude::*;

use super::*;

#[test]
fn test_a_number_is_written_as_its_decimal_string_up_to_the_largest() {
    for (number, expected) in [
        (0, "\"0\""),
        (9_007_199_254_740_993, "\"9007199254740993\""),
        (u64::MAX, "\"18446744073709551615\""),
    ] {
        assert_eq!(
            serde_json::to_string(&DecimalU64(number)).unwrap(),
            expected
        );
    }
}

#[test]
fn test_reads_the_largest_number_and_refuses_the_first_past_it() {
    assert_eq!(u64_from_decimal("18446744073709551615"), Some(u64::MAX));
    assert_eq!(u64_from_decimal("18446744073709551616"), None);
}

#[test]
fn test_refuses_what_is_not_the_canonical_decimal() {
    for text in [
        "", "012", "00", "+12", "-1", "1 ", " 1", "0x10", "1e3", "１２",
    ] {
        assert_eq!(u64_from_decimal(text), None, "{text:?}");
    }
    assert_eq!(u64_from_decimal("0"), Some(0));
}

proptest! {
    #[test]
    fn test_reading_what_was_written_gives_the_number_back(number: u64) {
        let written = serde_json::to_value(DecimalU64(number)).unwrap();
        prop_assert_eq!(u64_from_decimal(written.as_str().unwrap()), Some(number));
    }
}
