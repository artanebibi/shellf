//! Brute-force guard for the unlock screen (spec Security: "after 5 wrong passwords the wait
//! grows (2 s, 4 s, 8 s, up to 60 s)").
//!
//! Wrong attempt number 5 starts a 2 s wait, number 6 a 4 s wait, then 8, 16, 32 and 60 s
//! for every later one. Wrong recovery keys count too. The state is saved in
//! `unlock-guard.toml` (no machine data), so restarting the app does not reset it.
//!
//! If the clock moves back to before the last failure, the wait restarts from the new time
//! (decision 036): moving the clock back never skips a wait, and a clock that was wrong and
//! then corrected never locks anyone out for longer than one wait (at most 60 s).

use std::io::{self, Write};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// Counts wrong unlock attempts and says how long the user must wait.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnlockGuard {
    failures: u32,
    /// Time of the last wrong attempt, in milliseconds since the Unix epoch.
    last_failure_ms: Option<u64>,
}

/// The file contents.
#[derive(Serialize, Deserialize)]
struct GuardFile {
    failures: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_failure_unix_ms: Option<u64>,
}

fn unix_ms(time: SystemTime) -> u64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(d) => u64::try_from(d.as_millis()).unwrap_or(u64::MAX),
        Err(_) => 0,
    }
}

impl UnlockGuard {
    /// Wrong attempts allowed before any wait.
    pub const FREE_ATTEMPTS: u32 = 5;
    /// The longest wait.
    pub const MAX_WAIT: Duration = Duration::from_secs(60);

