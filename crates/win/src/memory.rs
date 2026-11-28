//! Memory for keys that is never written to the page file (spec Security: "Key pages are
//! pinned with `VirtualLock` so they are not written to the page file").

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::{E_OUTOFMEMORY, ERROR_NOT_ENOUGH_QUOTA, ERROR_WORKING_SET_QUOTA};
use windows::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree, VirtualLock,
    VirtualUnlock,
};
use windows::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetProcessWorkingSetSize, SetProcessWorkingSetSize,
};
use windows::core::HRESULT;
use zeroize::Zeroize;

use crate::error::WinError;

/// A zero-initialised buffer in its own committed pages, pinned in RAM with `VirtualLock`.
///
/// On drop the bytes are wiped (zeroize), the pages unlocked and freed. Each buffer gets
/// its own allocation, so unlocking one never unlocks another's page. `Send + Sync`.
///
/// A buffer of length 0 allocates nothing; it reports [`Self::is_locked`] as `true`
/// because it holds no bytes that could reach the page file.
pub struct LockedBuf {
    /// Start of the allocation (dangling and never dereferenced when `alloc_len == 0`).
    ptr: NonNull<u8>,
    /// Bytes the caller asked for; the slices expose exactly this many.
    len: usize,
    /// Bytes actually committed: `len` rounded up to whole pages (0 for an empty buffer).
    alloc_len: usize,
    /// Whether `VirtualLock` succeeded for the whole allocation.
    locked: bool,
}

// SAFETY: `LockedBuf` exclusively owns its private allocation, like a `Box<[u8]>`. No
// other value holds the pointer, and the Windows calls in `Drop` work from any thread.
unsafe impl Send for LockedBuf {}

// SAFETY: shared references only give out `&[u8]` (read-only); writing needs
// `&mut self`, so the usual borrow rules prevent data races, as for `Box<[u8]>`.
unsafe impl Sync for LockedBuf {}

/// The system page size, read once.
fn page_size() -> usize {
    static PAGE_SIZE: OnceLock<usize> = OnceLock::new();
    *PAGE_SIZE.get_or_init(|| {
        let mut info = SYSTEM_INFO::default();
        // SAFETY: `info` is a valid, writable SYSTEM_INFO; GetSystemInfo only fills it in.
        unsafe { GetSystemInfo(&mut info) };
        match usize::try_from(info.dwPageSize) {
            Ok(size) if size.is_power_of_two() => size,
            // Never seen in practice; 4 KiB is the x64 page size.
            _ => 4096,
        }
    })
}

/// `len` rounded up to whole pages, or `None` on overflow.
fn round_to_pages(len: usize, page: usize) -> Option<usize> {
    len.checked_next_multiple_of(page)
}

/// Held while the working-set quota is raised and the lock retried (see `LockedBuf::new`).
static QUOTA_LOCK: Mutex<()> = Mutex::new(());

/// Extra room asked for on top of a buffer when raising the quota, for the pages Windows
/// counts against the lock limit itself.
const QUOTA_HEADROOM: usize = 64 * 1024;

/// Lock attempts per buffer, each after raising the quota.
const LOCK_ATTEMPTS: usize = 3;

/// True for the errors `VirtualLock` gives when the working-set quota is too small.
fn is_quota_error(error: &windows::core::Error) -> bool {
    error.code() == HRESULT::from_win32(ERROR_WORKING_SET_QUOTA.0)
        || error.code() == HRESULT::from_win32(ERROR_NOT_ENOUGH_QUOTA.0)
}

/// Raises this process's working-set limits by `extra` bytes so `VirtualLock` can pin
/// more pages. Returns false if Windows refused.
fn grow_working_set(extra: usize) -> bool {
    // SAFETY: GetCurrentProcess has no preconditions; it returns a pseudo handle that
    // needs no closing.
    let process = unsafe { GetCurrentProcess() };
    let mut min = 0usize;
    let mut max = 0usize;
    // SAFETY: `process` is the valid pseudo handle of this process (full access), and
    // both out-pointers point to live, writable `usize`s.
    if unsafe { GetProcessWorkingSetSize(process, &mut min, &mut max) }.is_err() {
        return false;
    }
    let (Some(new_min), Some(new_max)) = (min.checked_add(extra), max.checked_add(extra)) else {
        return false;
    };
    // SAFETY: `process` is this process's pseudo handle, which has PROCESS_SET_QUOTA
    // access; `new_max >= new_min` because `max >= min` held before adding the same amount.
    unsafe { SetProcessWorkingSetSize(process, new_min, new_max) }.is_ok()
}

