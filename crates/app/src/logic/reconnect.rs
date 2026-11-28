//! Auto-reconnect (spec F2 "Keys", per session): when a connection drops unexpectedly,
//! try again after 2, 5, 10, 30 and 60 seconds, then every 60 seconds until it works or
//! the user stops it with Esc (decision 086). Only a lost connection or an unreachable
//! server is retried, never a close during the login (decision 066).

use std::time::{Duration, Instant};

/// Waits before each try, in seconds. Later tries reuse the last one.
pub const DELAYS_SECS: [u64; 5] = [2, 5, 10, 30, 60];

/// How a session ended, as far as auto-reconnect cares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndKind {
    /// The remote shell ended (for example `exit`).
    Exited,
    /// The user closed it, or shellf did (lock with "disconnect on lock").
    ByUser,
    /// The login was refused or cancelled.
    AuthFailed,
    /// The host key was not trusted or has changed.
    HostKey,
    /// The server could not be reached in time.
    Timeout,
    /// The server stopped answering during the login or while opening the terminal.
    LoginTimeout,
    /// The connection was lost.
    Network,
    Other,
}

impl EndKind {
    /// Only a lost or unreachable connection is retried by itself.
    pub fn retries(self) -> bool {
        matches!(self, Self::Timeout | Self::Network)
    }
}

/// How far the attempt that closed got.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reached {
    /// Before the login began (TCP connect, key exchange).
    Connecting,
    /// During the login, or while the terminal was being opened.
    Authenticating,
    /// The shell was running.
    Connected,
}

/// Decision 066: retry only a connection that was up and got lost, or a server that could
/// not be reached before the login began. A close while logging in is never retried, so
/// a server that refuses logins (or answers "too many authentication failures") is not
/// hammered.
pub fn should_retry(reached: Reached, kind: EndKind) -> bool {
    match reached {
        Reached::Authenticating => false,
        Reached::Connecting | Reached::Connected => kind.retries(),
    }
}

/// A connection must stay up this long before the waits start again from 2 s.
pub const STABLE_AFTER: Duration = Duration::from_secs(30);

/// The wait before try number `attempt` (0 for the first).
pub fn delay(attempt: usize) -> Duration {
    let secs = DELAYS_SECS
        .get(attempt)
        .copied()
        .unwrap_or(DELAYS_SECS[DELAYS_SECS.len() - 1]);
    Duration::from_secs(secs)
}

/// One session's retry state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Backoff {
    /// Tries started since the last good connection.
    attempts: usize,
    /// When the next try starts, while one is waiting.
    due: Option<Instant>,
    /// When the current connection came up.
    up_since: Option<Instant>,
}

impl Backoff {
    /// The connection dropped: plan the next try. Returns when it starts. A connection that
    /// stayed up for [`STABLE_AFTER`] starts the waits again from the first one.
    pub fn schedule(&mut self, now: Instant) -> Instant {
        if let Some(up) = self.up_since.take()
            && now.saturating_duration_since(up) >= STABLE_AFTER
        {
            self.attempts = 0;
        }
        let due = now + delay(self.attempts);
        self.due = Some(due);
        due
    }

    /// True once the waiting try should start; it then counts as started.
    pub fn take_due(&mut self, now: Instant) -> bool {
        match self.due {
            Some(due) if now >= due => {
                self.due = None;
                self.attempts += 1;
                true
            }
            _ => false,
        }
    }

    /// Whole seconds left until the next try (rounded up), while one is waiting.
    pub fn seconds_left(&self, now: Instant) -> Option<u64> {
        let due = self.due?;
        let left = due.saturating_duration_since(now);
        Some(left.as_millis().div_ceil(1000) as u64)
    }

    pub fn is_waiting(&self) -> bool {
        self.due.is_some()
    }

    /// Esc, a manual reconnect or closing the tab: no try waits any more.
    pub fn stop(&mut self) {
        self.due = None;
    }

