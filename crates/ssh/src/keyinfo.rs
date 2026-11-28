//! Facts about a private key, for storing it in the vault (spec F2 "Auth"). Reads the key
//! text only; nothing is logged and the error texts hold no key data.

use russh::keys::ssh_key::{Algorithm, PrivateKey};
use shellf_core::KeyKind;

/// What the session form shows about a key before it goes into the vault.
#[derive(Clone, PartialEq, Eq)]
pub struct KeyInfo {
    pub kind: KeyKind,
    /// One OpenSSH line, such as `ssh-ed25519 AAAA… comment`; empty when the file does not
    /// show it without the passphrase (old PEM files).
    pub public_key: String,
    /// The key needs a passphrase.
    pub encrypted: bool,
}

impl std::fmt::Debug for KeyInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeyInfo")
            .field("kind", &self.kind)
            .field("encrypted", &self.encrypted)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KeyInfoError {
    #[error("This is not a private key shellf can read. OpenSSH keys work best.")]
    Unreadable,
    #[error("This key type is not supported. Use an Ed25519, ECDSA or RSA key.")]
    Unsupported,
}

/// Reads a private key's type and public half. OpenSSH keys work with or without a
/// passphrase; old PEM keys (`BEGIN RSA PRIVATE KEY`) only without one.
pub fn key_info(text: &str) -> Result<KeyInfo, KeyInfoError> {
    let key = match PrivateKey::from_openssh(text.trim()) {
        Ok(key) => key,
        Err(_) => match russh::keys::decode_secret_key(text, None) {
            Ok(key) => key,
            Err(russh::keys::Error::KeyIsEncrypted) => return pem_guess(text),
            Err(_) => return Err(KeyInfoError::Unreadable),
        },
    };
    let kind = match key.algorithm() {
        Algorithm::Ed25519 => KeyKind::Ed25519,
        Algorithm::Ecdsa { .. } => KeyKind::Ecdsa,
        Algorithm::Rsa { .. } => KeyKind::Rsa,
        _ => return Err(KeyInfoError::Unsupported),
    };
    Ok(KeyInfo {
        kind,
        public_key: key.public_key().to_openssh().unwrap_or_default(),
        encrypted: key.is_encrypted(),
    })
}

/// An encrypted PEM key: the type is in the header, the public half is not readable.
fn pem_guess(text: &str) -> Result<KeyInfo, KeyInfoError> {
    let kind = if text.contains("BEGIN RSA PRIVATE KEY") {
        KeyKind::Rsa
    } else if text.contains("BEGIN EC PRIVATE KEY") {
        KeyKind::Ecdsa
    } else {
        return Err(KeyInfoError::Unreadable);
    };
    Ok(KeyInfo {
        kind,
        public_key: String::new(),
        encrypted: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: &str = include_str!("../tests/data/keyinfo_ed25519");
    const LOCKED: &str = include_str!("../tests/data/keyinfo_ed25519_locked");
    const RSA_PEM: &str = include_str!("../tests/data/keyinfo_rsa_pem");

    #[test]
    fn reads_openssh_keys_with_and_without_passphrase() {
        let plain = key_info(PLAIN).expect("plain key");
        assert_eq!(plain.kind, KeyKind::Ed25519);
        assert!(!plain.encrypted);
        assert!(plain.public_key.starts_with("ssh-ed25519 AAAA"));
        let locked = key_info(LOCKED).expect("locked key");
        assert_eq!(locked.kind, KeyKind::Ed25519);
        assert!(locked.encrypted);
        assert!(locked.public_key.starts_with("ssh-ed25519 AAAA"));
    }

    #[test]
    fn reads_old_pem_keys() {
        let rsa = key_info(RSA_PEM).expect("rsa pem");
        assert_eq!(rsa.kind, KeyKind::Rsa);
        assert!(!rsa.encrypted);
    }

    #[test]
    fn rejects_other_text() {
        assert_eq!(key_info("hello"), Err(KeyInfoError::Unreadable));
        assert_eq!(key_info(""), Err(KeyInfoError::Unreadable));
    }
}
