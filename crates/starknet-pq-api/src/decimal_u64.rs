//! How the API writes a 64-bit number that has no type of its own in the ledger, such as a
//! time or a count of seconds.

use serde::{Serialize, Serializer};

/// A 64-bit number written as a decimal string. A JSON number is exact only up to 2^53 in
/// most clients, so the API writes no integer wider than 32 bits as one: the ledger's own
/// 64-bit types (`Height`, `Nonce`, `GasAmount`, `NetworkId`) serialize the same way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecimalU64(pub u64);

impl Serialize for DecimalU64 {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&self.0)
    }
}

/// `text` as the number it is the canonical decimal of, or `None`: digits alone, with no
/// sign and no leading zero, of a number that fits 64 bits.
pub fn u64_from_decimal(text: &str) -> Option<u64> {
    let is_canonical =
        text.bytes().all(|byte| byte.is_ascii_digit()) && (text == "0" || !text.starts_with('0'));
    if !is_canonical {
        return None;
    }
    // An empty string and a number past `u64::MAX` fail to parse.
    text.parse().ok()
}

#[cfg(test)]
#[path = "decimal_u64_test.rs"]
mod decimal_u64_test;
