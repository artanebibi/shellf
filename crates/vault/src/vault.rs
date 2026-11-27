//! The decrypted vault in memory, and the sealed (encrypted) file image.

use std::fmt;

use shellf_core::{SecretString, VaultData};

use crate::error::VaultError;
use crate::kdf::KdfParams;
use crate::recovery::RecoveryPhrase;
use crate::store::VaultSource;

/// The decrypted vault, held in memory while the app is unlocked.
///
/// Dropping it wipes the data key and every secret (threading rule 7: locking wipes the
/// vault key and the decrypted session list). `Send + Sync`, so the app can keep it behind
/// a lock and use it from background tasks. `Debug` shows counts only.
pub struct UnlockedVault {
    _private: (),
}

impl fmt::Debug for UnlockedVault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("UnlockedVault([redacted])")
    }
}

impl UnlockedVault {
    /// First run: a new vault in memory with a random data key and a new recovery phrase.
    /// Nothing is written until the app calls [`Self::seal`] and saves the result, which it
    /// does only after the user confirmed the recovery key.
    ///
    /// Refuses `params` below [`KdfParams::MINIMUM`] (unless built with `test-support`).
    /// *Slow:* two Argon2id derivations (password and recovery phrase). Background only.
    pub fn create(
        password: &SecretString,
        params: KdfParams,
        data: VaultData,
    ) -> Result<Self, VaultError> {
        let _ = (password, params, data);
        unimplemented!("vault worker")
    }

    /// Which file this vault was opened from (fresh vaults report `Primary`).
    pub fn source(&self) -> VaultSource {
        unimplemented!("vault worker")
    }

    /// The decrypted data model.
    pub fn data(&self) -> &VaultData {
        unimplemented!("vault worker")
    }

    /// Changes the data model. Seal and save afterwards.
    pub fn data_mut(&mut self) -> &mut VaultData {
        unimplemented!("vault worker")
    }

    /// The recovery phrase. Show it only at setup, or after the user typed the master
    /// password again ([`Self::verify_password`]).
    pub fn recovery_phrase(&self) -> &RecoveryPhrase {
        unimplemented!("vault worker")
    }

    /// The Argon2id settings currently used for the password.
    pub fn kdf_params(&self) -> KdfParams {
        unimplemented!("vault worker")
    }

    /// Checks a password against this vault, for actions that need the current password.
    /// *Slow* (Argon2id). Background thread only.
    pub fn verify_password(&self, password: &SecretString) -> bool {
        let _ = password;
        unimplemented!("vault worker")
    }

    /// Sets a new master password: re-wraps the same data key, so the data is not
    /// re-keyed. Also used right after a recovery-key unlock. Save afterwards with
    /// `BackupPolicy::ReplaceWithNew`. *Slow* (Argon2id). Background thread only.
    pub fn change_password(
        &mut self,
        new_password: &SecretString,
        params: KdfParams,
    ) -> Result<(), VaultError> {
        let _ = (new_password, params);
        unimplemented!("vault worker")
    }

    /// Replaces the recovery phrase with a new random one and re-wraps the data key for it.
    /// Save afterwards with `BackupPolicy::ReplaceWithNew`. *Slow* (Argon2id).
    pub fn rotate_recovery_phrase(&mut self) -> Result<&RecoveryPhrase, VaultError> {
        unimplemented!("vault worker")
    }

    /// Serializes and encrypts the current state with a fresh random nonce, giving the
    /// exact bytes of a vault file. Encrypts, so background thread only.
    pub fn seal(&self) -> Result<SealedVault, VaultError> {
        unimplemented!("vault worker")
    }

    /// Plain-text TOML of the data model for "Export unencrypted" (spec: behind a warning
    /// dialog that needs the master password). The caller must never write it anywhere
    /// except the file the user picked.
    pub fn export_plaintext(&self) -> Result<SecretString, VaultError> {
        unimplemented!("vault worker")
    }
}

/// An encrypted vault file image, ready to write: only the plain header and ciphertext.
#[derive(Clone)]
pub struct SealedVault {
    bytes: Vec<u8>,
}

impl SealedVault {
    /// The file contents.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }
}

impl fmt::Debug for SealedVault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SealedVault")
            .field("len", &self.bytes.len())
            .finish()
    }
}
