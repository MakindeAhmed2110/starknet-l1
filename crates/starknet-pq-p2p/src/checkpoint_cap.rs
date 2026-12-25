//! The most checkpoints a node keeps, for a node set to drop its oldest (design §8.7).

use core::fmt;

/// The smallest cap a node takes. With its last two checkpoints a node still falls back to
/// the one before its last when a reorg reverts the last (design §8.6).
pub const MIN_CHECKPOINT_CAP: usize = 2;

/// The largest cap a node takes (*policy*): a node that would keep more keeps them all.
pub const MAX_CHECKPOINT_CAP: usize = 1_000_000;

/// The most checkpoints a node keeps: once it holds more, its oldest go. From
/// [`MIN_CHECKPOINT_CAP`] to [`MAX_CHECKPOINT_CAP`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CheckpointCap(usize);

impl CheckpointCap {
    /// A cap of `max_checkpoints`; an error if it is below [`MIN_CHECKPOINT_CAP`] or above
    /// [`MAX_CHECKPOINT_CAP`].
    pub const fn new(max_checkpoints: usize) -> Result<Self, CheckpointCapOutOfRange> {
        if max_checkpoints < MIN_CHECKPOINT_CAP || max_checkpoints > MAX_CHECKPOINT_CAP {
            return Err(CheckpointCapOutOfRange {
                value: max_checkpoints,
            });
        }
        Ok(Self(max_checkpoints))
    }

    /// The number of checkpoints: from [`MIN_CHECKPOINT_CAP`] to [`MAX_CHECKPOINT_CAP`].
    pub const fn get(self) -> usize {
        self.0
    }
}

/// A cap of `value` checkpoints was asked for: fewer than [`MIN_CHECKPOINT_CAP`], or more than
/// [`MAX_CHECKPOINT_CAP`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CheckpointCapOutOfRange {
    pub value: usize,
}

impl fmt::Display for CheckpointCapOutOfRange {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "the cap on kept checkpoints is {}, and must be \
             {MIN_CHECKPOINT_CAP}..={MAX_CHECKPOINT_CAP}",
            self.value
        )
    }
}

impl std::error::Error for CheckpointCapOutOfRange {}

#[cfg(test)]
#[path = "checkpoint_cap_test.rs"]
mod checkpoint_cap_test;
