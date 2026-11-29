//! PuTTY sessions, as read from `HKCU\Software\SimonTatham\PuTTY\Sessions` (one registry key
//! per session; the read itself is in `shellf_win::registry`). Values used: `HostName`
//! (may be `user@host`), `PortNumber`, `UserName`, `Protocol`, `PublicKeyFile`, and the
//! proxy settings `ProxyMethod`, `ProxyHost`, `ProxyPort`, `ProxyUsername`, `ProxyPassword`.

use std::fmt;

use shellf_core::{ProxySettings, ProxyType, SecretString};

use crate::{Builder, Import, SkipReason, Target, key_auth};

/// One registry value.
#[derive(Clone, PartialEq, Eq)]
pub enum PuttyValue {
    Text(String),
    Number(u32),
}

impl fmt::Debug for PuttyValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Text(_) => f.write_str("Text([masked])"),
            Self::Number(_) => f.write_str("Number([masked])"),
        }
    }
}

/// One PuTTY session: its registry key name (URL-encoded by PuTTY, for example
/// `My%20Server`) and its values.
#[derive(Clone, PartialEq, Eq)]
pub struct PuttySession {
    pub key_name: String,
    pub values: Vec<(String, PuttyValue)>,
}

impl fmt::Debug for PuttySession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PuttySession([{} values masked])", self.values.len())
    }
}

impl PuttySession {
    fn text(&self, name: &str) -> Option<&str> {
        self.values.iter().find_map(|(n, v)| match v {
            PuttyValue::Text(t) if n.eq_ignore_ascii_case(name) => Some(t.trim()),
            _ => None,
        })
    }

    fn number(&self, name: &str) -> Option<u32> {
        self.values.iter().find_map(|(n, v)| match v {
            PuttyValue::Number(x) if n.eq_ignore_ascii_case(name) => Some(*x),
            _ => None,
        })
    }
}

/// Converts PuTTY sessions. `Default Settings` (PuTTY's template) is left out.
pub fn parse(sessions: &[PuttySession]) -> Import {
    let mut builder = Builder::default();
    for putty in sessions {
        let name = decode_name(&putty.key_name);
        if name == "Default Settings" {
            continue;
        }
        if !putty
            .text("Protocol")
            .unwrap_or("ssh")
            .eq_ignore_ascii_case("ssh")
        {
            builder.skip(&name, SkipReason::NotSsh);
            continue;
        }
        let host_text = putty.text("HostName").unwrap_or_default();
        let (user, host) = match host_text.rsplit_once('@') {
            Some((user, host)) => (user, host),
            None => (putty.text("UserName").unwrap_or_default(), host_text),
        };
        if host.is_empty() {
            builder.skip(&name, SkipReason::NoHost);
            continue;
        }
        let port = putty.number("PortNumber").unwrap_or(22);
        let Some(port) = u16::try_from(port).ok().filter(|&p| p > 0) else {
            builder.skip(&name, SkipReason::Unreadable);
            continue;
        };
        let target = Target {
            user: user.to_owned(),
            host: host.to_owned(),
            port,
        };
        let key = putty
            .text("PublicKeyFile")
            .filter(|k| !k.is_empty())
            .map(Into::into);

        let proxy_host = putty.text("ProxyHost").unwrap_or_default().to_owned();
        let proxy_port = putty
            .number("ProxyPort")
            .and_then(|p| u16::try_from(p).ok())
            .unwrap_or(0);
        let proxy_user = putty
            .text("ProxyUsername")
            .filter(|u| !u.is_empty())
            .map(str::to_owned);
        let proxy_kind = match putty.number("ProxyMethod") {
            Some(1) => Some(ProxyType::Socks4),
            Some(2) => Some(ProxyType::Socks5),
            Some(3) => Some(ProxyType::Http),
            _ => None,
        };
        let jump = (putty.number("ProxyMethod") == Some(6) && !proxy_host.is_empty()).then(|| {
            builder.jump(&Target {
                user: proxy_user.clone().unwrap_or_default(),
                host: proxy_host.clone(),
                port: if proxy_port == 0 { 22 } else { proxy_port },
            })
        });

        let session = builder.session(&name, &target, key_auth(key), None);
        session.network.jump.extend(jump);
        if let Some(kind) = proxy_kind.filter(|_| !proxy_host.is_empty()) {
            session.network.proxy = Some(ProxySettings {
                kind,
                host: proxy_host,
                port: if proxy_port == 0 { 1080 } else { proxy_port },
                user: proxy_user,
                password: putty
                    .text("ProxyPassword")
                    .filter(|p| !p.is_empty())
                    .map(SecretString::from),
            });
        }
    }
    builder.finish()
}

