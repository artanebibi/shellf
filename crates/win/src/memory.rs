//! Memory for keys that is never written to the page file (spec Security: "Key pages are
//! pinned with `VirtualLock` so they are not written to the page file").

use crate::error::WinError;

/// A zero-initialised buffer in its own committed pages, pinned in RAM with `VirtualLock`.
///
/// On drop the bytes are wiped (zeroize), the pages unlocked and freed. Each buffer gets
/// its own allocation, so unlocking one never unlocks another's page. `Send + Sync`.
pub struct LockedBuf {
    _private: (),
}

impl LockedBuf {
    /// Allocates `len` bytes (rounded up to whole pages) and locks them in RAM.
    ///
    /// If Windows refuses the lock (working-set quota), the buffer is still returned and
    /// usable, and [`Self::is_locked`] reports `false` so the caller can log it.
    pub fn new(len: usize) -> Result<Self, WinError> {
        let _ = len;
        unimplemented!("win worker")
    }

    /// True if the pages are pinned in RAM.
    pub fn is_locked(&self) -> bool {
        unimplemented!("win worker")
    }

    /// The bytes (exactly `len` of them).
    pub fn as_slice(&self) -> &[u8] {
        unimplemented!("win worker")
    }

    /// The bytes, writable.
    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        unimplemented!("win worker")
    }
}

impl std::fmt::Debug for LockedBuf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LockedBuf([redacted])")
    }
}
