//! What a check found and how the shown state follows from it (spec F14 "States").

use std::time::{Duration, SystemTime};

use shellf_core::StatusMethod;

/// The state shown for one machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Checks are off for this machine, or none has finished yet after an unlock.
    NotChecked,
    /// The first check (or a "Check now") is running.
    Checking,
    /// The SSH port answered (or, with the ping-only method, the host answered).
    Online { latency: Duration },
    /// The host answers ping but its SSH port is closed.
    PingOnly { latency: Duration },
    /// Nothing answered; `since` is when the machine was first seen offline.
    Offline { since: SystemTime },
    /// Behind a jump host whose session is not open: it cannot be checked (decision 130).
    BehindJump,
}

impl State {
    /// A short word for the sidebar tooltip and the map card.
    pub fn label(&self) -> &'static str {
        match self {
            Self::NotChecked => "Not checked",
            Self::Checking => "Checking",
            Self::Online { .. } => "Online",
            Self::PingOnly { .. } => "Ping only",
            Self::Offline { .. } => "Offline",
            Self::BehindJump => "Unknown, behind jump host",
        }
    }

    /// The round trip, when something answered.
    pub fn latency(&self) -> Option<Duration> {
        match self {
            Self::Online { latency } | Self::PingOnly { latency } => Some(*latency),
            _ => None,
        }
    }
}

/// The raw answers of one check. `None` = that probe was not run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    /// ICMP echo: `Some(Some(time))` answered, `Some(None)` no answer.
    pub ping: Option<Option<Duration>>,
    /// TCP connect to the SSH port: `Some(Some(time))` connected, `Some(None)` refused or
    /// timed out.
    pub port: Option<Option<Duration>>,
    /// The machine sits behind a jump host whose session is not open: nothing was tried.
    pub behind_jump: bool,
}

/// The new state after a check. `previous` keeps the "offline since" time while a machine
/// stays offline.
pub fn next_state(
    previous: State,
    method: StatusMethod,
    outcome: Outcome,
    now: SystemTime,
) -> State {
    if outcome.behind_jump {
        return State::BehindJump;
    }
    let ping = outcome.ping.flatten();
    let port = outcome.port.flatten();
    let state = match (method, port, ping) {
        // The ping time is the better latency figure: a TCP connect adds the server's
        // accept time.
        (_, Some(port), ping) => Some(State::Online {
            latency: ping.unwrap_or(port),
        }),
        (StatusMethod::Ping, None, Some(ping)) => Some(State::Online { latency: ping }),
        (_, None, Some(ping)) if outcome.port.is_some() => Some(State::PingOnly { latency: ping }),
        (_, None, Some(ping)) => Some(State::Online { latency: ping }),
        (_, None, None) => None,
    };
    state.unwrap_or(match previous {
        State::Offline { since } => State::Offline { since },
        _ => State::Offline { since: now },
    })
}

/// Counts for the status bar ("42 online · 3 offline").
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub online: usize,
    pub ping_only: usize,
    pub offline: usize,
    pub unknown: usize,
}

impl Summary {
    /// Counts the given states; `NotChecked` is not counted.
    pub fn of<'a>(states: impl IntoIterator<Item = &'a State>) -> Self {
        let mut summary = Self::default();
        for state in states {
            match state {
                State::Online { .. } => summary.online += 1,
                State::PingOnly { .. } => summary.ping_only += 1,
                State::Offline { .. } => summary.offline += 1,
                State::BehindJump | State::Checking => summary.unknown += 1,
                State::NotChecked => {}
            }
        }
        summary
    }

    /// The status bar text, or `None` when no machine is checked.
    pub fn text(&self) -> Option<String> {
        if *self == Self::default() {
            return None;
        }
        let mut parts = vec![
            format!("{} online", self.online),
            format!("{} offline", self.offline),
        ];
        if self.ping_only > 0 {
            parts.insert(1, format!("{} ping only", self.ping_only));
        }
        if self.unknown > 0 {
            parts.push(format!("{} unknown", self.unknown));
        }
        Some(parts.join(" · "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS5: Duration = Duration::from_millis(5);
    const MS9: Duration = Duration::from_millis(9);

    fn at(secs: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(secs)
    }

    fn both(ping: Option<Duration>, port: Option<Duration>) -> Outcome {
        Outcome {
            ping: Some(ping),
            port: Some(port),
            behind_jump: false,
        }
    }

    #[test]
    fn port_answers_means_online_with_ping_latency() {
        let s = next_state(
            State::NotChecked,
            StatusMethod::Both,
            both(Some(MS5), Some(MS9)),
            at(1),
        );
        assert_eq!(s, State::Online { latency: MS5 });
        let s = next_state(
            State::NotChecked,
            StatusMethod::Both,
            both(None, Some(MS9)),
            at(1),
        );
        assert_eq!(s, State::Online { latency: MS9 });
    }

    #[test]
    fn ping_without_port_is_ping_only() {
        let s = next_state(
            State::NotChecked,
            StatusMethod::Both,
            both(Some(MS5), None),
            at(1),
        );
        assert_eq!(s, State::PingOnly { latency: MS5 });
    }

    #[test]
    fn ping_method_reply_is_online() {
        let outcome = Outcome {
            ping: Some(Some(MS5)),
            ..Outcome::default()
        };
        let s = next_state(State::NotChecked, StatusMethod::Ping, outcome, at(1));
        assert_eq!(s, State::Online { latency: MS5 });
    }

    #[test]
    fn offline_keeps_first_time() {
        let s = next_state(
            State::Online { latency: MS5 },
            StatusMethod::Both,
            both(None, None),
            at(10),
        );
        assert_eq!(s, State::Offline { since: at(10) });
        let s = next_state(s, StatusMethod::Both, both(None, None), at(70));
        assert_eq!(s, State::Offline { since: at(10) });
        let s = next_state(s, StatusMethod::Both, both(None, Some(MS9)), at(130));
        assert_eq!(s, State::Online { latency: MS9 });
    }

    #[test]
    fn behind_jump_wins() {
        let outcome = Outcome {
            behind_jump: true,
            ..Outcome::default()
        };
        let s = next_state(
            State::Online { latency: MS5 },
            StatusMethod::Both,
            outcome,
            at(1),
        );
        assert_eq!(s, State::BehindJump);
    }

    #[test]
    fn summary_text() {
        let states = [
            State::Online { latency: MS5 },
            State::Online { latency: MS9 },
            State::Offline { since: at(1) },
            State::NotChecked,
        ];
        assert_eq!(
            Summary::of(&states).text().as_deref(),
            Some("2 online · 1 offline")
        );
        let states = [State::PingOnly { latency: MS5 }, State::BehindJump];
        assert_eq!(
            Summary::of(&states).text().as_deref(),
            Some("0 online · 1 ping only · 0 offline · 1 unknown")
        );
        assert_eq!(Summary::of(&[State::NotChecked]).text(), None);
    }
}
