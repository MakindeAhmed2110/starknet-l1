use super::*;

#[test]
fn test_each_lowercase_digit_has_its_value() {
    for (value, digit) in (0_u8..).zip(*b"0123456789abcdef") {
        assert_eq!(lower_hex_digit_value(digit), Some(value));
    }
}

#[test]
fn test_every_other_byte_is_no_digit() {
    for byte in 0..=u8::MAX {
        if !b"0123456789abcdef".contains(&byte) {
            assert_eq!(lower_hex_digit_value(byte), None, "byte {byte}");
        }
    }
}
