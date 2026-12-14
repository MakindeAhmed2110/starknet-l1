//! The wall clock as the node reads it: whole seconds since the Unix epoch.

use std::time::{SystemTime, UNIX_EPOCH};

/// The seconds since the Unix epoch on this machine's clock. A clock set before 1970 reads
/// as 0.
pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}