    /// Reads the saved state. A missing or unreadable file gives a fresh guard.
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|text| toml::from_str::<GuardFile>(&text).ok())
            .map(|file| Self {
                failures: file.failures,
                last_failure_ms: file.last_failure_unix_ms,
            })
            .unwrap_or_default()
    }

    /// Saves the state (small atomic write).
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let file = GuardFile {
            failures: self.failures,
            last_failure_unix_ms: self.last_failure_ms,
        };
        let text = toml::to_string(&file).map_err(io::Error::other)?;
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        let tmp = std::path::PathBuf::from(tmp);
        let result = (|| {
            let mut out = std::fs::File::create(&tmp)?;
            out.write_all(text.as_bytes())?;
            out.sync_all()?;
            drop(out);
            std::fs::rename(&tmp, path)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result
    }

    /// Wrong attempts since the last successful unlock.
    pub fn failures(&self) -> u32 {
        self.failures
    }

    /// The wait that follows `failures` wrong attempts, counted from the last one.
    pub fn wait_after(failures: u32) -> Duration {
        if failures < Self::FREE_ATTEMPTS {
            return Duration::ZERO;
        }
        // 5 -> 2 s, 6 -> 4 s, ... 9 -> 32 s, then the cap.
        let exponent = failures - Self::FREE_ATTEMPTS + 1;
        if exponent >= 6 {
            Self::MAX_WAIT
        } else {
            Duration::from_secs(1 << exponent).min(Self::MAX_WAIT)
        }
    }

    /// How long the user must still wait before the next attempt, if at all. Never more
    /// than [`Self::MAX_WAIT`].
    ///
    /// Takes `&mut self` because a clock that moved back to before the last wrong attempt
    /// re-anchors that attempt at `now`, so the wait restarts instead of being skipped (or
    /// lasting until the clock catches up). Save the guard after changes as usual.
    pub fn remaining_wait(&mut self, now: SystemTime) -> Option<Duration> {
        let wait = Self::wait_after(self.failures);
        if wait.is_zero() {
            return None;
        }
        let now_ms = unix_ms(now);
        // No stored time (an edited file) anchors at `now`, like a clock that moved back.
        let last_ms = self.last_failure_ms.unwrap_or(now_ms).min(now_ms);
        self.last_failure_ms = Some(last_ms);
        let elapsed = Duration::from_millis(now_ms - last_ms);
        let remaining = wait.saturating_sub(elapsed).min(Self::MAX_WAIT);
        (!remaining.is_zero()).then_some(remaining)
    }

    /// Records a wrong password or recovery key.
    pub fn record_failure(&mut self, now: SystemTime) {
        self.failures = self.failures.saturating_add(1);
        self.last_failure_ms = Some(unix_ms(now));
    }

    /// Records a successful unlock; clears the counter.
    pub fn record_success(&mut self) {
        self.failures = 0;
        self.last_failure_ms = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(secs: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(1_800_000_000 + secs)
    }

    #[test]
    fn exact_wait_sequence() {
        let mut guard = UnlockGuard::default();
        let expected = [0, 0, 0, 0, 2, 4, 8, 16, 32, 60, 60, 60, 60];
        for (i, &secs) in expected.iter().enumerate() {
            let now = at(i as u64 * 1000);
            guard.record_failure(now);
            assert_eq!(guard.failures(), i as u32 + 1);
            assert_eq!(
                guard.remaining_wait(now),
                (secs > 0).then(|| Duration::from_secs(secs)),
                "after wrong attempt {}",
                i + 1
            );
        }
        assert_eq!(
            UnlockGuard::wait_after(u32::MAX),
            Duration::from_secs(60),
            "no overflow"
        );
    }

    #[test]
    fn wait_counts_down() {
        let mut guard = UnlockGuard::default();
        for _ in 0..6 {
            guard.record_failure(at(0));
        }
        assert_eq!(guard.remaining_wait(at(0)), Some(Duration::from_secs(4)));
        assert_eq!(guard.remaining_wait(at(1)), Some(Duration::from_secs(3)));
        assert_eq!(guard.remaining_wait(at(4)), None);
        assert_eq!(guard.remaining_wait(at(100)), None);
    }

    #[test]
    fn success_clears() {
        let mut guard = UnlockGuard::default();
        for _ in 0..7 {
            guard.record_failure(at(0));
        }
        guard.record_success();
        assert_eq!(guard.failures(), 0);
        assert_eq!(guard.remaining_wait(at(0)), None);
        assert_eq!(guard, UnlockGuard::default());
    }

    #[test]
    fn clock_moved_back_restarts_the_wait() {
        let mut guard = UnlockGuard::default();
        for _ in 0..20 {
            guard.record_failure(at(10_000));
        }
        // Moving the clock back never skips the wait...
        assert_eq!(
            guard.remaining_wait(at(10_000 - 30)),
            Some(Duration::from_secs(60))
        );
        // ...it restarts from the new time and then counts down normally.
        assert_eq!(
            guard.remaining_wait(at(10_000 - 30 + 59)),
            Some(Duration::from_secs(1))
        );
        assert_eq!(guard.remaining_wait(at(10_000 - 30 + 60)), None);

        // A big jump back (a corrected clock) costs one wait, not hours.
        let mut guard = UnlockGuard::default();
        for _ in 0..20 {
            guard.record_failure(at(100_000));
        }
        assert_eq!(guard.remaining_wait(at(0)), Some(Duration::from_secs(60)));
        assert_eq!(guard.remaining_wait(at(60)), None);
        // Even a time before 1970 never gives more than one wait.
        let mut guard = UnlockGuard::default();
        for _ in 0..20 {
            guard.record_failure(at(5));
        }
        assert_eq!(
            guard.remaining_wait(UNIX_EPOCH),
            Some(Duration::from_secs(60))
        );
        for back in [1, 30, 59, 60, 61, 3600, 10_000] {
            let mut guard = UnlockGuard::default();
            for _ in 0..20 {
                guard.record_failure(at(10_000));
            }
            let wait = guard.remaining_wait(at(10_000 - back));
            assert_eq!(wait, Some(UnlockGuard::MAX_WAIT), "{back}");
        }
    }

    #[test]
    fn missing_timestamp_still_waits() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("unlock-guard.toml");
        std::fs::write(&path, "failures = 7\n").expect("write");
        let mut guard = UnlockGuard::load(&path);
        assert_eq!(guard.failures(), 7);
        assert_eq!(guard.remaining_wait(at(0)), Some(Duration::from_secs(8)));
        assert_eq!(guard.remaining_wait(at(3)), Some(Duration::from_secs(5)));
        assert_eq!(guard.remaining_wait(at(8)), None);
        // Few failures and no time: no wait.
        std::fs::write(&path, "failures = 2\n").expect("write");
        assert_eq!(UnlockGuard::load(&path).remaining_wait(at(0)), None);
    }

    #[test]
    fn persistence_round_trip() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("unlock-guard.toml");
        assert_eq!(UnlockGuard::load(&path), UnlockGuard::default());
        let mut guard = UnlockGuard::default();
        for _ in 0..6 {
            guard.record_failure(at(5));
        }
        guard.save(&path).expect("save");
        let mut back = UnlockGuard::load(&path);
        assert_eq!(back, guard);
        assert_eq!(back.remaining_wait(at(6)), Some(Duration::from_secs(3)));
        assert!(!dir.path().join("unlock-guard.toml.tmp").exists());
        let text = std::fs::read_to_string(&path).expect("read");
        assert!(text.contains("failures = 6"), "{text}");

        UnlockGuard::default().save(&path).expect("save");
        assert_eq!(UnlockGuard::load(&path), UnlockGuard::default());
    }

    #[test]
    fn garbled_file_gives_fresh_guard() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("unlock-guard.toml");
        for garbage in [
            &b"failures = \"many\""[..],
            b"\xff\xfe\x00 not toml",
            b"failures = -3",
            b"",
        ] {
            std::fs::write(&path, garbage).expect("write");
            assert_eq!(UnlockGuard::load(&path), UnlockGuard::default());
        }
    }
}
