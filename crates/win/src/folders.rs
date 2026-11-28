//! Known Windows folders.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{
    FOLDERID_Downloads, FOLDERID_RoamingAppData, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
};
use windows::core::{GUID, PWSTR};

use crate::error::WinError;

/// Frees a string that the shell allocated with the COM task allocator.
struct CoTaskString(PWSTR);

impl Drop for CoTaskString {
    fn drop(&mut self) {
        // SAFETY: the pointer came from SHGetKnownFolderPath, which allocates with the
        // COM task allocator; it is freed exactly once here (null is allowed).
        unsafe { CoTaskMemFree(Some(self.0.0.cast_const().cast())) };
    }
}

/// The Roaming AppData folder (`%APPDATA%`), from `SHGetKnownFolderPath`.
pub fn roaming_app_data() -> Result<PathBuf, WinError> {
    known_folder(&FOLDERID_RoamingAppData, "find the Roaming AppData folder")
}

/// The user's Downloads folder (the file panel suggests saving downloads there).
pub fn downloads() -> Result<PathBuf, WinError> {
    known_folder(&FOLDERID_Downloads, "find the Downloads folder")
}

fn known_folder(id: &GUID, context: &'static str) -> Result<PathBuf, WinError> {
    // SAFETY: the GUID reference is valid for the call, the flags are a documented value
    // and `None` means "the current user". The returned string is owned by the guard below.
    let path = unsafe { SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) }
        .map_err(|source| WinError { context, source })?;
    let path = CoTaskString(path);
    if path.0.is_null() {
        return Err(WinError {
            context,
            source: windows::core::Error::from_hresult(windows::Win32::Foundation::E_UNEXPECTED),
        });
    }
    // SAFETY: on success the shell returns a valid, NUL-terminated wide string that stays
    // alive until the guard frees it, after this borrow ends.
    let wide = unsafe { path.0.as_wide() };
    Ok(PathBuf::from(OsString::from_wide(wide)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roaming_app_data_exists() {
        let path = roaming_app_data().expect("Roaming AppData");
        assert!(path.is_absolute(), "{}", path.display());
        assert!(path.is_dir(), "{}", path.display());
    }
}
