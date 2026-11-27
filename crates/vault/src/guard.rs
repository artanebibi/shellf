//! Brute-force guard for the unlock screen (spec Security: "after 5 wrong passwords the wait
//! grows (2 s, 4 s, 8 s, up to 60 s)").
//!
//! Wrong attempt number 5 starts a 2 s wait, number 6 a 4 s wait, then 8, 16, 32 and 60 s
//! for every later one. Wrong recovery keys count too. The state is saved in
//! `unlock-guard.toml` (no machine data), so restarting the app does not reset it.

use std::io;
use std::path::Path;
use std::time::{Duration, SystemTime};

/// Counts wrong unlock attempts and says how long the user must wait.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnlockGuard {
    _private: (),
}

impl UnlockGuard {
    /// Wrong attempts allowed before any wait.
    pub const FREE_ATTEMPTS: u32 = 5;
    /// The longest wait.
    pub const MAX_WAIT: Duration = Duration::from_secs(60);

    /// Reads the saved state. A missing or unreadable file gives a fresh guard.
    pub fn load(path: &Path) -> Self {
        let _ = path;
        unimplemented!("vault worker")
    }

    /// Saves the state (small atomic write).
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let _ = path;
        unimplemented!("vault worker")
    }

    /// Wrong attempts since the last successful unlock.
    pub fn failures(&self) -> u32 {
        unimplemented!("vault worker")
    }

    /// How long the user must still wait before the next attempt, if at all. Never more
    /// than [`Self::MAX_WAIT`], even if the clock was moved back.
    pub fn remaining_wait(&self, now: SystemTime) -> Option<Duration> {
        let _ = now;
        unimplemented!("vault worker")
    }

    /// Records a wrong password or recovery key.
    pub fn record_failure(&mut self, now: SystemTime) {
        let _ = now;
        unimplemented!("vault worker")
    }

    /// Records a successful unlock; clears the counter.
    pub fn record_success(&mut self) {
        unimplemented!("vault worker")
    }
}