impl LockedBuf {
    /// Allocates `len` bytes (rounded up to whole pages) and locks them in RAM.
    ///
    /// If Windows refuses the lock (working-set quota), the buffer is still returned and
    /// usable, and [`Self::is_locked`] reports `false` so the caller can log it.
    ///
    /// On a quota failure the process's working-set limits are raised (by the buffer's
    /// size plus a little headroom) and the lock retried, up to three times, with every lock
    /// in the process serialised. The raise is never undone (it only lets the process keep
    /// more pages in RAM).
    pub fn new(len: usize) -> Result<Self, WinError> {
        if len == 0 {
            return Ok(Self {
                ptr: NonNull::dangling(),
                len: 0,
                alloc_len: 0,
                locked: true,
            });
        }
        let alloc_len = round_to_pages(len, page_size()).ok_or_else(|| WinError {
            context: "allocate locked memory (size too large)",
            source: windows::core::Error::from_hresult(E_OUTOFMEMORY),
        })?;

        // SAFETY: a fresh allocation at an address of the system's choosing (`None`);
        // the size is non-zero and the flags are a valid commit + reserve, read/write
        // request. A null return is handled below.
        let raw =
            unsafe { VirtualAlloc(None, alloc_len, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) };
        let Some(ptr) = NonNull::new(raw.cast::<u8>()) else {
            return Err(WinError {
                context: "allocate locked memory",
                source: windows::core::Error::from_win32(),
            });
        };

        let mut buf = Self {
            ptr,
            len,
            alloc_len,
            locked: false,
        };
        buf.locked = buf.lock_with_quota();
        Ok(buf)
    }

    /// Pins the pages, raising the working-set quota when it is too small. Every lock in the
    /// process runs under `QUOTA_LOCK`, so the room one thread adds cannot be used up by
    /// another thread's lock before the retry (a race seen on Windows CI). Locks are rare
    /// (a few key buffers per run), so serialising them costs nothing.
    fn lock_with_quota(&self) -> bool {
        let _guard = QUOTA_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        for _ in 0..LOCK_ATTEMPTS {
            match self.lock() {
                Ok(()) => return true,
                Err(e) if is_quota_error(&e) => {
                    if !grow_working_set(self.alloc_len + QUOTA_HEADROOM) {
                        return false;
                    }
                }
                Err(_) => return false,
            }
        }
        false
    }

    /// Pins the whole allocation in RAM.
    fn lock(&self) -> windows::core::Result<()> {
        // SAFETY: `ptr..ptr + alloc_len` is a committed region this value owns.
        unsafe {
            VirtualLock(
                self.ptr.as_ptr().cast::<c_void>().cast_const(),
                self.alloc_len,
            )
        }
    }

    /// True if the pages are pinned in RAM.
    pub fn is_locked(&self) -> bool {
        self.locked
    }

    /// The bytes (exactly `len` of them).
    pub fn as_slice(&self) -> &[u8] {
        // SAFETY: `ptr` points to `alloc_len >= len` committed, zero-initialised bytes
        // owned by `self` (or is dangling with `len == 0`, which is allowed), and the
        // returned borrow is tied to `&self`.
        unsafe { std::slice::from_raw_parts(self.ptr.as_ptr(), self.len) }
    }

    /// The bytes, writable.
    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        // SAFETY: as in `as_slice`; `&mut self` guarantees the borrow is unique.
        unsafe { std::slice::from_raw_parts_mut(self.ptr.as_ptr(), self.len) }
    }
}

