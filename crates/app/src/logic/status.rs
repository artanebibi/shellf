//! Status checks (spec F14): which machines the checker gets, and the words shown for a state.

use std::collections::HashSet;
use std::time::{Duration, SystemTime};

use shellf_core::{Session, SessionId, VaultData};
use shellf_status::{State, Target};
use zeroize::Zeroizing;

/// Every session with checks on, with only the fields a check needs. A session behind
/// jump hosts is checked through the last one (decision 130); a jump host that is no longer
/// saved makes the session uncheckable, so it is left out.
pub fn targets(data: &VaultData) -> Vec<Target> {
    let saved: HashSet<SessionId> = data.sessions.iter().map(|s| s.id).collect();
    data.sessions
        .iter()
        .filter(|s| s.status.enabled)
        .filter_map(|s| target(s, &saved))
        .collect()
}

/// One session for "Check now", whether or not its checks are on. `None` when it has no
/// host or a jump host that is no longer saved.
pub fn target_of(data: &VaultData, id: SessionId) -> Option<Target> {
    let saved: HashSet<SessionId> = data.sessions.iter().map(|s| s.id).collect();
    data.sessions
        .iter()
        .find(|s| s.id == id)
        .and_then(|s| target(s, &saved))
}

fn target(s: &Session, saved: &HashSet<SessionId>) -> Option<Target> {
    if s.host.trim().is_empty() || !s.network.jump.iter().all(|j| saved.contains(j)) {
        return None;
    }
    Some(Target {
        id: s.id,
        host: Zeroizing::new(s.host.trim().to_owned()),
        port: s.port,
        method: s.status.method,
        interval: Duration::from_secs(u64::from(s.status.interval())),
        jump: s.network.jump.last().copied(),
    })
}

/// The longer description: "Online · 12 ms", "Offline since 14:02". `local_hm` turns a time
/// into the local hour and minute.
pub fn describe(state: &State, local_hm: impl Fn(SystemTime) -> Option<(u16, u16)>) -> String {
    match state {
        State::Online { latency } | State::PingOnly { latency } => {
            format!("{} · {} ms", state.label(), latency.as_millis())
        }
        State::Offline { since } => match local_hm(*since) {
            Some((h, m)) => format!("Offline since {h:02}:{m:02}"),
            None => "Offline".to_owned(),
        },
        _ => state.label().to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shellf_core::{Auth, CountryCode, Location, Session, StatusMethod};

    fn session(host: &str, enabled: bool) -> Session {
        let mut s = Session::new(
            "",
            host,
            "u",
            Location::country(CountryCode::parse("DE").expect("code")),
            Auth::Agent,
        );
        s.status.enabled = enabled;
        s
    }

    #[test]
    fn only_enabled_sessions_with_known_jumps() {
        let on = session("a", true);
        let off = session("b", false);
        let mut behind = session("c", true);
        behind.network.jump = vec![off.id, on.id];
        behind.status.interval_secs = 1;
        behind.status.method = StatusMethod::Port;
        let mut lost = session("d", true);
        lost.network.jump = vec![SessionId::new()];
        let data = VaultData {
            sessions: vec![on.clone(), off, behind.clone(), lost],
            ..VaultData::default()
        };
        let list = targets(&data);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, on.id);
        assert_eq!(list[0].jump, None);
        assert_eq!(list[1].jump, Some(on.id));
        assert_eq!(list[1].interval, Duration::from_secs(10));
        assert_eq!(list[1].method, StatusMethod::Port);
    }

    #[test]
    fn check_now_target_even_with_checks_off() {
        let off = session("b", false);
        let empty = session("  ", false);
        let data = VaultData {
            sessions: vec![off.clone(), empty.clone()],
            ..VaultData::default()
        };
        assert_eq!(target_of(&data, off.id).map(|t| t.id), Some(off.id));
        assert!(target_of(&data, empty.id).is_none());
        assert!(target_of(&data, SessionId::new()).is_none());
    }

    #[test]
    fn descriptions() {
        let hm = |_| Some((14, 2));
        let online = State::Online {
            latency: Duration::from_millis(12),
        };
        assert_eq!(describe(&online, hm), "Online · 12 ms");
        let offline = State::Offline {
            since: SystemTime::UNIX_EPOCH,
        };
        assert_eq!(describe(&offline, hm), "Offline since 14:02");
        assert_eq!(describe(&offline, |_| None), "Offline");
        assert_eq!(
            describe(&State::BehindJump, hm),
            "Unknown, behind jump host"
        );
    }
}
