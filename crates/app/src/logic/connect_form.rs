//! Checks the connect form (host, port, user) and gives plain-language errors.

use shellf_core::quick_connect;

/// A form that passed the checks.
#[derive(Clone, PartialEq, Eq)]
pub struct FormTarget {
    pub host: String,
    pub port: u16,
    pub user: String,
}

impl std::fmt::Debug for FormTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FormTarget([masked])")
    }
}

/// Which field is wrong, and why (shown under that field).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormError {
    Host(String),
    Port(String),
    User(String),
}

/// Validates the typed host, port and user.
pub fn check(host: &str, port: &str, user: &str) -> Result<FormTarget, FormError> {
    let host = host.trim();
    if host.is_empty() {
        return Err(FormError::Host(
            "Type a host name or address, for example web-01 or 10.0.1.21.".into(),
        ));
    }
    if host.contains('@') {
        return Err(FormError::Host(
            "Type the user name in its own field, not in the host.".into(),
        ));
    }
    // Reuse the quick connect parser for the host rules (no user, no port here).
    let parsed = quick_connect::parse(host.trim_matches(['[', ']']))
        .map_err(|e| FormError::Host(sentence(&e.to_string())))?;
    let port = match port.trim() {
        "" => 22,
        text => match text.parse::<u16>() {
            Ok(p) if p > 0 => p,
            _ => {
                return Err(FormError::Port(
                    "The port must be a number from 1 to 65535.".into(),
                ));
            }
        },
    };
    let user = user.trim();
    if user.is_empty() {
        return Err(FormError::User("Type the user name to log in as.".into()));
    }
    if user.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(FormError::User("A user name cannot contain spaces.".into()));
    }
    Ok(FormTarget {
        host: parsed.host,
        port,
        user: user.to_string(),
    })
}

/// Turns a lower-case error phrase into a sentence: capital letter and full stop.
pub fn sentence(text: &str) -> String {
    let mut chars = text.trim().chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out: String = first.to_uppercase().chain(chars).collect();
    if !out.ends_with(['.', '!', '?']) {
        out.push('.');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn good_forms() {
        let t = check(" web-01 ", "", "deploy").expect("valid");
        assert_eq!(
            (t.host.as_str(), t.port, t.user.as_str()),
            ("web-01", 22, "deploy")
        );
        let t = check("[2001:db8::1]", "2222", "root").expect("valid");
        assert_eq!((t.host.as_str(), t.port), ("2001:db8::1", 2222));
    }

    #[test]
    fn bad_forms() {
        assert!(matches!(check("", "22", "u"), Err(FormError::Host(_))));
        assert!(matches!(check("a@b", "22", "u"), Err(FormError::Host(_))));
        assert!(matches!(
            check("bad host", "22", "u"),
            Err(FormError::Host(_))
        ));
        assert!(matches!(check("h", "0", "u"), Err(FormError::Port(_))));
        assert!(matches!(check("h", "70000", "u"), Err(FormError::Port(_))));
        assert!(matches!(check("h", "x", "u"), Err(FormError::Port(_))));
        assert!(matches!(check("h", "22", " "), Err(FormError::User(_))));
        assert!(matches!(check("h", "22", "a b"), Err(FormError::User(_))));
    }

    #[test]
    fn sentences() {
        assert_eq!(
            sentence("the port must be a number"),
            "The port must be a number."
        );
        assert_eq!(sentence("Done."), "Done.");
        assert_eq!(sentence(""), "");
    }
}
