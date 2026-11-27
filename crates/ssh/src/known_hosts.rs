//! Host key checks against the known hosts kept in the vault (spec F9: a clear prompt on
//! first connect with the SHA-256 fingerprint; a changed key blocks the connection).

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

/// Compares an offered key with the known hosts. Host names compare case-insensitively;
/// IPv6 addresses are compared without brackets.
pub fn check_host_key(
    known: &[KnownHost],
    host: &str,
    port: u16,
    key_type: &str,
    public_key_base64: &str,
) -> HostKeyCheck {
    let _ = (known, host, port, key_type, public_key_base64);
    unimplemented!("ssh worker")
}

/// The OpenSSH-style fingerprint, `SHA256:` plus unpadded base64 of the SHA-256 of the key
/// blob, or `None` if the base64 is invalid.
pub fn fingerprint_sha256(public_key_base64: &str) -> Option<String> {
    let _ = public_key_base64;
    unimplemented!("ssh worker")
}
