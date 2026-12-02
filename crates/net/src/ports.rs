//! Port fields: one port ([`parse_port`]) or a list with ranges ([`parse_ports`]).

use std::collections::BTreeSet;
use std::fmt;

/// The most ports one port check may test.
pub const MAX_PORTS: usize = 1024;

/// Why a port list could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PortsError {
    /// Nothing was typed.
    Empty,
    /// A part that is not a port or range (the part as typed).
    Bad(String),
    /// Port 0 cannot be tested.
    Zero,
    /// More than [`MAX_PORTS`] ports.
    TooMany,
}

impl fmt::Display for PortsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PortsError::Empty => write!(f, "type at least one port"),
            PortsError::Bad(part) => write!(
                f,
                "'{part}' is not a port or range (use numbers like 22, 80, 8000-8010)"
            ),
            PortsError::Zero => write!(f, "port 0 cannot be tested"),
            PortsError::TooMany => write!(f, "at most {MAX_PORTS} ports at a time"),
        }
    }
}

impl std::error::Error for PortsError {}

/// "22, 80, 8000-8010" -> sorted, de-duplicated list; ranges inclusive; at most MAX_PORTS.
/// Parts are separated by commas or spaces.
pub fn parse_ports(input: &str) -> Result<Vec<u16>, PortsError> {
    let mut ports = BTreeSet::new();
    let parts = input
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|p| !p.is_empty());
    for part in parts {
        let bad = || PortsError::Bad(part.to_string());
        let (from, to) = match part.split_once('-') {
            Some((a, b)) => (number(a).ok_or_else(bad)?, number(b).ok_or_else(bad)?),
            None => {
                let n = number(part).ok_or_else(bad)?;
                (n, n)
            }
        };
        if from == 0 || to == 0 {
            return Err(PortsError::Zero);
        }
        if from > to {
            return Err(bad());
        }
        for port in from..=to {
            ports.insert(port);
            if ports.len() > MAX_PORTS {
                return Err(PortsError::TooMany);
            }
        }
    }
    if ports.is_empty() {
        return Err(PortsError::Empty);
    }
    Ok(ports.into_iter().collect())
}

fn number(s: &str) -> Option<u16> {
    let s = s.trim();
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// One port field ("443") -> a port in 1..=65535, or `None`.
pub fn parse_port(input: &str) -> Option<u16> {
    number(input).filter(|p| *p != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_and_ranges() {
        assert_eq!(
            parse_ports("22, 80, 8000-8003"),
            Ok(vec![22, 80, 8000, 8001, 8002, 8003])
        );
        assert_eq!(parse_ports("80 22,22 , 80"), Ok(vec![22, 80]));
        assert_eq!(parse_ports("5-7,6"), Ok(vec![5, 6, 7]));
        assert_eq!(parse_ports("65535"), Ok(vec![65535]));
        assert_eq!(parse_ports("9-9"), Ok(vec![9]));
        assert_eq!(parse_ports("1-1024").map(|v| v.len()), Ok(MAX_PORTS));
    }

    #[test]
    fn list_errors() {
        assert_eq!(parse_ports(""), Err(PortsError::Empty));
        assert_eq!(parse_ports(" , "), Err(PortsError::Empty));
        assert_eq!(parse_ports("0"), Err(PortsError::Zero));
        assert_eq!(parse_ports("0-5"), Err(PortsError::Zero));
        assert_eq!(parse_ports("1-1025"), Err(PortsError::TooMany));
        assert_eq!(parse_ports("1-65535"), Err(PortsError::TooMany));
        assert_eq!(parse_ports("ssh"), Err(PortsError::Bad("ssh".into())));
        assert_eq!(parse_ports("10-5"), Err(PortsError::Bad("10-5".into())));
        assert_eq!(parse_ports("65536"), Err(PortsError::Bad("65536".into())));
        assert_eq!(parse_ports("-5"), Err(PortsError::Bad("-5".into())));
        assert_eq!(parse_ports("+5"), Err(PortsError::Bad("+5".into())));
        assert_eq!(parse_ports("1-2-3"), Err(PortsError::Bad("1-2-3".into())));
        assert!(PortsError::TooMany.to_string().contains("1024"));
    }

    #[test]
    fn single_port() {
        assert_eq!(parse_port("443"), Some(443));
        assert_eq!(parse_port(" 22 "), Some(22));
        assert_eq!(parse_port("1"), Some(1));
        assert_eq!(parse_port("65535"), Some(65535));
        assert_eq!(parse_port("0"), None);
        assert_eq!(parse_port("65536"), None);
        assert_eq!(parse_port(""), None);
        assert_eq!(parse_port("-1"), None);
        assert_eq!(parse_port("8o"), None);
    }
}
