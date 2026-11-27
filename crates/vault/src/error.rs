//! Error types. Messages never contain secrets, file contents or machine data.

use std::io;

/// Something went wrong reading, writing or decoding the vault.
#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    /// Reading or writing a file failed.
    #[error("could not read or write the vault file: {0}")]
    Io(#[from] io::Error),
    /// The file is not a complete, untouched shellf vault (bad magic, truncated, or
    /// authentication failed after the key was unwrapped).
    #[error("the vault file is damaged")]
    Damaged,
    /// Written by a newer shellf (newer file format or data schema). Refused, so an older
    /// build can never drop data it does not understand.
    #[error("this vault was created by a newer version of shellf")]
    TooNew,
    /// Argon2id settings below the spec minimum (64 MiB, 3 passes) when creating a vault,
    /// or absurd settings in a file header.
    #[error("the password-hashing settings are not acceptable")]
    BadKdfParams,
    /// The master password does not meet the policy (decision 007: at least 12 characters
    /// and a strength score of "Good").
    #[error("the master password is too weak: use at least 12 characters and a few words")]
    WeakPassword,
    /// The vault file would be bigger than shellf accepts when reading one (64 MiB), so it
    /// is not written: saving it would make the next start fall back to the older backup.
    #[error("the vault is too big to save (over 64 MiB)")]
    TooLarge,
    /// Encryption, decryption or key derivation failed unexpectedly.
    #[error("a cryptographic operation failed")]
    Crypto,
    /// Serializing the vault body failed.
    #[error("could not encode the vault data")]
    Encode,
}

/// Why an unlock attempt failed.
#[derive(Debug, thiserror::Error)]
pub enum UnlockError {
    /// The master password does not open this vault.
    #[error("wrong password")]
    WrongPassword,
    /// The recovery phrase does not open this vault.
    #[error("wrong recovery key")]
    WrongRecoveryKey,
    /// Any other problem (damaged file and no usable backup, I/O, too new...).
    #[error(transparent)]
    Vault(#[from] VaultError),
}
