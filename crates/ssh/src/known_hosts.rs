//! Host key checks against the known hosts kept in the vault (spec F9: a clear prompt on
//! first connect with the SHA-256 fingerprint; a changed key blocks the connection).

use std::net::IpAddr;

use base64ct::{Base64, Base64Unpadded, Encoding};
use sha2::{Digest, Sha256};
use shellf_core::KnownHost;

/// The result of comparing the key a server offered with the vault's known hosts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostKeyCheck {
    /// This exact key is known for this host and port.
    Trusted,
    /// No key of this type is known for this host and port: ask the user.
    /// `other_types_known` is true when keys of other types are known (say so in the prompt).
    Unknown { other_types_known: bool },
    /// A different key of the same type is known: block the connection (red warning).
    Changed { known: KnownHost },
}

/// A host in the form used for comparisons. IP addresses are written the standard way
/// (`2001:0db8:0::1` becomes `2001:db8::1`, an IPv4-mapped IPv6 address becomes the IPv4
/// address); names are lower case with one trailing dot removed. Brackets around IPv6
/// addresses and surrounding spaces are ignored.
pub(crate) fn normalize_host(host: &str) -> String {
    let host = host.trim();
    let host = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    let host = host.strip_suffix('.').unwrap_or(host);
    match host.parse::<IpAddr>() {
        Ok(ip) => ip.to_canonical().to_string(),
        Err(_) => host.to_lowercase(),
    }
}

/// Compares an offered key with the known hosts. Host names compare case-insensitively;
/// IPv6 addresses are compared without brackets.
pub fn check_host_key(
    known: &[KnownHost],
    host: &str,
    port: u16,
    key_type: &str,
    public_key_base64: &str,
) -> HostKeyCheck {
    let host = normalize_host(host);
    let offered = public_key_base64.trim();
    let mut other_types_known = false;
    let mut changed = None;
    for entry in known
        .iter()
        .filter(|k| k.port == port && normalize_host(&k.host) == host)
    {
        if entry.key_type != key_type {
            other_types_known = true;
        } else if entry.public_key.trim() == offered {
            // One matching entry is enough, even if an older one of the same type differs.
            return HostKeyCheck::Trusted;
        } else if changed.is_none() {
            changed = Some(entry.clone());
        }
    }
    match changed {
        Some(known) => HostKeyCheck::Changed { known },
        None => HostKeyCheck::Unknown { other_types_known },
    }
}

