//! How long the user has been away (for auto-lock, spec F9).

use std::time::Duration;

/// Time since the last keyboard or mouse input anywhere in this Windows session
/// (`GetLastInputInfo`). Handles the 49.7-day tick-count wrap. Cheap; fine to call from a
/// timer every few seconds.
pub fn idle_time() -> Duration {
    unimplemented!("win worker")
}
