//! Merging trusted host keys into the vault's list.

use shellf_core::KnownHost;

/// Adds `trusted` to `hosts`. A key replaces an older one of the same type for the same
/// host (case-insensitive) and port, so the list never holds two keys of one type.
pub fn merge(hosts: &mut Vec<KnownHost>, trusted: Vec<KnownHost>) {
    for known in trusted {
        hosts.retain(|k| {
            !(k.host.eq_ignore_ascii_case(&known.host)
                && k.port == known.port
                && k.key_type == known.key_type)
        });
        hosts.push(known);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(host: &str, port: u16, key_type: &str, public_key: &str) -> KnownHost {
        KnownHost {
            host: host.into(),
            port,
            key_type: key_type.into(),
            public_key: public_key.into(),
            added_unix_ms: 1,
        }
    }

    #[test]
    fn replaces_same_type_and_keeps_others() {
        let mut hosts = vec![
            key("Web-01", 22, "ssh-ed25519", "OLD"),
            key("web-01", 22, "ecdsa-sha2-nistp256", "EC"),
            key("web-01", 2222, "ssh-ed25519", "OTHERPORT"),
        ];
        merge(&mut hosts, vec![key("web-01", 22, "ssh-ed25519", "NEW")]);
        assert_eq!(hosts.len(), 3);
        assert!(hosts.iter().any(|k| k.public_key == "NEW"));
        assert!(!hosts.iter().any(|k| k.public_key == "OLD"));
        assert!(hosts.iter().any(|k| k.public_key == "EC"));
        assert!(hosts.iter().any(|k| k.public_key == "OTHERPORT"));
    }

    #[test]
    fn merging_the_same_key_twice_keeps_one() {
        let mut hosts = Vec::new();
        let k = key("h", 22, "ssh-ed25519", "K");
        merge(&mut hosts, vec![k.clone(), k.clone()]);
        merge(&mut hosts, vec![k]);
        assert_eq!(hosts.len(), 1);
    }
}
