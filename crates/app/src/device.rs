//! Windows side of "open shellf without the master password on this Windows account"
//! (decision 144): reading and writing `device-unlock.bin` with DPAPI. Every function
//! touches disk or DPAPI: background threads only. Errors are plain sentences without
//! paths or OS text; the key is never logged.

use std::path::Path;

use zeroize::Zeroizing;

use crate::logic::device_unlock::{ENTROPY, decode, encode};

/// The option is on: the file exists. A cheap metadata check.
pub fn is_on(path: &Path) -> bool {
    path.is_file()
}

/// The vault key kept for this Windows account, if the file is there, is shellf's and
/// DPAPI opens it (same Windows user on the same PC).
pub fn read_key(path: &Path) -> Option<Zeroizing<Vec<u8>>> {
    let bytes = std::fs::read(path).ok()?;
    let blob = decode(&bytes)?;
    match shellf_win::dpapi::unprotect(blob, ENTROPY) {
        Ok(key) => Some(key),
        Err(_) => {
            log::warn!("the Windows account key for shellf could not be opened");
            None
        }
    }
}

/// Protects `key` for this Windows account and writes the file (through a temporary file
/// and a rename, so a crash never leaves half a file).
pub fn write_key(path: &Path, key: &[u8]) -> Result<(), &'static str> {
    let blob = shellf_win::dpapi::protect(key, ENTROPY)
        .map_err(|_| "Windows could not protect the key for this account.")?;
    let tmp = path.with_extension("bin.tmp");
    std::fs::write(&tmp, encode(&blob)).map_err(|_| "The file could not be written.")?;
    std::fs::rename(&tmp, path).map_err(|_| {
        let _ = std::fs::remove_file(&tmp);
        "The file could not be written."
    })
}

/// Switches the option off: removes the file. True if it is gone.
pub fn remove(path: &Path) -> bool {
    match std::fs::remove_file(path) {
        Ok(()) => true,
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
    }
}
