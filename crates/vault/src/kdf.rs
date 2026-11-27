//! Argon2id settings and calibration (spec Security: "at least 64 MiB of memory and 3 passes,
//! tuned on first run to take about 1 second on that PC").

use std::time::Duration;

/// Argon2id cost settings, stored in the vault header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KdfParams {
    /// Memory in KiB.
    pub memory_kib: u32,
    /// Number of passes.
    pub iterations: u32,
    /// Lanes.
    pub parallelism: u32,
}

impl KdfParams {
    /// The floor from the spec: 64 MiB and 3 passes. `UnlockedVault::create` and
    /// `change_password` refuse anything weaker (except with the `test-support` feature).
    pub const MINIMUM: KdfParams = KdfParams {
        memory_kib: 64 * 1024,
        iterations: 3,
        parallelism: 1,
    };

    /// Tunes the settings on this PC so one derivation takes about `target` (the app passes
    /// 1 s) and never more than 2 s, never below [`Self::MINIMUM`].
    ///
    /// *Slow:* runs trial derivations for a few seconds. Background thread only.
    pub fn calibrate(target: Duration) -> KdfParams {
        let _ = target;
        unimplemented!("vault worker")
    }

    /// Tiny settings so tests run fast. Never use these for a real vault.
    #[cfg(any(test, feature = "test-support"))]
    pub fn insecure_for_tests() -> KdfParams {
        unimplemented!("vault worker")
    }
}
