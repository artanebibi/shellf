//! Tab bookkeeping for SSH sessions: labels, status text, which tab is active after a
//! close, and when R reconnects.

/// What a tab shows about its session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TabState {
    Connecting,
    Authenticating,
    Connected,
    /// Over; `reason` is one plain sentence (for example "The remote shell ended.").
    Disconnected {
        reason: String,
    },
}

impl TabState {
    /// Short status word for the status bar.
    pub fn word(&self) -> &'static str {
        match self {
            Self::Connecting => "Connecting",
            Self::Authenticating => "Logging in",
            Self::Connected => "Connected",
            Self::Disconnected { .. } => "Disconnected",
        }
    }

    /// R reconnects only a tab whose session is over.
    pub fn can_reconnect(&self) -> bool {
        matches!(self, Self::Disconnected { .. })
    }
}

/// The tab label: `user@host`, with `:port` when it is not 22. IPv6 hosts get brackets
/// when a port follows.
pub fn tab_label(user: &str, host: &str, port: u16) -> String {
    if port == 22 {
        format!("{user}@{host}")
    } else if host.contains(':') {
        format!("{user}@[{host}]:{port}")
    } else {
        format!("{user}@{host}:{port}")
    }
}

/// What a tab shows (owner feedback item 6): its own name, else the saved session's name,
/// else the host or IP address. Never the remote window title (it can hold the name of
/// the PC the user works on).
pub fn tab_title(own: Option<&str>, saved_name: Option<&str>, host: &str) -> String {
    [own, saved_name]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|n| !n.is_empty())
        .unwrap_or(host)
        .to_string()
}

/// Status bar text for the active tab: `user@host · Connected · 120×32`.
pub fn status_line(label: &str, state: &TabState, cols: u16, rows: u16) -> String {
    match state {
        TabState::Connected => format!("{label} \u{b7} Connected \u{b7} {cols}\u{d7}{rows}"),
        other => format!("{label} \u{b7} {}", other.word()),
    }
}

/// "1 tab" / "3 tabs".
pub fn tab_count(n: usize) -> String {
    if n == 1 {
        "1 tab".to_string()
    } else {
        format!("{n} tabs")
    }
}

/// Which tab becomes active after the tab at `closed` (an index into a list of `len` tabs,
/// before removal) closes, given the active index. Returns an index into the shorter list.
pub fn active_after_close(active: usize, closed: usize, len: usize) -> Option<usize> {
    let remaining = len.checked_sub(1)?;
    if remaining == 0 {
        return None;
    }
    let next = if closed < active {
        active - 1
    } else if closed == active {
        closed.min(remaining - 1)
    } else {
        active
    };
    Some(next.min(remaining - 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        assert_eq!(tab_label("deploy", "web-01", 22), "deploy@web-01");
        assert_eq!(tab_label("deploy", "web-01", 2222), "deploy@web-01:2222");
        assert_eq!(
            tab_label("root", "2001:db8::1", 2222),
            "root@[2001:db8::1]:2222"
        );
        assert_eq!(tab_label("root", "2001:db8::1", 22), "root@2001:db8::1");
    }

    #[test]
    fn titles() {
        assert_eq!(tab_title(Some("prod"), Some("web"), "10.0.0.1"), "prod");
        assert_eq!(tab_title(Some("  "), Some("web"), "10.0.0.1"), "web");
        assert_eq!(tab_title(None, None, "10.0.0.1"), "10.0.0.1");
        assert_eq!(tab_title(None, Some(""), "h"), "h");
    }

    #[test]
    fn status_text() {
        assert_eq!(
            status_line("a@b", &TabState::Connected, 120, 32),
            "a@b \u{b7} Connected \u{b7} 120\u{d7}32"
        );
        assert_eq!(
            status_line("a@b", &TabState::Connecting, 1, 1),
            "a@b \u{b7} Connecting"
        );
        let gone = TabState::Disconnected { reason: "x".into() };
        assert_eq!(status_line("a@b", &gone, 1, 1), "a@b \u{b7} Disconnected");
        assert!(gone.can_reconnect());
        assert!(!TabState::Connected.can_reconnect());
        assert_eq!(tab_count(1), "1 tab");
        assert_eq!(tab_count(0), "0 tabs");
    }

    #[test]
    fn closing_tabs() {
        // Closing the only tab leaves none.
        assert_eq!(active_after_close(0, 0, 1), None);
        // Closing the active last tab picks the new last one.
        assert_eq!(active_after_close(2, 2, 3), Some(1));
        // Closing the active middle tab picks the one that moved into its place.
        assert_eq!(active_after_close(1, 1, 3), Some(1));
        // Closing a tab left of the active one keeps the same session active.
        assert_eq!(active_after_close(2, 0, 3), Some(1));
        // Closing a tab right of it changes nothing.
        assert_eq!(active_after_close(0, 2, 3), Some(0));
    }
}
