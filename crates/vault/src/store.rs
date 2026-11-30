//! The vault files on disk: `vault.bin` and `vault.bin.bak` (spec "Data model and storage").
//!
//! A primary written by a newer shellf (`TooNew`) is never bypassed in favour of the
//! backup: opening the older backup and saving would overwrite the newer file.

use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use shellf_core::SecretString;
use shellf_core::paths::DataDir;

use crate::error::{UnlockError, VaultError};
use crate::format::{MAX_FILE_LEN, SlotKind, VaultFile};
use crate::recovery::RecoveryPhrase;
use crate::vault::{OpenError, SealedVault, UnlockedVault};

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
    /// Normal save: the previous vault (the last file known to be good, see
    /// [`VaultStore`]) becomes the backup, then the new data replaces `vault.bin`.
    KeepPrevious,
    /// The backup also gets the new data. Use after a password change or a new recovery key
    /// (so the old password stops opening the backup) and after opening from the backup
    /// (so a damaged `vault.bin` never replaces the good backup).
    ReplaceWithNew,
}

/// The bytes of the last vault file known to be good, shared by every clone of a store.
type LastGood = Arc<Mutex<Option<Vec<u8>>>>;

fn lock(last_good: &LastGood) -> MutexGuard<'_, Option<Vec<u8>>> {
    // A panic while holding the lock cannot leave the bytes half-written; keep using them.
    last_good.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The vault files in the data folder.
///
/// Clones share the memory of the last vault file known to be good: the file whose body
/// authenticated at unlock, or the last file this store saved. `KeepPrevious` saves write
/// exactly those bytes to `vault.bin.bak`, so a `vault.bin` whose body was damaged on disk
/// is never copied over the backup.
#[derive(Clone)]
pub struct VaultStore {
    dir: PathBuf,
    primary: PathBuf,
    backup: PathBuf,
    last_good: LastGood,
}

impl std::fmt::Debug for VaultStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VaultStore")
            .field("dir", &self.dir)
            .field("knows_good_file", &lock(&self.last_good).is_some())
            .finish()
    }
}

/// `path` with `.tmp` appended (`vault.bin` -> `vault.bin.tmp`).
fn tmp_path(path: &Path) -> PathBuf {
    let mut name: OsString = path.as_os_str().to_owned();
    name.push(".tmp");
    PathBuf::from(name)
}

/// Writes `bytes` to `path` (create or truncate) and flushes them to disk.
fn write_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = fs::File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Renames `from` over `to`. On Windows the rename itself is flushed to disk before it
/// returns (`MoveFileExW` with write-through), so a save survives a power cut right after it.
fn rename(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        shellf_win::fs::rename_durable(from, to)
    }
    #[cfg(not(windows))]
    {
        fs::rename(from, to)
    }
}

/// Writes `bytes` to `path` through a temp file next to it and a rename.
fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = tmp_path(path);
    let result = write_synced(&tmp, bytes).and_then(|()| rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn remove_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

fn not_found() -> VaultError {
    VaultError::Io(io::Error::from(io::ErrorKind::NotFound))
}

fn is_not_found(err: &VaultError) -> bool {
    matches!(err, VaultError::Io(e) if e.kind() == io::ErrorKind::NotFound)
}

/// Reads and parses a vault file. `Ok(None)` if it does not exist; `Err(Io)` if it exists
/// but could not be read (locked by another program, a folder...), which is not damage;
/// `Damaged` if it is bigger than [`MAX_FILE_LEN`] (checked before reading) or does not parse.
fn read_file(path: &Path) -> Result<Option<VaultFile>, VaultError> {
    let len = match fs::metadata(path) {
        Ok(meta) => meta.len(),
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(VaultError::Io(err)),
    };
    if len > MAX_FILE_LEN {
        return Err(VaultError::Damaged);
    }
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(VaultError::Io(err)),
    };
    // The file could have grown between the two calls.
    if bytes.len() as u64 > MAX_FILE_LEN {
        return Err(VaultError::Damaged);
    }
    VaultFile::parse(bytes).map(Some)
}

impl VaultStore {
    /// The vault files inside `dir` (`vault.bin`, `vault.bin.bak`).
    pub fn new(dir: &DataDir) -> Self {
        Self {
            dir: dir.path().to_path_buf(),
            primary: dir.vault_file(),
            backup: dir.vault_backup_file(),
            last_good: Arc::new(Mutex::new(None)),
        }
    }

