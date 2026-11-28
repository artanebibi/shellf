//! Settings → Diagnostics → "Add 200 test sessions" (owner test aid for "200 sessions load
//! instantly"). Every address is from the documentation-only ranges of RFC 5737
//! (192.0.2.x, 198.51.100.x, 203.0.113.x), so nothing real is ever reached.

use shellf_core::{Auth, CountryCode, Folder, Location, Session};

/// Name of the folder that holds the test sessions.
pub const FOLDER_NAME: &str = "Test sessions";

const COUNTRIES: [&str; 10] = ["DE", "US", "FR", "JP", "BR", "AU", "IN", "ZA", "CA", "XK"];
const NETS: [&str; 3] = ["192.0.2", "198.51.100", "203.0.113"];

/// A "Test sessions" folder and `count` sessions inside it, in mixed countries.
pub fn make(count: usize) -> (Folder, Vec<Session>) {
    let folder = Folder::new(FOLDER_NAME, None);
    let countries: Vec<CountryCode> = COUNTRIES
        .iter()
        .filter_map(|c| CountryCode::parse(c).ok())
        .collect();
    let sessions = (0..count)
        .filter_map(|n| {
            let net = NETS[n % NETS.len()];
            let host = format!("{net}.{}", 1 + (n / NETS.len()) % 254);
            let country = *countries.get(n % countries.len().max(1))?;
            let mut s = Session::new(
                format!("test-{:03}", n + 1),
                host,
                "test",
                Location::country(country),
                Auth::Auto,
            );
            s.folder = Some(folder.id);
            s.tags = vec!["test".to_string()];
            Some(s)
        })
        .collect();
    (folder, sessions)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_hundred_documentation_addresses() {
        for code in COUNTRIES {
            assert!(CountryCode::parse(code).is_ok(), "{code}");
        }
        let (folder, sessions) = make(200);
        assert_eq!(sessions.len(), 200);
        assert!(sessions.iter().all(|s| s.folder == Some(folder.id)));
        assert!(
            sessions
                .iter()
                .all(|s| NETS.iter().any(|n| s.host.starts_with(n)))
        );
        let mut hosts: Vec<&str> = sessions.iter().map(|s| s.host.as_str()).collect();
        hosts.sort_unstable();
        hosts.dedup();
        assert_eq!(hosts.len(), 200);
    }
}
