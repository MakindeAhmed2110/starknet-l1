//! Persistent alerts for configurable policies (see `docs/agents/ACCOUNT_TX_DESIGN.md`,
//! “Persistent watcher alerts”). The current node still uses `ActiveAlert`.

use core::fmt;

use crate::{
    Decode, DecodeError, Delay, Encode, MAX_BLOCK_TIMESTAMP, OverCapError, Reader, due,
    read_block_timestamp,
};

/// An active watcher alert. Absence represents level zero, with no timestamp.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WatcherAlert {
    level_set_at: u64,
    level: Delay,
}

impl WatcherAlert {
    /// Apply an authorized alert at a block timestamp, in Unix seconds. Every
    /// positive change starts a fresh wait, including a decrease. A clear returns
    /// `None`. Passage of time alone never changes an alert.
    ///
    /// # Errors
    ///
    /// Accepts timestamps from the current level's start (zero if idle) through
    /// `MAX_BLOCK_TIMESTAMP`, inclusive. Only `Delay::Zero` and levels from
    /// `TwoHours` through `TwoWeeks` are valid. Rejects repeated levels and
    /// decreases before the current deadline.
    pub fn transition(
        current: Option<Self>,
        level: Delay,
        timestamp: u64,
    ) -> Result<Option<Self>, AlertTransitionError> {
        if timestamp > MAX_BLOCK_TIMESTAMP
            || current.is_some_and(|alert| timestamp < alert.level_set_at)
        {
            return Err(AlertTransitionError::InvalidTimestamp { timestamp });
        }
        if !level.is_alert_level() {
            return Err(AlertTransitionError::InvalidLevel { level });
        }
        if current.map_or(Delay::Zero, Self::level) == level {
            return Err(AlertTransitionError::Unchanged { level });
        }
        if let Some(alert) = current
            && level < alert.level
            && timestamp < alert.lowering_allowed_at()
        {
            return Err(AlertTransitionError::TooEarly {
                lowering_allowed_at: alert.lowering_allowed_at(),
            });
        }
        Ok((level != Delay::Zero).then_some(Self {
            level_set_at: timestamp,
            level,
        }))
    }

    /// The positive delay imposed by the watcher.
    pub const fn level(self) -> Delay {
        self.level
    }

    /// Block timestamp of the latest change to this level.
    pub const fn level_set_at(self) -> u64 {
        self.level_set_at
    }

    /// First block timestamp at which the watcher may decrease or clear this level.
    pub const fn lowering_allowed_at(self) -> u64 {
        due(self.level_set_at, self.level.seconds())
    }
}

impl Encode for WatcherAlert {
    fn encode_to(&self, out: &mut Vec<u8>) {
        self.level_set_at.encode_to(out);
        self.level.encode_to(out);
    }
}

impl Decode for WatcherAlert {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let timestamp = read_block_timestamp(reader, "WatcherAlert")?;
        let level = Delay::decode_from(reader)?;
        if level == Delay::Zero || !level.is_alert_level() {
            return Err(DecodeError::Invalid {
                type_name: "WatcherAlert",
                reason: "a recorded increase requires a watcher level from two hours through two weeks",
            });
        }
        Ok(Self {
            level_set_at: timestamp,
            level,
        })
    }
}

/// Why a watcher transition failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlertTransitionError {
    /// Outside the block timestamp range or earlier than the previous change.
    InvalidTimestamp { timestamp: u64 },
    /// This duration is valid for another action but cannot be an alert.
    InvalidLevel { level: Delay },
    /// The proposed level equals the current one, including an idle clear.
    Unchanged { level: Delay },
    /// An increase would contradict the previous increase in the history row.
    InconsistentHistory { timestamp: u64, level: Delay },
    /// The retained increases exceed the protocol bound.
    HistoryFull(OverCapError),
    /// Lowering or clearing must wait until the specified Unix second.
    TooEarly { lowering_allowed_at: u64 },
}

impl fmt::Display for AlertTransitionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidTimestamp { timestamp } => {
                write!(formatter, "invalid alert timestamp {timestamp}")
            }
            Self::InvalidLevel { level } => write!(formatter, "invalid alert level {level:?}"),
            Self::InconsistentHistory { timestamp, level } => write!(
                formatter,
                "alert {level:?} at {timestamp} contradicts watcher history"
            ),
            Self::HistoryFull(error) => write!(formatter, "watcher history is full, {error}"),
            Self::Unchanged { level } => write!(formatter, "alert already at {level:?}"),
            Self::TooEarly {
                lowering_allowed_at,
            } => write!(formatter, "cannot lower alert before {lowering_allowed_at}"),
        }
    }
}

impl std::error::Error for AlertTransitionError {}

#[cfg(test)]
#[path = "watcher_alert_test.rs"]
mod watcher_alert_test;
