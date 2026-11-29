//! Windows DPAPI for the current Windows account (`CryptProtectData` /
//! `CryptUnprotectData`), for the opt-in password-free unlock of decision 144: the vault key
//! is stored protected so only the same Windows user on the same PC can unprotect it.

use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows::core::PCWSTR;
use zeroize::{Zeroize, Zeroizing};

use crate::WinError;

/// Protects `data` for the current Windows user. `entropy` is an extra, app-chosen value
/// that must be passed again to [`unprotect`] (it stops other programs running as the same
/// user from unprotecting the blob with a plain call). Never shows a prompt.
pub fn protect(data: &[u8], entropy: &[u8]) -> Result<Vec<u8>, WinError> {
    let input = blob_in(data)?;
    let entropy = blob_in(entropy)?;
    let mut out = OutBlob::new(false);
    // SAFETY: `input` and `entropy` point at live slices of the stated lengths that the API
    // only reads; `out.blob` is a valid out-parameter that receives a LocalAlloc buffer,
    // which `OutBlob` frees exactly once.
    unsafe {
        CryptProtectData(
            &input,
            PCWSTR::null(),
            Some(&entropy),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out.blob,
        )
    }
    .map_err(|source| WinError {
        context: "protect data for this Windows account",
        source,
    })?;
    Ok(out.as_slice().to_vec())
}

/// Reverses [`protect`] for the same Windows user and the same `entropy`. The result is
/// wiped when dropped; the Windows-owned copy is wiped before it is freed.
pub fn unprotect(blob: &[u8], entropy: &[u8]) -> Result<Zeroizing<Vec<u8>>, WinError> {
    let input = blob_in(blob)?;
    let entropy = blob_in(entropy)?;
    let mut out = OutBlob::new(true);
    // SAFETY: as in `protect`: inputs are live read-only slices of the stated lengths, the
    // description out-parameter is not requested, and `out` frees the returned buffer once.
    unsafe {
        CryptUnprotectData(
            &input,
            None,
            Some(&entropy),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out.blob,
        )
    }
    .map_err(|source| WinError {
        context: "unprotect data for this Windows account",
        source,
    })?;
    Ok(Zeroizing::new(out.as_slice().to_vec()))
}

/// A read-only input blob over `data`.
fn blob_in(data: &[u8]) -> Result<CRYPT_INTEGER_BLOB, WinError> {
    let len = u32::try_from(data.len()).map_err(|_| WinError {
        context: "data too large for DPAPI",
        source: windows::core::Error::from_hresult(windows::Win32::Foundation::E_INVALIDARG),
    })?;
    Ok(CRYPT_INTEGER_BLOB {
        cbData: len,
        // The API takes `*mut` but never writes through an input blob.
        pbData: data.as_ptr().cast_mut(),
    })
}

/// An output blob that DPAPI allocates with `LocalAlloc`; freed (and wiped if `secret`) on
/// drop.
struct OutBlob {
    blob: CRYPT_INTEGER_BLOB,
    secret: bool,
}

impl OutBlob {
    fn new(secret: bool) -> Self {
        Self {
            blob: CRYPT_INTEGER_BLOB::default(),
            secret,
        }
    }

    fn as_slice(&self) -> &[u8] {
        if self.blob.pbData.is_null() {
            return &[];
        }
        // SAFETY: after a successful call `pbData` points at a buffer of `cbData` bytes that
        // stays alive and unchanged until `drop` frees it.
        unsafe { std::slice::from_raw_parts(self.blob.pbData, self.blob.cbData as usize) }
    }
}

impl Drop for OutBlob {
    fn drop(&mut self) {
        if self.blob.pbData.is_null() {
            return;
        }
        if self.secret {
            // SAFETY: we own the buffer of `cbData` bytes until it is freed below, and no
            // other reference to it is alive.
            let bytes = unsafe {
                std::slice::from_raw_parts_mut(self.blob.pbData, self.blob.cbData as usize)
            };
            bytes.zeroize();
        }
        // SAFETY: the buffer came from LocalAlloc inside DPAPI and is freed exactly once.
        let _ = unsafe { LocalFree(Some(HLOCAL(self.blob.pbData.cast()))) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_wrong_entropy_fails() {
        let blob = protect(b"vault key bytes", b"shellf-test").unwrap();
        assert_ne!(blob.as_slice(), b"vault key bytes");
        assert_eq!(
            unprotect(&blob, b"shellf-test").unwrap().as_slice(),
            b"vault key bytes"
        );
        assert!(unprotect(&blob, b"other").is_err());
        assert!(unprotect(b"not a blob", b"shellf-test").is_err());
    }
}