impl Drop for LockedBuf {
    fn drop(&mut self) {
        if self.alloc_len == 0 {
            return;
        }
        {
            // SAFETY: the whole committed allocation (`alloc_len` bytes) is owned by
            // `self` and initialised (VirtualAlloc zero-fills); `&mut self` makes the
            // borrow unique.
            let all = unsafe { std::slice::from_raw_parts_mut(self.ptr.as_ptr(), self.alloc_len) };
            all.zeroize();
        }
        let base = self.ptr.as_ptr().cast::<c_void>();
        if self.locked {
            // SAFETY: the same region was locked in `new`; unlocking it touches only
            // pages of this allocation. A failure here is harmless: freeing the pages
            // below releases the lock anyway.
            let _ = unsafe { VirtualUnlock(base.cast_const(), self.alloc_len) };
        }
        // SAFETY: `base` is the address VirtualAlloc returned and it is freed exactly
        // once; MEM_RELEASE requires a size of 0. Nothing uses the pointer afterwards.
        let _ = unsafe { VirtualFree(base, 0, MEM_RELEASE) };
    }
}

impl std::fmt::Debug for LockedBuf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LockedBuf([redacted])")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_send_sync<T: Send + Sync>() {}

    #[test]
    fn is_send_and_sync() {
        assert_send_sync::<LockedBuf>();
    }

    #[test]
    fn rounding() {
        assert_eq!(round_to_pages(1, 4096), Some(4096));
        assert_eq!(round_to_pages(4096, 4096), Some(4096));
        assert_eq!(round_to_pages(4097, 4096), Some(8192));
        assert_eq!(round_to_pages(10000, 4096), Some(12288));
        assert_eq!(round_to_pages(usize::MAX, 4096), None);
    }

    #[test]
    fn page_size_is_sane() {
        let page = page_size();
        assert!(page.is_power_of_two());
        assert!(page >= 4096);
    }

    #[test]
    fn sizes_write_read_and_drop() {
        for len in [0usize, 1, 4096, 10000] {
            let mut buf = LockedBuf::new(len).expect("allocate");
            assert_eq!(buf.as_slice().len(), len);
            assert!(buf.as_slice().iter().all(|&b| b == 0), "starts zeroed");
            for (i, b) in buf.as_mut_slice().iter_mut().enumerate() {
                *b = (i % 251) as u8 + 1;
            }
            assert!(
                buf.as_slice()
                    .iter()
                    .enumerate()
                    .all(|(i, &b)| b == (i % 251) as u8 + 1)
            );
            // A few small buffers fit in the default working-set quota.
            assert!(buf.is_locked(), "len {len} should be locked");
            drop(buf);
        }
    }

    #[test]
    fn many_buffers_stay_usable() {
        // Far beyond the default minimum working set; the quota may be raised, and any
        // buffer that still cannot be locked must remain usable.
        let mut bufs: Vec<LockedBuf> = (0..64)
            .map(|_| LockedBuf::new(64 * 1024).expect("allocate"))
            .collect();
        for buf in &mut bufs {
            buf.as_mut_slice()[0] = 0xAA;
            assert_eq!(buf.as_slice()[0], 0xAA);
        }
    }

    #[test]
    fn concurrent_allocations_all_lock() {
        // First check that this machine lets the process raise its quota at all: one buffer
        // bigger than the default minimum working set. If not, the race cannot be tested here.
        let probe = LockedBuf::new(256 * 1024).expect("allocate");
        if !probe.is_locked() {
            eprintln!("SKIPPED: this machine does not let the process raise its lock quota");
            return;
        }
        drop(probe);
        // Together these exceed what the probe added, so several threads hit the quota path
        // at once; serialising every lock must not lose any increase.
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(32));
        let handles: Vec<_> = (0..32)
            .map(|_| {
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    let buf = LockedBuf::new(64 * 1024).expect("allocate");
                    let locked = buf.is_locked();
                    // Keep every buffer alive until all threads have allocated.
                    barrier.wait();
                    locked
                })
            })
            .collect();
        for handle in handles {
            assert!(handle.join().expect("thread"), "a buffer stayed unlocked");
        }
    }

    #[test]
    fn usable_across_threads() {
        let mut buf = LockedBuf::new(32).expect("allocate");
        buf.as_mut_slice()[31] = 7;
        let handle = std::thread::spawn(move || buf.as_slice()[31]);
        assert_eq!(handle.join().expect("thread"), 7);
    }

    #[test]
    fn debug_is_redacted() {
        let mut buf = LockedBuf::new(4).expect("allocate");
        buf.as_mut_slice().copy_from_slice(b"pass");
        assert_eq!(format!("{buf:?}"), "LockedBuf([redacted])");
    }
}
