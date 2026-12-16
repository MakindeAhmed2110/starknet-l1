//! Deadlines use exact Unix seconds of block time (ACCOUNT_TX_DESIGN.md, part 1).

use crate::{DecodeError, Delay, Reader};

/// Reserve this much space above every block timestamp so deadlines fit in a `u64`.
pub const MAX_DELAY_BOUND_SECONDS: u64 = Delay::EightWeeks.seconds();

/// Last valid block timestamp, leaving room for the longest allowed delay.
pub const MAX_BLOCK_TIMESTAMP: u64 = u64::MAX - MAX_DELAY_BOUND_SECONDS;

/// First timestamp at which the delay has elapsed. Zero takes effect immediately.
///
/// # Panics
///
/// If the sum overflows. Block validation and delay bounds rule this out.
pub const fn due(timestamp: u64, delay_seconds: u64) -> u64 {
    timestamp
        .checked_add(delay_seconds)
        .expect("MAX_BLOCK_TIMESTAMP leaves room for MAX_DELAY_BOUND_SECONDS")
}

/// Reads the timestamp of a block that a stored row of `type_name` holds: the time of a
/// request or of an alert, which a rule later delays ([`due`]).
///
/// # Errors
///
/// [`DecodeError::Invalid`] for a time above [`MAX_BLOCK_TIMESTAMP`], which no block wrote,
/// and the reader's error for bytes that end early.
pub fn read_block_timestamp(
    reader: &mut Reader<'_>,
    type_name: &'static str,
) -> Result<u64, DecodeError> {
    let timestamp = reader.read_u64()?;
    if timestamp > MAX_BLOCK_TIMESTAMP {
        return Err(DecodeError::Invalid {
            type_name,
            reason: "a stored time is at most the last timestamp a block may carry",
        });
    }
    Ok(timestamp)
}

#[cfg(test)]
#[path = "block_time_test.rs"]
mod block_time_test;
