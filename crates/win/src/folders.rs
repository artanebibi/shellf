//! Known Windows folders.

use std::path::PathBuf;

use crate::error::WinError;

/// The Roaming AppData folder (`%APPDATA%`), from `SHGetKnownFolderPath`.
pub fn roaming_app_data() -> Result<PathBuf, WinError> {
    unimplemented!("win worker")
}
