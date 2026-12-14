//! Lowercase hex digits, as every text form of this ledger writes bytes.

/// The value of `digit`, one of `0` to `9` and `a` to `f`; `None` for any other byte, an
/// uppercase digit included.
pub const fn lower_hex_digit_value(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        _ => None,
    }
}

#[cfg(test)]
#[path = "lower_hex_test.rs"]
mod lower_hex_test;
