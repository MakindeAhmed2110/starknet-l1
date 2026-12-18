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

/// Appends `bytes` to `hex` in lowercase hex, two digits a byte, the high digit first.
pub fn push_lower_hex(bytes: &[u8], hex: &mut String) {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    hex.reserve(2 * bytes.len());
    for byte in bytes {
        hex.push(char::from(DIGITS[usize::from(byte >> 4)]));
        hex.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
}

#[cfg(test)]
#[path = "lower_hex_test.rs"]
mod lower_hex_test;