/// Undoes PuTTY's `%XX` escaping of session key names.
fn decode_name(name: &str) -> String {
    let bytes = name.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(hex) = name.get(i + 1..i + 3)
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use shellf_core::{Auth, KeyRef};

    use super::*;
    use crate::Missing;

    fn session(key_name: &str, values: &[(&str, PuttyValue)]) -> PuttySession {
        PuttySession {
            key_name: key_name.to_owned(),
            values: values
                .iter()
                .map(|(n, v)| ((*n).to_owned(), v.clone()))
                .collect(),
        }
    }

    fn text(t: &str) -> PuttyValue {
        PuttyValue::Text(t.to_owned())
    }

    fn fixture() -> Vec<PuttySession> {
        use PuttyValue::Number;
        vec![
            session("Default%20Settings", &[("HostName", text(""))]),
            session(
                "My%20Server",
                &[
                    ("HostName", text("10.1.2.3")),
                    ("PortNumber", Number(2200)),
                    ("UserName", text("alice")),
                    ("Protocol", text("ssh")),
                    ("PublicKeyFile", text("C:\\keys\\alice.ppk")),
                ],
            ),
            session(
                "behind%20jump",
                &[
                    ("HostName", text("bob@inner.example.org")),
                    ("ProxyMethod", Number(6)),
                    ("ProxyHost", text("gw.example.org")),
                    ("ProxyPort", Number(22)),
                    ("ProxyUsername", text("gate")),
                ],
            ),
            session(
                "socks",
                &[
                    ("HostName", text("s.example.org")),
                    ("ProxyMethod", Number(2)),
                    ("ProxyHost", text("127.0.0.1")),
                    ("ProxyPort", Number(9050)),
                    ("ProxyPassword", text("pw")),
                ],
            ),
            session(
                "telnet",
                &[("HostName", text("t")), ("Protocol", text("telnet"))],
            ),
            session("empty", &[("HostName", text(""))]),
        ]
    }

    #[test]
    fn sessions_convert() {
        let import = parse(&fixture());
        let my = &import.sessions[0];
        assert_eq!(my.session.name, "My Server");
        assert_eq!(
            (
                my.session.host.as_str(),
                my.session.port,
                my.session.user.as_str()
            ),
            ("10.1.2.3", 2200, "alice")
        );
        assert_eq!(
            my.session.auth,
            Auth::Key {
                key: KeyRef::File("C:\\keys\\alice.ppk".into()),
                use_agent: false,
                passphrase: None,
            }
        );
        assert_eq!(my.missing, vec![Missing::Country]);
    }

    #[test]
    fn ssh_proxy_becomes_a_jump_host_and_socks_a_proxy() {
        let import = parse(&fixture());
        let gw = import
            .sessions
            .iter()
            .find(|s| s.session.host == "gw.example.org")
            .unwrap();
        assert_eq!(gw.session.user, "gate");
        let inner = import
            .sessions
            .iter()
            .find(|s| s.session.name == "behind jump")
            .unwrap();
        assert_eq!(inner.session.user, "bob");
        assert_eq!(inner.session.network.jump, vec![gw.session.id]);
        let socks = import
            .sessions
            .iter()
            .find(|s| s.session.name == "socks")
            .unwrap();
        let proxy = socks.session.network.proxy.as_ref().unwrap();
        assert_eq!((proxy.kind, proxy.port), (ProxyType::Socks5, 9050));
        assert_eq!(proxy.password.as_ref().unwrap().expose().as_str(), "pw");
        assert_eq!(socks.missing, vec![Missing::Country, Missing::User]);
    }

    #[test]
    fn template_and_non_ssh_are_left_out() {
        let import = parse(&fixture());
        assert_eq!(import.sessions.len(), 4);
        let skipped: Vec<_> = import.skipped.iter().map(|s| s.reason).collect();
        assert_eq!(skipped, vec![SkipReason::NotSsh, SkipReason::NoHost]);
        assert_eq!(decode_name("a%2Fb%zz"), "a/b%zz");
        assert!(!format!("{:?}", fixture()).contains("alice"));
    }
}
