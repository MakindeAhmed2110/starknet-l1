//! One persistent watcher row (ACCOUNT_TX_DESIGN.md, “Watcher history”).

use crate::encoding::{decode_option, encode_option};
use crate::{
    AlertTransitionError, Decode, DecodeError, Delay, Encode, Reader, WatcherAlert, WatcherHistory,
};

/// An alert and its retained raises move together, including on rollback.
/// Clearing the current alert keeps the raises needed by pending policy changes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WatcherState {
    current: Option<WatcherAlert>,
    history: WatcherHistory,
}

impl WatcherState {
    /// Apply an authorized increase, decrease or clear at this block timestamp.
    ///
    /// # Errors
    ///
    /// An invalid transition leaves both the alert and the history unchanged.
    pub fn transition(&mut self, level: Delay, timestamp: u64) -> Result<(), AlertTransitionError> {
        self.current = self.history.transition(self.current, level, timestamp)?;
        Ok(())
    }

    /// A cleared watcher has no current level or timestamp.
    pub const fn current(&self) -> Option<WatcherAlert> {
        self.current
    }

    /// Strict increases in block order, including those preceding a clear.
    pub const fn history(&self) -> &WatcherHistory {
        &self.history
    }
}

impl Encode for WatcherState {
    fn encode_to(&self, out: &mut Vec<u8>) {
        encode_option(self.current.as_ref(), out);
        self.history.encode_to(out);
    }
}

impl Decode for WatcherState {
    fn decode_from(reader: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let current: Option<WatcherAlert> = decode_option(reader, "WatcherState.current")?;
        let history = WatcherHistory::decode_from(reader)?;
        // The only positive changes after the last recorded raise are decreases.
        if let Some(alert) = current
            && !history.increases().last().is_some_and(|last| {
                *last == alert
                    || (alert.level() < last.level()
                        && alert.level_set_at() >= last.lowering_allowed_at())
            })
        {
            return Err(DecodeError::Invalid {
                type_name: "WatcherState",
                reason: "current alert must match the last raise or a subsequent decrease",
            });
        }
        Ok(Self { current, history })
    }
}

#[cfg(test)]
#[path = "watcher_state_test.rs"]
mod watcher_state_test;
