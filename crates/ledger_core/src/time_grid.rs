//! The grid of times at which something becomes due (`docs/agents/ACCOUNT_TX_DESIGN.md`,
//! part 1): a transfer's release time, the time a pending config change is due, the expiry of
//! an alert, and the end of the spacing between two changes.
//!
//! Every such time is rounded up to a multiple of a network's `TIME_GRID`, so that a block's
//! result is the same for every timestamp inside one grid cell. Times are block timestamps, in
//! seconds since the Unix epoch, and delays are in seconds.
//!
//! A block's timestamp is at most [`MAX_BLOCK_TIMESTAMP`], which leaves room above it for the
//! longest delay and the widest grid: no due time overflows.

use core::fmt;
use core::num::NonZeroU64;

use crate::delay_bounds::MAX_DELAY_BOUND_SECONDS;
use crate::encoding::{DecodeError, Encode, Reader};

/// The last timestamp a block may carry, in seconds since the Unix epoch. A header stamped
/// later is invalid, and nothing executes at a later time.
///
/// It is two of the longest delay below `u64::MAX`: a delay and a network's time grid are
/// each at most [`MAX_DELAY_BOUND_SECONDS`], so a time delayed from a block's timestamp and
/// rounded up to the grid fits a `u64` ([`TimeGrid::due`]).
pub const MAX_BLOCK_TIMESTAMP: u64 = u64::MAX - 2 * MAX_DELAY_BOUND_SECONDS;

/// Reads the timestamp of a block that a stored row of `type_name` holds: the time of a
/// request or of an alert, which a rule later delays ([`TimeGrid::due`]).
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

/// A grid of zero seconds, which is no grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ZeroTimeGrid;

impl fmt::Display for ZeroTimeGrid {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "a time grid of 0 s: a network's is at least 1")
    }
}

impl std::error::Error for ZeroTimeGrid {}

/// A network's `TIME_GRID`: the number of seconds, at least 1, that every due time is a
/// multiple of. A grid of 1 rounds nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TimeGrid {
    seconds: NonZeroU64,
}

impl TimeGrid {
    /// The grid of `seconds`.
    ///
    /// # Errors
    ///
    /// [`ZeroTimeGrid`] when `seconds` is 0.
    pub const fn new(seconds: u64) -> Result<Self, ZeroTimeGrid> {
        match NonZeroU64::new(seconds) {
            Some(seconds) => Ok(Self { seconds }),
            None => Err(ZeroTimeGrid),
        }
    }

    /// The grid's cell, in seconds.
    pub const fn seconds(self) -> u64 {
        self.seconds.get()
    }

    /// The cell of the grid that `time` is in: the times from one multiple of the grid up to
    /// the next, counted from the cell that starts at 0. A time [`Self::due`] rounded is the
    /// start of a cell, so whatever is due at one timestamp of a cell is due at every
    /// timestamp of it.
    pub const fn cell(self, time: u64) -> u64 {
        time / self.seconds.get()
    }

    /// `due(time, delay_seconds)` of the design: the first block timestamp at which something
    /// requested in a block of timestamp `time`, with a delay of `delay_seconds`, is in force.
    /// With no delay it is `time` itself, not rounded: the same block. Otherwise it is
    /// `time + delay_seconds` rounded up to a multiple of the grid, so it is never early and
    /// is late by less than one cell.
    ///
    /// `time` is a block's timestamp, at most [`MAX_BLOCK_TIMESTAMP`]; `delay_seconds` is a
    /// delay of a config or a step of a network's alerts, and the grid is a network's, each
    /// at most [`MAX_DELAY_BOUND_SECONDS`].
    ///
    /// # Panics
    ///
    /// When the rounded time does not fit a `u64`, which those bounds rule out.
    pub const fn due(self, time: u64, delay_seconds: u64) -> u64 {
        if delay_seconds == 0 {
            return time;
        }
        time.checked_add(delay_seconds)
            .expect(
                "a block's timestamp is at most MAX_BLOCK_TIMESTAMP and a delay at most \
                 MAX_DELAY_BOUND_SECONDS",
            )
            .checked_next_multiple_of(self.seconds.get())
            .expect(
                "a block's timestamp is at most MAX_BLOCK_TIMESTAMP, and a delay and the grid \
                 are each at most MAX_DELAY_BOUND_SECONDS",
            )
    }
}

/// The grid's seconds, a `u64`.
impl Encode for TimeGrid {
    fn encode_to(&self, out: &mut Vec<u8>) {
        let Self { seconds } = self;
        seconds.get().encode_to(out);
    }
}

#[cfg(test)]
#[path = "time_grid_test.rs"]
mod time_grid_test;
