//! Where shellf keeps its files.
//!
//! Normally everything sits in `%APPDATA%\shellf\`. In portable mode (a folder named `data`
//! next to `shellf.exe`) everything sits in that folder instead, so the app can run from a
//! USB stick. The caller supplies the exe folder and the Roaming AppData folder, which keeps
//! this module free of Windows API calls and testable anywhere.

use std::path::{Path, PathBuf};

use crate::APP_NAME;

/// Name of the folder next to the exe that switches on portable mode.
pub const PORTABLE_DIR_NAME: &str = "data";

/// The encrypted vault.
pub const VAULT_FILE: &str = "vault.bin";
/// The previous vault, kept to recover from a failed write.
pub const VAULT_BACKUP_FILE: &str = "vault.bin.bak";
/// Plain settings with no machine data.
pub const SETTINGS_FILE: &str = "settings.toml";
/// Wrong-password counter for the unlock delay (no machine data).
pub const UNLOCK_GUARD_FILE: &str = "unlock-guard.toml";
/// App logs, with hosts and users masked.
pub const LOGS_DIR: &str = "logs";
/// Imported and edited themes (no machine data).
pub const THEMES_DIR: &str = "themes";

/// The folder that holds all of shellf's files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataDir {
    path: PathBuf,
    portable: bool,
}

impl DataDir {
    /// Portable mode if `<exe_dir>\data` exists, otherwise `<roaming_app_data>\shellf`.
    pub fn resolve(exe_dir: &Path, roaming_app_data: &Path) -> Self {
        let portable = exe_dir.join(PORTABLE_DIR_NAME);
        if portable.is_dir() {
            Self {
                path: portable,
                portable: true,
            }
        } else {
            Self {
                path: roaming_app_data.join(APP_NAME),
                portable: false,
            }
        }
    }

    /// Uses the given folder as is (for tests and tools).
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            portable: false,
        }
    }

    /// The folder itself.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// True when running in portable mode.
    pub fn is_portable(&self) -> bool {
        self.portable
    }

    pub fn vault_file(&self) -> PathBuf {
        self.path.join(VAULT_FILE)
    }

    pub fn vault_backup_file(&self) -> PathBuf {
        self.path.join(VAULT_BACKUP_FILE)
    }

    pub fn settings_file(&self) -> PathBuf {
        self.path.join(SETTINGS_FILE)
    }

    pub fn unlock_guard_file(&self) -> PathBuf {
        self.path.join(UNLOCK_GUARD_FILE)
    }

    /// The vault key protected by Windows DPAPI for the current Windows account, present only
    /// while "open shellf without the master password" is on (decision 144).
    pub fn device_unlock_file(&self) -> PathBuf {
        self.path.join("device-unlock.bin")
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.path.join(LOGS_DIR)
    }

    pub fn themes_dir(&self) -> PathBuf {
        self.path.join(THEMES_DIR)
    }

    /// Lock file that keeps a second copy of the app from using the same folder.
    pub fn instance_lock_file(&self) -> PathBuf {
        self.path.join(format!("{APP_NAME}.lock"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_mode_uses_app_data() {
        let exe = tempfile::tempdir().expect("tempdir");
        let app_data = tempfile::tempdir().expect("tempdir");
        let dir = DataDir::resolve(exe.path(), app_data.path());
        assert!(!dir.is_portable());
        assert_eq!(dir.path(), app_data.path().join("shellf"));
        assert_eq!(
            dir.vault_file(),
            app_data.path().join("shellf").join("vault.bin")
        );
    }

    #[test]
    fn portable_mode_when_data_folder_exists() {
        let exe = tempfile::tempdir().expect("tempdir");
        let app_data = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir(exe.path().join("data")).expect("mkdir");
        let dir = DataDir::resolve(exe.path(), app_data.path());
        assert!(dir.is_portable());
        assert_eq!(dir.path(), exe.path().join("data"));
        assert_eq!(
            dir.instance_lock_file(),
            exe.path().join("data").join("shellf.lock")
        );
    }

    #[test]
    fn a_file_named_data_does_not_switch_on_portable_mode() {
        let exe = tempfile::tempdir().expect("tempdir");
        let app_data = tempfile::tempdir().expect("tempdir");
        std::fs::write(exe.path().join("data"), b"not a folder").expect("write");
        assert!(!DataDir::resolve(exe.path(), app_data.path()).is_portable());
    }
}