    /// Cheap startup check: is this the first run?
    pub fn state(&self) -> StoreState {
        if self.primary.exists() || self.backup.exists() {
            StoreState::Present
        } else {
            StoreState::Missing
        }
    }

    /// Reads `vault.bin` and `vault.bin.bak` from disk, without decrypting anything.
    ///
    /// The backup is used only if `vault.bin` is missing or damaged (does not parse, too
    /// big, or its body fails authentication while unlocking). Fails if neither file can be
    /// used, if `vault.bin` is too new, or if `vault.bin` exists but cannot be read
    /// (`VaultError::Io`, for example while antivirus or sync software holds it): falling
    /// back then could let older backup data overwrite a newer `vault.bin`.
    pub fn load(&self) -> Result<LockedVault, VaultError> {
        let primary = match read_file(&self.primary) {
            Ok(Some(file)) => Ok(file),
            Ok(None) => Err(not_found()),
            Err(VaultError::Io(err)) => return Err(VaultError::Io(err)),
            Err(VaultError::TooNew) => return Err(VaultError::TooNew),
            Err(err) => Err(err),
        };
        let locked = |primary, backup| LockedVault {
            primary,
            backup,
            source: VaultSource::Primary,
            last_good: Some(Arc::clone(&self.last_good)),
        };
        match (primary, read_file(&self.backup)) {
            // A missing or unreadable backup is fine as long as the primary is good.
            (Ok(file), backup) => Ok(locked(Ok(file), backup.ok().flatten())),
            (Err(err), Ok(Some(backup))) => Ok(locked(Err(err), Some(backup))),
            (Err(err), Ok(None)) => Err(err),
            (Err(err), Err(backup_err)) => Err(
                if is_not_found(&err) || matches!(backup_err, VaultError::Io(_)) {
                    backup_err
                } else {
                    err
                },
            ),
        }
    }

