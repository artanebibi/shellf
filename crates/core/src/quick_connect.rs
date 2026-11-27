//! The quick connect box (spec F1): "type `user@host:port` and press Enter".
//!
//! Accepted forms: `host`, `host:port`, `user@host`, `user@host:port`, an `ssh://` prefix,
//! and IPv6 addresses either in brackets (`user@[2001:db8::1]:2222`) or bare without a port
//! (`fe80::1`). The port defaults to 22. A missing user is allowed; the caller asks for it.

use std::fmt;

/// Where to connect, as typed in the quick connect box. `Debug` hides the host and user.
#[derive(Clone, PartialEq, Eq)]
pub struct QuickTarget {
    /// The user name, if one was typed.
    pub user: Option<String>,
    /// Host name or IP address (IPv6 without brackets).
    pub host: String,
    /// TCP port.
    pub port: u16,
}

impl fmt::Debug for QuickTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("QuickTarget([masked])")
    }
}

/// Why the text is not a target. Messages are plain words and never repeat the input.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum QuickConnectError {
    /// Nothing typed.
    #[error("type a host name or address, for example deploy@10.0.1.21")]
    Empty,
    /// `@` with nothing before it.
    #[error("the user name before @ is empty")]
    EmptyUser,
    /// No host after `@`, or a host with spaces or other characters a host cannot have.
    #[error("the host name or address is missing or contains characters it cannot have")]
    BadHost,
    /// The port is not a number from 1 to 65535.
    #[error("the port must be a number from 1 to 65535")]
    BadPort,
}

/// Parses quick connect text.
pub fn parse(input: &str) -> Result<QuickTarget, QuickConnectError> {
    let text = input.trim();
    let text = text.strip_prefix("ssh://").unwrap_or(text);
    let text = text.strip_suffix('/').unwrap_or(text);
    if text.is_empty() {
        return Err(QuickConnectError::Empty);
    }

    let (user, rest) = match text.rsplit_once('@') {
        Some((user, rest)) => {
            if user.is_empty() {
                return Err(QuickConnectError::EmptyUser);
            }
            if user.chars().any(|c| c.is_whitespace() || c.is_control()) {
                return Err(QuickConnectError::EmptyUser);
            }
            (Some(user.to_owned()), rest)
        }
        None => (None, text),
    };

    let (host, port) = split_host_port(rest)?;
    if !valid_host(host) {
        return Err(QuickConnectError::BadHost);
    }
    Ok(QuickTarget {
        user,
        host: host.to_owned(),
        port,
    })
}

fn split_host_port(rest: &str) -> Result<(&str, u16), QuickConnectError> {
    if let Some(after_bracket) = rest.strip_prefix('[') {
        // [IPv6] or [IPv6]:port
        let (host, tail) = after_bracket
            .split_once(']')
            .ok_or(QuickConnectError::BadHost)?;
        let port = match tail {
            "" => 22,
            _ => parse_port(tail.strip_prefix(':').ok_or(QuickConnectError::BadPort)?)?,
        };
        return Ok((host, port));
    }
    match rest.matches(':').count() {
        0 => Ok((rest, 22)),
        1 => {
            let (host, port) = rest.split_once(':').ok_or(QuickConnectError::BadHost)?;
            Ok((host, parse_port(port)?))
        }
        // Several colons and no brackets: a bare IPv6 address, default port.
        _ => Ok((rest, 22)),
    }
}

fn parse_port(text: &str) -> Result<u16, QuickConnectError> {
    match text.parse::<u16>() {
        Ok(port) if port > 0 && text.chars().all(|c| c.is_ascii_digit()) => Ok(port),
        _ => Err(QuickConnectError::BadPort),
    }
}

fn valid_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && host
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '%'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(input: &str) -> (Option<&'static str>, String, u16) {
        let t = parse(input).unwrap_or_else(|e| panic!("{input}: {e}"));
        (
            t.user.map(|u| &*Box::leak(u.into_boxed_str())),
            t.host,
            t.port,
        )
    }

    #[test]
    fn common_forms() {
        assert_eq!(
            ok("deploy@10.0.1.21:2222"),
            (Some("deploy"), "10.0.1.21".into(), 2222)
        );
        assert_eq!(
            ok("deploy@web-01.example.com"),
            (Some("deploy"), "web-01.example.com".into(), 22)
        );
        assert_eq!(ok("  web-01  "), (None, "web-01".into(), 22));
        assert_eq!(ok("web-01:2200"), (None, "web-01".into(), 2200));
        assert_eq!(ok("ssh://root@host:22/"), (Some("root"), "host".into(), 22));
    }

    #[test]
    fn ipv6() {
        assert_eq!(
            ok("admin@[2001:db8::1]:2222"),
            (Some("admin"), "2001:db8::1".into(), 2222)
        );
        assert_eq!(ok("[::1]"), (None, "::1".into(), 22));
        assert_eq!(ok("fe80::1%eth0"), (None, "fe80::1%eth0".into(), 22));
    }

    #[test]
    fn user_with_at_sign_splits_at_the_last_one() {
        assert_eq!(
            ok("me@corp@jump.example"),
            (Some("me@corp"), "jump.example".into(), 22)
        );
    }

    #[test]
    fn errors() {
        assert_eq!(parse(""), Err(QuickConnectError::Empty));
        assert_eq!(parse("   "), Err(QuickConnectError::Empty));
        assert_eq!(parse("@host"), Err(QuickConnectError::EmptyUser));
        assert_eq!(parse("user@"), Err(QuickConnectError::BadHost));
        assert_eq!(parse("user@ho st"), Err(QuickConnectError::BadHost));
        assert_eq!(parse("host:0"), Err(QuickConnectError::BadPort));
        assert_eq!(parse("host:70000"), Err(QuickConnectError::BadPort));
        assert_eq!(parse("host:+22"), Err(QuickConnectError::BadPort));
        assert_eq!(parse("[::1"), Err(QuickConnectError::BadHost));
        assert_eq!(parse("[::1]22"), Err(QuickConnectError::BadPort));
    }

    #[test]
    fn debug_hides_the_target() {
        let t = parse("deploy@10.0.1.21").expect("valid");
        let printed = format!("{t:?}");
        assert!(!printed.contains("deploy") && !printed.contains("10.0.1.21"));
    }
}