/// The OpenSSH-style fingerprint, `SHA256:` plus unpadded base64 of the SHA-256 of the key
/// blob, or `None` if the base64 is invalid.
pub fn fingerprint_sha256(public_key_base64: &str) -> Option<String> {
    let blob = Base64::decode_vec(public_key_base64.trim()).ok()?;
    if blob.is_empty() {
        return None;
    }
    let digest = Sha256::digest(&blob);
    Some(format!("SHA256:{}", Base64Unpadded::encode_string(&digest)))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Generated with `ssh-keygen -t ed25519`; fingerprints from `ssh-keygen -lf` (OpenSSH 9.6).
    const ED25519_A: &str = "AAAAC3NzaC1lZDI1NTE5AAAAID582+kBRb057qTloEGNI0W4Uy/RR6xHbXRM/TXdAamb";
    const ED25519_A_FP: &str = "SHA256:eXmHYIoo96JevlTYbzkBO0nVABYcsk2FXH6n0S/u5jI";
    const ED25519_B: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIA40HAJzFeX4RAdWs5dWt4hu7AmKVwQn37agitCm2ybE";
    const ED25519_B_FP: &str = "SHA256:n2sBOsO94ktFFT0347+9texd5TgjVCqWRTV/o5rcj9g";
    const ECDSA: &str = "AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBD+EcTH9j5qGbuyLPlxlFBHen2AeWVDiK+spQUEfd4taPEl6LC4sEnuGxqFygWPq67bXdOT4SWnEoCYllvsVj+U=";
    const ECDSA_FP: &str = "SHA256:eOQQI9s174ATA+Im9LcPPlRXEJxEGjzt5jdQUZuGEAg";
    const RSA: &str = "AAAAB3NzaC1yc2EAAAADAQABAAABgQCwTRwDPffV7qeNZ+cKT7UdVhk0fe5ijIIvMYF4odO8HDr1yDPZ+NX+xA9wPHodBi+eMGIUNZE62G8Jn3A+c1tuh01FsXUP8AujEscnuzt0Jk1e8iE+Ol0jHa/XMSKzmag7Jqqz+YNf/8xvzq94VYZ3OfiTcT5ugKcvULqZ9xwIqG6MC3EDE9pVN6gMsS80l5joMyCdaU4sM0QsG/iwSEW9ASZMdMkJOTZev2e+lOco6x/g0f9YFXoIYniW+VS0Pdm77oTPbuWkG2PizPztM0dwGufNeOxSgaH7Thnn4gBmvxLiLZU3hzayu9U0hBaq4+bJzykPhVXfXGVXvf392J6frYp1GxlWovsr4F0zs3jEs0uGT8qDjcKM3fBCVaHfBQ5hj9psdBCkM67Ifh0HhUeB+YhqET6gxJ9hdp9fL6ngH84uwxF20ePGa/SXTV0LNKbovH++NYg7Zkos9Rk3qzPi6kdofD33jBCDBEBPT9xHSXHqNNGUP8yCtTsFAIRgIr0=";
    const RSA_FP: &str = "SHA256:lIT71NrT3b+9wXjYmBjibflvulYuzEkDJw/E6aOO6Ow";

    fn entry(host: &str, port: u16, key_type: &str, key: &str) -> KnownHost {
        KnownHost {
            host: host.into(),
            port,
            key_type: key_type.into(),
            public_key: key.into(),
            added_unix_ms: 1,
        }
    }

    #[test]
    fn same_key_is_trusted() {
        let known = [entry("web-01.example.com", 22, "ssh-ed25519", ED25519_A)];
        assert_eq!(
            check_host_key(&known, "web-01.example.com", 22, "ssh-ed25519", ED25519_A),
            HostKeyCheck::Trusted
        );
    }

    #[test]
    fn host_names_compare_case_insensitively() {
        let known = [entry("Web-01.Example.COM", 22, "ssh-ed25519", ED25519_A)];
        assert_eq!(
            check_host_key(&known, "web-01.example.com", 22, "ssh-ed25519", ED25519_A),
            HostKeyCheck::Trusted
        );
    }

    #[test]
    fn ipv6_compares_without_brackets() {
        let known = [entry("[2001:DB8::1]", 22, "ssh-ed25519", ED25519_A)];
        assert_eq!(
            check_host_key(&known, "2001:db8::1", 22, "ssh-ed25519", ED25519_A),
            HostKeyCheck::Trusted
        );
        let known = [entry("2001:db8::1", 22, "ssh-ed25519", ED25519_A)];
        assert_eq!(
            check_host_key(&known, "[2001:db8::1]", 22, "ssh-ed25519", ED25519_A),
            HostKeyCheck::Trusted
        );
    }

    #[test]
    fn ip_addresses_compare_by_value() {
        for (stored, offered) in [
            ("2001:0db8:0::1", "2001:db8::1"),
            ("[2001:DB8:0:0:0:0:0:1]", "2001:db8::1"),
            ("2001:db8::1", "[2001:0db8::0001]"),
            ("::ffff:192.0.2.10", "192.0.2.10"),
            (" 192.0.2.10 ", "192.0.2.10"),
        ] {
            let known = [entry(stored, 22, "ssh-ed25519", ED25519_A)];
            assert_eq!(
                check_host_key(&known, offered, 22, "ssh-ed25519", ED25519_A),
                HostKeyCheck::Trusted,
                "{stored} vs {offered}"
            );
        }
        let known = [entry("2001:db8::1", 22, "ssh-ed25519", ED25519_A)];
        assert_eq!(
            check_host_key(&known, "2001:db8::2", 22, "ssh-ed25519", ED25519_A),
            HostKeyCheck::Unknown {
                other_types_known: false
            }
        );
    }

    #[test]
    fn one_trailing_dot_is_ignored() {
        let known = [entry("web-01.Example.com.", 22, "ssh-ed25519", ED25519_A)];
        assert_eq!(
            check_host_key(&known, "web-01.example.COM", 22, "ssh-ed25519", ED25519_A),
            HostKeyCheck::Trusted
        );
        assert_eq!(normalize_host("example.com."), "example.com");
        assert_eq!(normalize_host("example.com.."), "example.com.");
        assert_eq!(normalize_host("192.0.2.1."), "192.0.2.1");
    }

    #[test]
    fn normalize_host_examples() {
        assert_eq!(normalize_host("2001:0DB8:0::1"), "2001:db8::1");
        assert_eq!(normalize_host("[::1]"), "::1");
        assert_eq!(normalize_host("::ffff:10.0.0.1"), "10.0.0.1");
        assert_eq!(normalize_host("010.0.0.1"), "010.0.0.1"); // not an IP literal: a name
        assert_eq!(normalize_host("Host.Example"), "host.example");
    }

    #[test]
    fn other_port_is_unknown() {
        let known = [entry("h", 22, "ssh-ed25519", ED25519_A)];
        assert_eq!(
            check_host_key(&known, "h", 2222, "ssh-ed25519", ED25519_A),
            HostKeyCheck::Unknown {
                other_types_known: false
            }
        );
    }

    #[test]
    fn no_entries_is_unknown() {
        assert_eq!(
            check_host_key(&[], "h", 22, "ssh-ed25519", ED25519_A),
            HostKeyCheck::Unknown {
                other_types_known: false
            }
        );
    }

    #[test]
    fn other_key_type_is_unknown_and_says_so() {
        let known = [entry("h", 22, "ecdsa-sha2-nistp256", "AAAA")];
        assert_eq!(
            check_host_key(&known, "h", 22, "ssh-ed25519", ED25519_A),
            HostKeyCheck::Unknown {
                other_types_known: true
            }
        );
    }

    #[test]
    fn different_key_of_same_type_is_changed() {
        let known = [
            entry("other", 22, "ssh-ed25519", ED25519_A),
            entry("h", 22, "ssh-ed25519", ED25519_B),
        ];
        assert_eq!(
            check_host_key(&known, "h", 22, "ssh-ed25519", ED25519_A),
            HostKeyCheck::Changed {
                known: known[1].clone()
            }
        );
    }

    #[test]
    fn a_matching_entry_wins_over_a_stale_one() {
        let known = [
            entry("h", 22, "ssh-ed25519", ED25519_B),
            entry("h", 22, "ssh-ed25519", ED25519_A),
        ];
        assert_eq!(
            check_host_key(&known, "h", 22, "ssh-ed25519", ED25519_A),
            HostKeyCheck::Trusted
        );
    }

    #[test]
    fn fingerprint_matches_ssh_keygen() {
        assert_eq!(fingerprint_sha256(ED25519_A).as_deref(), Some(ED25519_A_FP));
        assert_eq!(fingerprint_sha256(ED25519_B).as_deref(), Some(ED25519_B_FP));
        assert_eq!(fingerprint_sha256(ECDSA).as_deref(), Some(ECDSA_FP));
        assert_eq!(fingerprint_sha256(RSA).as_deref(), Some(RSA_FP));
        assert_eq!(
            fingerprint_sha256(&format!(" {ED25519_A}\n")).as_deref(),
            Some(ED25519_A_FP)
        );
    }

    #[test]
    fn fingerprint_of_invalid_base64_is_none() {
        assert_eq!(fingerprint_sha256("not base64 !!"), None);
        assert_eq!(fingerprint_sha256("AAAA="), None);
        assert_eq!(fingerprint_sha256(""), None);
    }
}