    /// The session connected at `now`. The waits start again from the first one only once
    /// it stayed up for [`STABLE_AFTER`] (see [`Self::schedule`]).
    pub fn connected(&mut self, now: Instant) {
        self.due = None;
        self.up_since = Some(now);
    }

    /// The connection ended without a retry (for example the shell exited).
    pub fn ended(&mut self, now: Instant) {
        if let Some(up) = self.up_since.take()
            && now.saturating_duration_since(up) >= STABLE_AFTER
        {
            self.attempts = 0;
        }
    }
}

/// The banner text while a try waits.
pub fn banner(seconds: u64) -> String {
    format!("Connection lost. Reconnecting in {seconds} s\u{2026} (Esc stops)")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delays_follow_the_schedule_then_stay_at_a_minute() {
        let secs: Vec<u64> = (0..7).map(|a| delay(a).as_secs()).collect();
        assert_eq!(secs, [2, 5, 10, 30, 60, 60, 60]);
    }

    #[test]
    fn only_lost_connections_retry() {
        assert!(EndKind::Network.retries());
        assert!(EndKind::Timeout.retries());
        for kind in [
            EndKind::Exited,
            EndKind::ByUser,
            EndKind::AuthFailed,
            EndKind::HostKey,
            EndKind::LoginTimeout,
            EndKind::Other,
        ] {
            assert!(!kind.retries(), "{kind:?}");
        }
    }

    #[test]
    fn backoff_counts_tries_and_resets() {
        let start = Instant::now();
        let mut b = Backoff::default();
        assert!(!b.is_waiting());
        let due = b.schedule(start);
        assert_eq!(due - start, Duration::from_secs(2));
        assert_eq!(b.seconds_left(start), Some(2));
        assert_eq!(b.seconds_left(start + Duration::from_millis(1500)), Some(1));
        assert!(!b.take_due(start + Duration::from_secs(1)));
        assert!(b.take_due(start + Duration::from_secs(2)));
        assert!(!b.is_waiting());
        // Second drop: 5 s.
        let due = b.schedule(start);
        assert_eq!(due - start, Duration::from_secs(5));
        b.stop();
        assert!(!b.take_due(start + Duration::from_secs(60)));
        assert_eq!(b.seconds_left(start), None);
        // A connection that stayed up 30 s starts again at 2 s.
        b.connected(start);
        assert_eq!(
            b.schedule(start + STABLE_AFTER) - (start + STABLE_AFTER),
            Duration::from_secs(2)
        );
        assert!(banner(5).contains("5 s"));
    }

    #[test]
    fn a_link_that_drops_right_after_login_keeps_backing_off() {
        let start = Instant::now();
        let mut b = Backoff::default();
        let mut waits = Vec::new();
        let mut now = start;
        for _ in 0..4 {
            let due = b.schedule(now);
            waits.push((due - now).as_secs());
            assert!(b.take_due(due));
            // It connects, then drops after 3 s.
            b.connected(due);
            now = due + Duration::from_secs(3);
        }
        assert_eq!(waits, [2, 5, 10, 30]);
    }

    #[test]
    fn only_lost_or_unreachable_connections_retry_never_a_login() {
        use Reached::*;
        assert!(should_retry(Connected, EndKind::Network));
        assert!(should_retry(Connected, EndKind::Timeout));
        assert!(should_retry(Connecting, EndKind::Network));
        assert!(should_retry(Connecting, EndKind::Timeout));
        for kind in [
            EndKind::Network,
            EndKind::Timeout,
            EndKind::LoginTimeout,
            EndKind::AuthFailed,
            EndKind::Other,
        ] {
            assert!(!should_retry(Authenticating, kind), "{kind:?}");
        }
        assert!(!should_retry(Connected, EndKind::LoginTimeout));
        assert!(!should_retry(Connected, EndKind::Exited));
        assert!(!should_retry(Connecting, EndKind::HostKey));
    }
}
