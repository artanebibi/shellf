//! Name resolution and plain-words error texts shared by the links and the port check.

use std::io;
use std::net::{IpAddr, SocketAddr};

/// Removes brackets around an IPv6 literal ("[::1]" -> "::1").
fn strip_brackets(host: &str) -> &str {
    host.strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host)
}

/// Resolves a host name or IP literal through the system resolver. Errors are plain words.
pub(crate) async fn resolve(host: &str, port: u16) -> Result<Vec<SocketAddr>, String> {
    let host = strip_brackets(host.trim());
    if host.is_empty() {
        return Err("no host given".into());
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(vec![SocketAddr::new(ip, port)]);
    }
    match tokio::net::lookup_host((host, port)).await {
        Ok(addrs) => {
            let mut out: Vec<SocketAddr> = Vec::new();
            for a in addrs {
                if !out.contains(&a) {
                    out.push(a);
                }
            }
            if out.is_empty() {
                Err("name not found".into())
            } else {
                Ok(out)
            }
        }
        Err(_) => Err("name not found".into()),
    }
}

/// Plain words for a socket error. Never uses the error's own text, which may hold an
/// address.
pub(crate) fn io_words(e: &io::Error) -> String {
    use io::ErrorKind as K;
    match e.kind() {
        K::ConnectionRefused => "connection refused",
        K::ConnectionReset => "connection reset",
        K::ConnectionAborted => "connection aborted",
        K::TimedOut => "timed out",
        K::AddrInUse => "address in use",
        K::AddrNotAvailable => "address not available on this computer",
        K::PermissionDenied => "permission denied",
        K::NetworkUnreachable => "network unreachable",
        K::HostUnreachable => "host unreachable",
        K::NetworkDown => "network down",
        K::BrokenPipe => "connection closed",
        K::NotConnected => "not connected",
        K::InvalidInput => "invalid address",
        _ => "network error",
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brackets() {
        assert_eq!(strip_brackets("[::1]"), "::1");
        assert_eq!(strip_brackets("::1"), "::1");
        assert_eq!(strip_brackets("host"), "host");
        assert_eq!(strip_brackets("[x"), "[x");
    }

    #[tokio::test]
    async fn literals_skip_the_resolver() {
        assert_eq!(
            resolve("[::1]", 22).await,
            Ok(vec!["[::1]:22".parse().unwrap()])
        );
        assert_eq!(
            resolve(" 127.0.0.1 ", 80).await,
            Ok(vec!["127.0.0.1:80".parse().unwrap()])
        );
        assert_eq!(resolve("  ", 80).await, Err("no host given".into()));
    }

    #[test]
    fn words_hide_details() {
        let e = io::Error::new(io::ErrorKind::ConnectionRefused, "10.0.0.1 said no");
        assert_eq!(io_words(&e), "connection refused");
        let e = io::Error::other("secret.example");
        assert_eq!(io_words(&e), "network error");
    }
}