    /// Writes the vault atomically (spec): temp file, flush to disk, rename over
    /// `vault.bin`, keeping the backup as `policy` says. Leftover temp files are removed.
    ///
    /// - `KeepPrevious` writes the last vault file known to be good (see [`VaultStore`]) to
    ///   `vault.bin.bak`, then replaces `vault.bin`. If none is known yet, the backup is left
    ///   as it is. So a damaged or partial `vault.bin` never replaces a good backup.
    /// - `ReplaceWithNew` replaces `vault.bin`, then writes the same bytes to the backup. If
    ///   that second write fails, the stale `vault.bin.bak` is removed if possible (so an old
    ///   password cannot open it) and the save still succeeds, because the new `vault.bin`
    ///   is in place.
    pub fn save(&self, sealed: &SealedVault, policy: BackupPolicy) -> Result<(), VaultError> {
        crate::format::check_file_len(sealed.as_bytes().len())?;
        fs::create_dir_all(&self.dir)?;
        let tmp = tmp_path(&self.primary);
        let backup_tmp = tmp_path(&self.backup);
        remove_if_present(&tmp)?;
        remove_if_present(&backup_tmp)?;
        let result = self.save_inner(sealed.as_bytes(), policy, &tmp);
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
            let _ = fs::remove_file(&backup_tmp);
        }
        result.map_err(VaultError::Io)?;
        *lock(&self.last_good) = Some(sealed.as_bytes().to_vec());
        Ok(())
    }

    fn save_inner(&self, bytes: &[u8], policy: BackupPolicy, tmp: &Path) -> io::Result<()> {
        write_synced(tmp, bytes)?;
        match policy {
            BackupPolicy::KeepPrevious => {
                let previous = lock(&self.last_good).clone();
                if let Some(previous) = previous {
                    write_atomic(&self.backup, &previous)?;
                }
                rename(tmp, &self.primary)
            }
            BackupPolicy::ReplaceWithNew => {
                rename(tmp, &self.primary)?;
                if write_atomic(&self.backup, bytes).is_err() {
                    // Best effort: a stale backup could still open with an old password.
                    let _ = fs::remove_file(&self.backup);
                }
                Ok(())
            }
        }
    }

    /// Reads a vault file from any path, to restore an encrypted backup (spec F9 Backup).
    /// Files over 64 MiB are refused as damaged before reading.
    pub fn load_external(path: &Path) -> Result<LockedVault, VaultError> {
        match read_file(path)? {
            Some(file) => Ok(LockedVault {
                primary: Ok(file),
                backup: None,
                source: VaultSource::External,
                last_good: None,
            }),
            None => Err(not_found()),
        }
    }

    /// Writes an encrypted backup copy to any path, atomically.
    pub fn export_backup(sealed: &SealedVault, path: &Path) -> Result<(), VaultError> {
        crate::format::check_file_len(sealed.as_bytes().len())?;
        write_atomic(path, sealed.as_bytes()).map_err(VaultError::Io)
    }

    /// Restore (spec F9 Backup): keeps the vault now on this PC, exactly as it is on disk
    /// (still encrypted), as `vault-before-restore-<stamp>.bin` in the data folder, and its
    /// spare copy `vault.bin.bak`, when it differs, as `vault-before-restore-<stamp>.bin.bak`
    /// (when `vault.bin` is damaged, the spare may be the only good copy). Then saves
    /// `restored` as `vault.bin` and `vault.bin.bak` (`ReplaceWithNew`, so no copy of the old
    /// vault stays under those names). Returns the kept file's name, if there was a vault to
    /// keep. Nothing is replaced if keeping the old vault fails. Use through
    /// [`crate::VaultWriter::restore`] so it is ordered with every other save.
    pub fn restore(
        &self,
        restored: &SealedVault,
        stamp: &str,
    ) -> Result<Option<String>, VaultError> {
        crate::format::check_file_len(restored.as_bytes().len())?;
        fs::create_dir_all(&self.dir)?;
        let read_if_there = |path: &Path| match fs::read(path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(VaultError::Io(err)),
        };
        let (current, spare) = match (read_if_there(&self.primary)?, read_if_there(&self.backup)?) {
            (Some(primary), Some(backup)) if primary != backup => (Some(primary), Some(backup)),
            (Some(primary), _) => (Some(primary), None),
            (None, backup) => (backup, None),
        };
        let kept = match current {
            Some(bytes) => {
                let name = format!("vault-before-restore-{stamp}.bin");
                let path = self.dir.join(&name);
                let spare_path = self.dir.join(format!("{name}.bak"));
                if path.exists() || spare_path.exists() {
                    return Err(VaultError::Io(io::Error::from(
                        io::ErrorKind::AlreadyExists,
                    )));
                }
                write_atomic(&path, &bytes)?;
                if let Some(spare) = spare {
                    write_atomic(&spare_path, &spare)?;
                }
                Some(name)
            }
            None => None,
        };
        // The old vault's bytes must not be written back as `vault.bin.bak` later.
        *lock(&self.last_good) = None;
        self.save(restored, BackupPolicy::ReplaceWithNew)?;
        Ok(kept)
    }
}

/// A vault read from disk, still encrypted. Holds the primary file and, if present, the
/// backup, so unlocking can fall back to the backup when `vault.bin` is damaged.
pub struct LockedVault {
    /// `vault.bin` (or the external file), or why it could not be used (missing or damaged).
    primary: Result<VaultFile, VaultError>,
    backup: Option<VaultFile>,
    /// What to report when the primary opens.
    source: VaultSource,
    /// The store's memory of the last good file (`None` for external files).
    last_good: Option<LastGood>,
}

