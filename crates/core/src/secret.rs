//! A wrapper for passwords, private keys and other secrets.
//!
//! [`Secret`] wipes its value from memory when it is dropped (hard rule 7) and its `Debug`
//! output never shows the value, so a stray `{:?}` in a log line cannot leak it.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use zeroize::{Zeroize, ZeroizeOnDrop};

/// Holds a secret value. Wiped on drop; `Debug` prints `Secret([redacted])`.
///
/// Serde sees the inner value unchanged. That is what the vault needs, because the whole
/// vault body is encrypted. Never serialize a `Secret` into a plain file.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Secret<T: Zeroize>(T);

/// A secret text value, such as a password or an OpenSSH private key.
pub type SecretString = Secret<String>;

impl<T: Zeroize> Secret<T> {
    /// Wraps a value.
    pub fn new(value: T) -> Self {
        Self(value)
    }

    /// Reads the secret. Keep the borrow short and never log what it returns.
    pub fn expose(&self) -> &T {
        &self.0
    }

    /// Changes the secret in place.
    pub fn expose_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

impl<T: Zeroize> From<T> for Secret<T> {
    fn from(value: T) -> Self {
        Self(value)
    }
}

impl From<&str> for SecretString {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

impl<T: Zeroize> Drop for Secret<T> {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl<T: Zeroize> ZeroizeOnDrop for Secret<T> {}

impl<T: Zeroize> Zeroize for Secret<T> {
    fn zeroize(&mut self) {
        self.0.zeroize();
    }
}

impl<T: Zeroize> fmt::Debug for Secret<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret([redacted])")
    }
}

impl<T: Zeroize + Serialize> Serialize for Secret<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

impl<'de, T: Zeroize + Deserialize<'de>> Deserialize<'de> for Secret<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        T::deserialize(deserializer).map(Self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_never_shows_the_value() {
        let secret = SecretString::from("hunter2-very-secret");
        let printed = format!("{secret:?} {:?}", Some(&secret));
        assert!(!printed.contains("hunter2"), "{printed}");
        assert!(printed.contains("[redacted]"));
    }

    #[test]
    fn expose_returns_the_value() {
        let mut secret = SecretString::from("abc");
        assert_eq!(secret.expose(), "abc");
        secret.expose_mut().push('d');
        assert_eq!(secret.expose(), "abcd");
    }

    #[test]
    fn zeroize_clears_the_value() {
        let mut secret = SecretString::from("wipe me");
        secret.zeroize();
        assert_eq!(secret.expose(), "");
    }

    #[test]
    fn serde_is_transparent() {
        let secret = SecretString::from("p@ss");
        let bytes = rmp_serde::to_vec_named(&secret).expect("serialize");
        let back: SecretString = rmp_serde::from_slice(&bytes).expect("deserialize");
        assert_eq!(back.expose(), "p@ss");
    }
}
