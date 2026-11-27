//! Memory for the 256-bit data key and other key material.
//!
//! On Windows the bytes live in a page pinned with `VirtualLock` (from `shellf-win`), so
//! they are never written to the page file, and are wiped before the page is freed. On other
//! systems (only used to run the tests on a Linux dev box) a zeroizing heap box is used.

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};

use zeroize::Zeroizing;

use crate::error::VaultError;

/// Length of every symmetric key in the vault (data key and key-wrapping keys).
pub(crate) const KEY_LEN: usize = 32;

/// Set once any key buffer could not be pinned in RAM.
static FALLBACK_USED: AtomicBool = AtomicBool::new(false);

/// True when every key buffer allocated so far sits in page-locked memory (shown in the
/// app's Diagnostics). False as soon as one had to fall back to ordinary memory, and always
/// false off Windows.
pub fn key_memory_pinned() -> bool {
    cfg!(windows) && !FALLBACK_USED.load(Ordering::Relaxed)
}

/// 32 bytes of key material. Wiped on drop; `Debug` never shows the bytes.
pub(crate) struct SecretKey(Storage);

enum Storage {
    /// Page-locked memory (Windows).
    #[cfg(windows)]
    Locked(shellf_win::memory::LockedBuf),
    /// Zeroizing heap memory: off Windows, or if Windows refused to allocate locked pages.
    Heap(Box<Zeroizing<[u8; KEY_LEN]>>),
}

impl SecretKey {
    /// A key of all zero bytes, to be filled in place (Argon2id output, unwrap, random).
    pub(crate) fn zeroed() -> Self {
        #[cfg(windows)]
        if let Ok(buf) = shellf_win::memory::LockedBuf::new(KEY_LEN)
            && buf.as_slice().len() == KEY_LEN
        {
            // Unlocked pages (working-set quota) are still private and wiped; only the
            // diagnostics flag records that they could reach the page file.
            if !buf.is_locked() {
                FALLBACK_USED.store(true, Ordering::Relaxed);
            }
            return Self(Storage::Locked(buf));
        }
        FALLBACK_USED.store(true, Ordering::Relaxed);
        Self(Storage::Heap(Box::new(Zeroizing::new([0u8; KEY_LEN]))))
    }

    /// A fresh random key from the OS random source.
    pub(crate) fn random() -> Result<Self, VaultError> {
        let mut key = Self::zeroed();
        crate::random::fill(key.as_mut_bytes())?;
        Ok(key)
    }

    /// The key bytes (exactly [`KEY_LEN`]).
    pub(crate) fn as_bytes(&self) -> &[u8] {
        match &self.0 {
            #[cfg(windows)]
            Storage::Locked(buf) => buf.as_slice(),
            Storage::Heap(bytes) => bytes.as_slice(),
        }
    }

    /// The key bytes, writable (exactly [`KEY_LEN`]).
    pub(crate) fn as_mut_bytes(&mut self) -> &mut [u8] {
        match &mut self.0 {
            #[cfg(windows)]
            Storage::Locked(buf) => buf.as_mut_slice(),
            Storage::Heap(bytes) => bytes.as_mut_slice(),
        }
    }
}

impl fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretKey([redacted])")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zeroed_and_random() {
        let zero = SecretKey::zeroed();
        assert_eq!(zero.as_bytes(), &[0u8; KEY_LEN]);
        let a = SecretKey::random().expect("random");
        let b = SecretKey::random().expect("random");
        assert_eq!(a.as_bytes().len(), KEY_LEN);
        assert_ne!(a.as_bytes(), b.as_bytes());
        assert_ne!(a.as_bytes(), zero.as_bytes());
    }

    #[test]
    fn writable_in_place() {
        let mut key = SecretKey::zeroed();
        key.as_mut_bytes()[0] = 7;
        assert_eq!(key.as_bytes()[0], 7);
    }

    #[test]
    #[cfg(not(windows))]
    fn never_pinned_off_windows() {
        let _key = SecretKey::zeroed();
        assert!(!key_memory_pinned(), "the heap box is never page-locked");
    }

    #[test]
    fn debug_is_redacted() {
        let mut key = SecretKey::zeroed();
        key.as_mut_bytes().fill(0xAB);
        let printed = format!("{key:?}");
        assert_eq!(printed, "SecretKey([redacted])");
    }
}