impl std::fmt::Debug for LockedVault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LockedVault")
            .field("primary_damaged", &self.primary_damaged())
            .field("has_backup", &self.backup.is_some())
            .finish()
    }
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
        self.unlock(SlotKind::Password, password.expose().as_bytes())
    }

    /// Unlocks with the recovery phrase, with the same fallback rules as the password.
    /// *Slow* (Argon2id). Background thread only.
    pub fn unlock_with_recovery(
        &self,
        phrase: &RecoveryPhrase,
    ) -> Result<UnlockedVault, UnlockError> {
        self.unlock(SlotKind::Recovery, phrase.canonical().as_bytes())
    }

    /// Unlocks with the data key kept by Windows for this account (decision 144). A key
    /// that does not fit `vault.bin` (it is from before a password change, or the body is
    /// damaged: AEAD cannot tell which) is [`UnlockError::WrongPassword`], and the backup is
    /// then *not* tried, so an old key can never open an older file in its place; the app
    /// asks for the master password, which tells the cases apart. Only a missing or
    /// unparseable `vault.bin` falls back to the backup. Fast (no Argon2id), but it reads
    /// and decrypts: background thread.
    pub fn unlock_with_device_key(&self, key: &[u8]) -> Result<UnlockedVault, UnlockError> {
        let open = |file: &VaultFile, source| UnlockedVault::open_with_data_key(file, key, source);
        if let Ok(file) = &self.primary {
            return match open(file, self.source) {
                Ok(vault) => Ok(self.opened(file, vault)),
                Err(OpenError::Vault(err)) => Err(UnlockError::Vault(err)),
                Err(OpenError::WrongSecret | OpenError::BodyDamaged) => {
                    Err(UnlockError::WrongPassword)
                }
            };
        }
        match &self.backup {
            Some(backup) => match open(backup, VaultSource::Backup) {
                Ok(vault) => Ok(self.opened(backup, vault)),
                Err(OpenError::Vault(err)) => Err(UnlockError::Vault(err)),
                Err(_) => Err(UnlockError::WrongPassword),
            },
            None => Err(UnlockError::WrongPassword),
        }
    }

    /// True if `vault.bin` is missing or could not be parsed, so unlocking will use the
    /// backup. (Damage inside the encrypted body is only found while unlocking.)
    pub fn primary_damaged(&self) -> bool {
        self.primary.is_err()
    }

    /// Remembers `file` as the last good vault file of the store it came from.
    fn opened(&self, file: &VaultFile, vault: UnlockedVault) -> UnlockedVault {
        if let Some(last_good) = &self.last_good {
            *lock(last_good) = Some(file.bytes().to_vec());
        }
        vault
    }

    fn unlock(&self, kind: SlotKind, secret: &[u8]) -> Result<UnlockedVault, UnlockError> {
        let wrong = || match kind {
            SlotKind::Password => UnlockError::WrongPassword,
            SlotKind::Recovery => UnlockError::WrongRecoveryKey,
        };
        let primary_error = match &self.primary {
            Ok(file) => match UnlockedVault::open(file, kind, secret, self.source) {
                Ok(vault) => return Ok(self.opened(file, vault)),
                Err(OpenError::WrongSecret) => return Err(wrong()),
                Err(OpenError::Vault(err)) => return Err(UnlockError::Vault(err)),
                Err(OpenError::BodyDamaged) => VaultError::Damaged,
            },
            // Missing or unparseable.
            Err(_) => VaultError::Damaged,
        };
        let Some(backup) = &self.backup else {
            return Err(UnlockError::Vault(primary_error));
        };
        match UnlockedVault::open(backup, kind, secret, VaultSource::Backup) {
            Ok(vault) => Ok(self.opened(backup, vault)),
            Err(OpenError::WrongSecret) => Err(wrong()),
            Err(OpenError::BodyDamaged) => Err(UnlockError::Vault(VaultError::Damaged)),
            Err(OpenError::Vault(err)) => Err(UnlockError::Vault(err)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::{HEADER_LEN, PASSWORD_SLOT_OFFSET};
    use crate::kdf::KdfParams;
    use crate::vault::tests::full_model;

    struct Fixture {
        _dir: tempfile::TempDir,
        data_dir: DataDir,
        store: VaultStore,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().expect("tempdir");
        let data_dir = DataDir::at(dir.path().join("shellf"));
        let store = VaultStore::new(&data_dir);
        Fixture {
            _dir: dir,
            data_dir,
            store,
        }
    }

    fn pw(text: &str) -> SecretString {
        SecretString::from(text)
    }

    fn new_vault(password: &str) -> UnlockedVault {
        UnlockedVault::create(&pw(password), KdfParams::insecure_for_tests(), full_model())
            .expect("create")
    }

    fn flip(path: &Path, at: usize) {
        let mut bytes = fs::read(path).expect("read");
        bytes[at] ^= 0xFF;
        fs::write(path, bytes).expect("write");
    }

    #[test]
    fn state_and_missing() {
        let f = fixture();
        assert_eq!(f.store.state(), StoreState::Missing);
        assert!(f.store.load().is_err());
        fs::create_dir_all(f.data_dir.path()).expect("mkdir");
        fs::write(f.data_dir.vault_backup_file(), b"x").expect("write");
        assert_eq!(f.store.state(), StoreState::Present);
    }

    #[test]
    fn device_key_unlocks_until_the_password_changes() {
        let f = fixture();
        let vault = new_vault("pw one");
        let key = vault.device_unlock_key();
        assert_eq!(key.len(), 32);
        f.store
            .save(&vault.seal().expect("seal"), BackupPolicy::KeepPrevious)
            .expect("save");
        let locked = f.store.load().expect("load");
        let opened = locked.unlock_with_device_key(&key).expect("device unlock");
        assert_eq!(opened.data(), vault.data());
        assert!(matches!(
            locked.unlock_with_device_key(&[7u8; 32]),
            Err(UnlockError::WrongPassword)
        ));
        assert!(matches!(
            locked.unlock_with_device_key(&key[..31]),
            Err(UnlockError::WrongPassword)
        ));
        // A password change replaces the data key (decision 037): the old key no longer
        // opens the new file, and the backup is not tried in its place.
        let next = vault
            .with_new_password(&pw("pw two"), vault.kdf_params())
            .expect("change");
        f.store
            .save(&next.seal().expect("seal"), BackupPolicy::KeepPrevious)
            .expect("save");
        let locked = f.store.load().expect("load");
        assert!(matches!(
            locked.unlock_with_device_key(&key),
            Err(UnlockError::WrongPassword)
        ));
        let fresh = next.device_unlock_key();
        assert_ne!(*fresh, *key);
        locked.unlock_with_device_key(&fresh).expect("new key");
        // A missing primary falls back to the backup, as with the password.
        fs::remove_file(f.data_dir.vault_file()).expect("remove");
        let locked = f.store.load().expect("load");
        let from_backup = locked.unlock_with_device_key(&key).expect("backup");
        assert_eq!(from_backup.source(), VaultSource::Backup);
    }

    #[test]
    fn save_load_unlock_with_password_and_phrase() {
        let f = fixture();
        let vault = new_vault("pw one");
        f.store
            .save(&vault.seal().expect("seal"), BackupPolicy::KeepPrevious)
            .expect("save");
        assert_eq!(f.store.state(), StoreState::Present);
        let locked = f.store.load().expect("load");
        assert!(!locked.primary_damaged());
        let opened = locked.unlock_with_password(&pw("pw one")).expect("unlock");
        assert_eq!(opened.data(), vault.data());
        assert_eq!(opened.source(), VaultSource::Primary);
        let phrase = RecoveryPhrase::parse(&vault.recovery_phrase().canonical()).expect("parse");
        let by_phrase = locked.unlock_with_recovery(&phrase).expect("unlock");
        assert_eq!(by_phrase.data(), vault.data());
        assert!(!f.data_dir.path().join("vault.bin.tmp").exists());
        assert!(!f.data_dir.path().join("vault.bin.bak.tmp").exists());
    }

    #[test]
    fn wrong_secrets() {
        let f = fixture();
        let vault = new_vault("right");
        f.store
            .save(&vault.seal().expect("seal"), BackupPolicy::KeepPrevious)
            .expect("save");
        let locked = f.store.load().expect("load");
        assert!(matches!(
            locked.unlock_with_password(&pw("wrong")),
            Err(UnlockError::WrongPassword)
        ));
        let other = RecoveryPhrase::generate();
        assert!(matches!(
            locked.unlock_with_recovery(&other),
            Err(UnlockError::WrongRecoveryKey)
        ));
    }

    #[test]
    fn keep_previous_rotates_backup() {
        let f = fixture();
        let mut vault = new_vault("pw");
        let first = vault.seal().expect("seal");
        f.store
            .save(&first, BackupPolicy::KeepPrevious)
            .expect("save");
        assert!(!f.data_dir.vault_backup_file().exists());
        vault.data_mut().sessions.clear();
        f.store
            .save(&vault.seal().expect("seal"), BackupPolicy::KeepPrevious)
            .expect("save");
        assert_eq!(
            fs::read(f.data_dir.vault_backup_file()).expect("read"),
            first.as_bytes()
        );
    }

    #[test]
    fn change_password_replace_with_new_locks_out_old_password_in_backup() {
        let f = fixture();
        let mut vault = new_vault("old password");
        let phrase = RecoveryPhrase::parse(&vault.recovery_phrase().canonical()).expect("parse");
        f.store
            .save(&vault.seal().expect("seal"), BackupPolicy::KeepPrevious)
            .expect("save");
        f.store
            .save(&vault.seal().expect("seal"), BackupPolicy::KeepPrevious)
            .expect("save");
        vault
            .change_password(&pw("new password"), KdfParams::insecure_for_tests())
            .expect("change");
        f.store
            .save(&vault.seal().expect("seal"), BackupPolicy::ReplaceWithNew)
            .expect("save");

        let locked = f.store.load().expect("load");
        assert!(matches!(
            locked.unlock_with_password(&pw("old password")),
            Err(UnlockError::WrongPassword)
        ));
        assert!(locked.unlock_with_password(&pw("new password")).is_ok());
        assert!(locked.unlock_with_recovery(&phrase).is_ok());

        let backup = VaultStore::load_external(&f.data_dir.vault_backup_file()).expect("load");
        assert!(matches!(
            backup.unlock_with_password(&pw("old password")),
            Err(UnlockError::WrongPassword)
        ));
        let opened = backup
            .unlock_with_password(&pw("new password"))
            .expect("unlock");
        assert_eq!(opened.source(), VaultSource::External);
    }

    #[test]
    fn damaged_primary_falls_back_to_backup() {
        let f = fixture();
        let vault = new_vault("pw");
        let sealed = vault.seal().expect("seal");
        f.store
            .save(&sealed, BackupPolicy::ReplaceWithNew)
            .expect("save");

        // Unparseable primary.
        fs::write(f.data_dir.vault_file(), b"garbage").expect("write");
        let locked = f.store.load().expect("load");
        assert!(locked.primary_damaged());
        let opened = locked.unlock_with_password(&pw("pw")).expect("unlock");
        assert_eq!(opened.source(), VaultSource::Backup);
        assert_eq!(opened.data(), vault.data());

        // Missing primary.
        fs::remove_file(f.data_dir.vault_file()).expect("rm");
        let locked = f.store.load().expect("load");
        assert!(locked.primary_damaged());
        let opened = locked.unlock_with_password(&pw("pw")).expect("unlock");
        assert_eq!(opened.source(), VaultSource::Backup);

        // Body damaged after the key unwrapped: found only while unlocking.
        f.store
            .save(&sealed, BackupPolicy::ReplaceWithNew)
            .expect("save");
        let len = sealed.as_bytes().len();
        flip(&f.data_dir.vault_file(), len - 1);
        let locked = f.store.load().expect("load");
        assert!(!locked.primary_damaged());
        let opened = locked.unlock_with_password(&pw("pw")).expect("unlock");
        assert_eq!(opened.source(), VaultSource::Backup);
        let phrase = RecoveryPhrase::parse(&vault.recovery_phrase().canonical()).expect("parse");
        let opened = locked.unlock_with_recovery(&phrase).expect("unlock");
        assert_eq!(opened.source(), VaultSource::Backup);
    }

    #[test]
    fn wrong_password_on_good_primary_never_opens_backup() {
        let f = fixture();
        // Backup opens with "old", primary only with "new".
        let mut vault = new_vault("old");
        f.store
            .save(&vault.seal().expect("seal"), BackupPolicy::KeepPrevious)
            .expect("save");
        vault
            .change_password(&pw("new"), KdfParams::insecure_for_tests())
            .expect("change");
        f.store
            .save(&vault.seal().expect("seal"), BackupPolicy::KeepPrevious)
            .expect("save");
        let locked = f.store.load().expect("load");
        assert!(matches!(
            locked.unlock_with_password(&pw("old")),
            Err(UnlockError::WrongPassword)
        ));
        // A damaged password slot reads as a wrong password too, and still no fallback.
        flip(&f.data_dir.vault_file(), PASSWORD_SLOT_OFFSET + 50);
        let locked = f.store.load().expect("load");
        assert!(matches!(
            locked.unlock_with_password(&pw("old")),
            Err(UnlockError::WrongPassword)
        ));
    }

    #[test]
    fn keep_previous_never_copies_damaged_primary_over_backup() {
        let f = fixture();
        let vault = new_vault("pw");
        let good = vault.seal().expect("seal");
        f.store
            .save(&good, BackupPolicy::ReplaceWithNew)
            .expect("save");

        // Truncated primary: the backup becomes the last good file, never the broken one.
        let bytes = fs::read(f.data_dir.vault_file()).expect("read");
        fs::write(f.data_dir.vault_file(), &bytes[..HEADER_LEN + 3]).expect("write");
        let second = vault.seal().expect("seal");
        f.store
            .save(&second, BackupPolicy::KeepPrevious)
            .expect("save");
        assert_eq!(
            fs::read(f.data_dir.vault_backup_file()).expect("read"),
            good.as_bytes()
        );

        // Garbage primary.
        fs::write(f.data_dir.vault_file(), b"not a vault").expect("write");
        f.store
            .save(&vault.seal().expect("seal"), BackupPolicy::KeepPrevious)
            .expect("save");
        assert_eq!(
            fs::read(f.data_dir.vault_backup_file()).expect("read"),
            second.as_bytes()
        );
        let backup = VaultStore::load_external(&f.data_dir.vault_backup_file()).expect("load");
        assert!(backup.unlock_with_password(&pw("pw")).is_ok());
    }

    #[test]
    fn keep_previous_never_copies_a_damaged_body_over_backup() {
        // The reviewer's scenario: vault.bin's body is damaged on disk while unlocked.
        let f = fixture();
        let vault = new_vault("pw");
        f.store
            .save(&vault.seal().expect("seal"), BackupPolicy::ReplaceWithNew)
            .expect("save");
        // A fresh store (app restart) that learns the good file by unlocking it.
        let store = VaultStore::new(&f.data_dir);
        let unlocked = store
            .clone()
            .load()
            .expect("load")
            .unlock_with_password(&pw("pw"))
            .expect("unlock");
        let len = fs::read(f.data_dir.vault_file()).expect("read").len();
        flip(&f.data_dir.vault_file(), len - 5);
        store
            .save(&unlocked.seal().expect("seal"), BackupPolicy::KeepPrevious)
            .expect("save");
        let backup = VaultStore::load_external(&f.data_dir.vault_backup_file()).expect("load");
        assert!(backup.unlock_with_password(&pw("pw")).is_ok());
    }

    #[test]
    fn keep_previous_without_a_known_good_file_leaves_backup_alone() {
        let f = fixture();
        let vault = new_vault("pw");
        f.store
            .save(&vault.seal().expect("seal"), BackupPolicy::ReplaceWithNew)
            .expect("save");
        let backup = fs::read(f.data_dir.vault_backup_file()).expect("read");
        // A new store has not unlocked or saved anything yet.
        let fresh = VaultStore::new(&f.data_dir);
        fresh
            .save(&vault.seal().expect("seal"), BackupPolicy::KeepPrevious)
            .expect("save");
        assert_eq!(
            fs::read(f.data_dir.vault_backup_file()).expect("read"),
            backup
        );
        // External files never count as known good.
        let external = VaultStore::new(&f.data_dir);
        VaultStore::load_external(&f.data_dir.vault_file())
            .expect("load")
            .unlock_with_password(&pw("pw"))
            .expect("unlock");
        external
            .save(&vault.seal().expect("seal"), BackupPolicy::KeepPrevious)
            .expect("save");
        assert_eq!(
            fs::read(f.data_dir.vault_backup_file()).expect("read"),
            backup
        );
    }

    #[test]
    fn unreadable_primary_is_an_error_not_a_fallback() {
        let f = fixture();
        let vault = new_vault("pw");
        f.store
            .save(&vault.seal().expect("seal"), BackupPolicy::ReplaceWithNew)
            .expect("save");
        // vault.bin exists but cannot be read as a file.
        fs::remove_file(f.data_dir.vault_file()).expect("rm");
        fs::create_dir(f.data_dir.vault_file()).expect("mkdir");
        assert!(matches!(f.store.load(), Err(VaultError::Io(_))));
    }

    #[test]
    fn oversized_files_are_damaged_before_reading() {
        let f = fixture();
        let vault = new_vault("pw");
        f.store
            .save(&vault.seal().expect("seal"), BackupPolicy::ReplaceWithNew)
            .expect("save");
        // A sparse file just over 64 MiB.
        let big = fs::File::options()
            .write(true)
            .open(f.data_dir.vault_file())
            .expect("open");
        big.set_len(MAX_FILE_LEN + 1).expect("grow");
        drop(big);
        assert!(matches!(
            VaultStore::load_external(&f.data_dir.vault_file()),
            Err(VaultError::Damaged)
        ));
        // As the primary it counts as damaged, so the good backup is used.
        let locked = f.store.load().expect("load");
        assert!(locked.primary_damaged());
        let opened = locked.unlock_with_password(&pw("pw")).expect("unlock");
        assert_eq!(opened.source(), VaultSource::Backup);
        // Exactly the limit is still read (and then fails to parse as a vault).
        let at_limit = fs::File::options()
            .write(true)
            .open(f.data_dir.vault_file())
            .expect("open");
        at_limit.set_len(MAX_FILE_LEN).expect("shrink");
        drop(at_limit);
        assert!(matches!(
            VaultStore::load_external(&f.data_dir.vault_file()),
            Err(VaultError::Damaged)
        ));
    }

    #[test]
    fn replace_with_new_survives_a_failed_backup_write() {
        let f = fixture();
        let vault = new_vault("pw");
        fs::create_dir_all(f.data_dir.vault_backup_file()).expect("mkdir");
        fs::write(f.data_dir.vault_backup_file().join("blocker"), b"x").expect("write");
        let sealed = vault.seal().expect("seal");
        f.store
            .save(&sealed, BackupPolicy::ReplaceWithNew)
            .expect("the new primary is in place, so the save succeeds");
        assert_eq!(
            fs::read(f.data_dir.vault_file()).expect("read"),
            sealed.as_bytes()
        );
        assert!(!f.data_dir.path().join("vault.bin.bak.tmp").exists());
    }

    #[test]
    fn stale_temp_files_are_removed_and_folder_created() {
        let f = fixture();
        assert!(!f.data_dir.path().exists());
        let vault = new_vault("pw");
        f.store
            .save(&vault.seal().expect("seal"), BackupPolicy::KeepPrevious)
            .expect("save");
        fs::write(f.data_dir.path().join("vault.bin.tmp"), b"stale").expect("write");
        fs::write(f.data_dir.path().join("vault.bin.bak.tmp"), b"stale").expect("write");
        f.store
            .save(&vault.seal().expect("seal"), BackupPolicy::KeepPrevious)
            .expect("save");
        assert!(!f.data_dir.path().join("vault.bin.tmp").exists());
        assert!(!f.data_dir.path().join("vault.bin.bak.tmp").exists());
        assert!(
            f.store
                .load()
                .expect("load")
                .unlock_with_password(&pw("pw"))
                .is_ok()
        );
    }

    #[test]
    fn too_new_primary_is_refused_not_bypassed() {
        let f = fixture();
        let vault = new_vault("pw");
        f.store
            .save(&vault.seal().expect("seal"), BackupPolicy::ReplaceWithNew)
            .expect("save");
        let mut bytes = fs::read(f.data_dir.vault_file()).expect("read");
        bytes[8..10].copy_from_slice(&2u16.to_le_bytes());
        fs::write(f.data_dir.vault_file(), &bytes).expect("write");
        assert!(matches!(f.store.load(), Err(VaultError::TooNew)));
        assert!(matches!(
            VaultStore::load_external(&f.data_dir.vault_file()),
            Err(VaultError::TooNew)
        ));
    }

    #[test]
    fn export_and_load_external() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("my backup.shellf");
        let vault = new_vault("pw");
        VaultStore::export_backup(&vault.seal().expect("seal"), &path).expect("export");
        assert!(!dir.path().join("my backup.shellf.tmp").exists());
        let locked = VaultStore::load_external(&path).expect("load");
        let opened = locked.unlock_with_password(&pw("pw")).expect("unlock");
        assert_eq!(opened.source(), VaultSource::External);
        assert!(VaultStore::load_external(&dir.path().join("missing")).is_err());
    }

    #[test]
    fn oversized_files_are_never_written() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = VaultStore::new(&DataDir::at(dir.path()));
        let too_big = SealedVault::from_raw_for_tests(vec![0u8; (MAX_FILE_LEN + 1) as usize]);
        assert!(matches!(
            store.save(&too_big, BackupPolicy::KeepPrevious),
            Err(VaultError::TooLarge)
        ));
        assert!(!dir.path().join("vault.bin").exists());
        let external = dir.path().join("backup.shellf");
        assert!(matches!(
            VaultStore::export_backup(&too_big, &external),
            Err(VaultError::TooLarge)
        ));
        assert!(!external.exists());
    }
}
