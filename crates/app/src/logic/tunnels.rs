//! The tunnel manager's form checks and summaries (spec F7).

use shellf_core::{TunnelKind, default_listen_host};

/// The typed tunnel form.
pub struct TunnelInput<'a> {
    pub name: &'a str,
    pub kind: TunnelKind,
    pub listen_host: &'a str,
    pub listen_port: &'a str,
    pub target_host: &'a str,
    pub target_port: &'a str,
}

/// A checked tunnel form.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckedTunnel {
    pub name: String,
    pub listen_host: String,
    pub listen_port: u16,
    pub target_host: String,
    pub target_port: u16,
}

/// The form fields that can be wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TunnelField {
    Name,
    ListenHost,
    ListenPort,
    TargetHost,
    TargetPort,
    Session,
}

fn port(text: &str) -> Option<u16> {
    text.trim().parse::<u16>().ok().filter(|p| *p > 0)
}

fn host_ok(host: &str) -> bool {
    !host.is_empty() && !host.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// Checks the form; every wrong field with one plain sentence.
pub fn check(input: &TunnelInput<'_>) -> Result<CheckedTunnel, Vec<(TunnelField, String)>> {
    let mut errors = Vec::new();
    let name = input.name.trim();
    if name.is_empty() {
        errors.push((TunnelField::Name, "Give the tunnel a name.".to_owned()));
    }
    let listen_host = match input.listen_host.trim() {
        "" => default_listen_host(),
        host => host.to_owned(),
    };
    if !host_ok(&listen_host) {
        errors.push((
            TunnelField::ListenHost,
            "Type an address to listen on, for example 127.0.0.1.".to_owned(),
        ));
    }
    let listen_port = port(input.listen_port);
    if listen_port.is_none() {
        errors.push((
            TunnelField::ListenPort,
            "The port must be a number from 1 to 65535.".to_owned(),
        ));
    }
    let (target_host, target_port) = if input.kind == TunnelKind::Dynamic {
        (String::new(), Some(0))
    } else {
        let host = input.target_host.trim().to_owned();
        if !host_ok(&host) {
            errors.push((
                TunnelField::TargetHost,
                "Type where connections go, for example localhost or db.internal.".to_owned(),
            ));
        }
        let p = port(input.target_port);
        if p.is_none() {
            errors.push((
                TunnelField::TargetPort,
                "The port must be a number from 1 to 65535.".to_owned(),
            ));
        }
        (host, p)
    };
    match (listen_port, target_port) {
        (Some(listen_port), Some(target_port)) if errors.is_empty() => Ok(CheckedTunnel {
            name: name.to_owned(),
            listen_host,
            listen_port,
            target_host,
            target_port,
        }),
        _ => Err(errors),
    }
}

/// True for an address only this computer (or only the server) can reach.
pub fn is_loopback(host: &str) -> bool {
    let host = host.trim().trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// One line about what a tunnel does (machine data: on screen only).
pub fn summary(
    kind: TunnelKind,
    listen_host: &str,
    listen_port: u16,
    target_host: &str,
    target_port: u16,
) -> String {
    match kind {
        TunnelKind::Local => {
            format!("Local {listen_host}:{listen_port} \u{2192} {target_host}:{target_port}")
        }
        TunnelKind::Remote => format!(
            "Remote (server) {listen_host}:{listen_port} \u{2192} {target_host}:{target_port}"
        ),
        TunnelKind::Dynamic => format!("SOCKS proxy on {listen_host}:{listen_port}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input<'a>(kind: TunnelKind, lp: &'a str, th: &'a str, tp: &'a str) -> TunnelInput<'a> {
        TunnelInput {
            name: "db",
            kind,
            listen_host: "",
            listen_port: lp,
            target_host: th,
            target_port: tp,
        }
    }

    #[test]
    fn local_tunnel_defaults_to_loopback() {
        let t = check(&input(TunnelKind::Local, "15432", "db.internal", "5432")).unwrap();
        assert_eq!(t.listen_host, "127.0.0.1");
        assert_eq!((t.listen_port, t.target_port), (15432, 5432));
    }

    #[test]
    fn dynamic_needs_no_target() {
        let t = check(&input(TunnelKind::Dynamic, "1080", "", "")).unwrap();
        assert_eq!(t.target_host, "");
    }

    #[test]
    fn errors_name_each_field() {
        let errors = check(&TunnelInput {
            name: " ",
            kind: TunnelKind::Remote,
            listen_host: "a b",
            listen_port: "0",
            target_host: "",
            target_port: "x",
        })
        .unwrap_err();
        let fields: Vec<TunnelField> = errors.iter().map(|(f, _)| *f).collect();
        assert_eq!(
            fields,
            [
                TunnelField::Name,
                TunnelField::ListenHost,
                TunnelField::ListenPort,
                TunnelField::TargetHost,
                TunnelField::TargetPort
            ]
        );
    }

    #[test]
    fn loopback_and_summary() {
        assert!(is_loopback("127.0.0.1"));
        assert!(is_loopback("localhost"));
        assert!(is_loopback("[::1]"));
        assert!(!is_loopback("0.0.0.0"));
        assert!(!is_loopback("192.168.1.5"));
        assert_eq!(
            summary(TunnelKind::Local, "127.0.0.1", 8080, "web", 80),
            "Local 127.0.0.1:8080 \u{2192} web:80"
        );
        assert!(summary(TunnelKind::Dynamic, "127.0.0.1", 1080, "", 0).contains("SOCKS"));
    }
}
