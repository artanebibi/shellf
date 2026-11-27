//! The vault files on disk: `vault.bin` and `vault.bin.bak` (spec "Data model and storage").

use std::path::Path;

use shellf_core::SecretString;
use shellf_core::paths::DataDir;

use crate::error::{UnlockError, VaultError};
use crate::recovery::RecoveryPhrase;
use crate::vault::{SealedVault, UnlockedVault};

/// Whether a vault exists yet. Cheap: only checks which files exist.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreState {
    /// Neither `vault.bin` nor `vault.bin.bak` exists: first run.
    Missing,
    /// There is a vault to unlock (possibly only the backup copy).
    Present,
}

/// Which file a vault was read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VaultSource {
    /// `vault.bin`.
    Primary,
    /// `vault.bin.bak`, because `vault.bin` was missing or damaged.
    Backup,
    /// A backup file the user picked (restore).
    External,
}

/// What happens to `vault.bin.bak` when saving.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupPolicy {
    /// Normal save: the current `vault.bin` (if it is a complete vault file) becomes the
    /// backup, then the new data replaces `vault.bin`.
    KeepPrevious,
    /// The backup also gets the new data. Use after a password change or a new recovery key
    /// (so the old password stops opening the backup) and after opening from the backup
    /// (so a damaged `vault.bin` never replaces the good backup).
    ReplaceWithNew,
}

/// The vault files in the data folder.
#[derive(Debug, Clone)]
pub struct VaultStore {
    _private: (),
}

impl VaultStore {
    /// The vault files inside `dir` (`vault.bin`, `vault.bin.bak`).
    pub fn new(dir: &DataDir) -> Self {
        let _ = dir;
        unimplemented!("vault worker")
    }

    /// Cheap startup check: is this the first run?
    pub fn state(&self) -> StoreState {
        unimplemented!("vault worker")
    }

    /// Reads `vault.bin` and `vault.bin.bak` from disk, without decrypting anything.
    /// Fails only if neither file can be read as a vault.
    pub fn load(&self) -> Result<LockedVault, VaultError> {
        unimplemented!("vault worker")
    }

    /// Writes the vault atomically (spec): temp file, flush to disk, rename over
    /// `vault.bin`, keeping the backup as `policy` says. Leftover temp files are removed.
    /// Never replaces a good backup with a damaged or partial `vault.bin`.
    pub fn save(&self, sealed: &SealedVault, policy: BackupPolicy) -> Result<(), VaultError> {
        let _ = (sealed, policy);
        unimplemented!("vault worker")
    }

    /// Reads a vault file from any path, to restore an encrypted backup (spec F9 Backup).
    pub fn load_external(path: &Path) -> Result<LockedVault, VaultError> {
        let _ = path;
        unimplemented!("vault worker")
    }

    /// Writes an encrypted backup copy to any path, atomically.
    pub fn export_backup(sealed: &SealedVault, path: &Path) -> Result<(), VaultError> {
        let _ = (sealed, path);
        unimplemented!("vault worker")
    }
}

/// A vault read from disk, still encrypted. Holds the primary file and, if present, the
/// backup, so unlocking can fall back to the backup when `vault.bin` is damaged.
pub struct LockedVault {
    _private: (),
}

impl LockedVault {
    /// Unlocks with the master password.
    ///
    /// Tries `vault.bin`. A wrong password returns [`UnlockError::WrongPassword`] and never
    /// tries the backup (it may still open with an older password). Only if `vault.bin` is
    /// missing or damaged is the backup tried with the same password; the result then
    /// reports [`VaultSource::Backup`].
    ///
    /// *Slow* (Argon2id). Background thread only.
    pub fn unlock_with_password(
        &self,
        password: &SecretString,
    ) -> Result<UnlockedVault, UnlockError> {
        let _ = password;
        unimplemented!("vault worker")
    }

    /// Unlocks with the recovery phrase, with the same fallback rules as the password.
    /// *Slow* (Argon2id). Background thread only.
    pub fn unlock_with_recovery(
        &self,
        phrase: &RecoveryPhrase,
    ) -> Result<UnlockedVault, UnlockError> {
        let _ = phrase;
        unimplemented!("vault worker")
    }

    /// True if `vault.bin` is missing or could not be parsed, so unlocking will use the
    /// backup. (Damage inside the encrypted body is only found while unlocking.)
    pub fn primary_damaged(&self) -> bool {
        unimplemented!("vault worker")
    }
}
