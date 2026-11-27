//! Numbers for the performance targets (spec "Performance targets"): when the process
//! started, its memory use and its GPU memory use, so the app can show and log them.

use std::time::{Duration, SystemTime};

use windows::Win32::Foundation::{E_UNEXPECTED, FILETIME};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_NOT_FOUND,
    DXGI_MEMORY_SEGMENT_GROUP, DXGI_MEMORY_SEGMENT_GROUP_LOCAL,
    DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO, IDXGIAdapter3,
    IDXGIFactory1,
};
use windows::Win32::System::ProcessStatus::{
    K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
use windows::core::Interface;

use crate::error::WinError;

/// FILETIME ticks (100 ns) from 1601-01-01 to 1970-01-01.
const FILETIME_UNIX_EPOCH: u64 = 116_444_736_000_000_000;

/// Converts a FILETIME value (100 ns ticks since 1601-01-01 UTC) to a `SystemTime`.
fn filetime_to_system_time(ticks: u64) -> Option<SystemTime> {
    let to_duration = |t: u64| Duration::new(t / 10_000_000, ((t % 10_000_000) * 100) as u32);
    if ticks >= FILETIME_UNIX_EPOCH {
        SystemTime::UNIX_EPOCH.checked_add(to_duration(ticks - FILETIME_UNIX_EPOCH))
    } else {
        SystemTime::UNIX_EPOCH.checked_sub(to_duration(FILETIME_UNIX_EPOCH - ticks))
    }
}

fn filetime_ticks(ft: FILETIME) -> u64 {
    (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
}

/// When this process was created (`GetProcessTimes`), for measuring cold start.
pub fn process_start_time() -> Result<SystemTime, WinError> {
    let context = "read the process start time";
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: GetCurrentProcess has no preconditions; the pseudo handle needs no closing.
    let process = unsafe { GetCurrentProcess() };
    // SAFETY: `process` is this process's pseudo handle (full access) and all four
    // out-pointers point to live, writable FILETIMEs.
    unsafe { GetProcessTimes(process, &mut creation, &mut exit, &mut kernel, &mut user) }
        .map_err(|source| WinError { context, source })?;
    filetime_to_system_time(filetime_ticks(creation)).ok_or_else(|| WinError {
        context,
        source: windows::core::Error::from_hresult(E_UNEXPECTED),
    })
}

/// Memory used by this process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryUsage {
    /// Physical memory in use (Task Manager "Memory (active private working set)" is close).
    pub working_set_bytes: u64,
    /// Private memory committed by the process.
    pub private_bytes: u64,
}

/// Memory use of this process (`GetProcessMemoryInfo`).
pub fn process_memory() -> Result<MemoryUsage, WinError> {
    let mut counters = PROCESS_MEMORY_COUNTERS_EX {
        cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        ..Default::default()
    };
    // SAFETY: GetCurrentProcess has no preconditions; the pseudo handle needs no closing.
    let process = unsafe { GetCurrentProcess() };
    // SAFETY: the API accepts a PROCESS_MEMORY_COUNTERS_EX in place of the plain struct
    // (it starts with the same fields) when `cb` gives its full size, which it does; the
    // pointer is to a live, writable value of that size.
    let ok = unsafe {
        K32GetProcessMemoryInfo(
            process,
            (&raw mut counters).cast::<PROCESS_MEMORY_COUNTERS>(),
            counters.cb,
        )
    };
    ok.ok().map_err(|source| WinError {
        context: "read the process memory use",
        source,
    })?;
    Ok(MemoryUsage {
        working_set_bytes: counters.WorkingSetSize as u64,
        private_bytes: counters.PrivateUsage as u64,
    })
}

/// GPU memory used by this process, summed over hardware adapters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GpuMemoryUsage {
    /// Task Manager's "Dedicated GPU memory" (DXGI local segment group).
    pub dedicated_bytes: u64,
    /// Task Manager's "Shared GPU memory" (DXGI non-local segment group).
    pub shared_bytes: u64,
}

/// This process's current usage in one segment group of one adapter (node 0).
fn segment_usage(
    adapter: &IDXGIAdapter3,
    group: DXGI_MEMORY_SEGMENT_GROUP,
) -> windows::core::Result<u64> {
    let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
    // SAFETY: `adapter` is a live COM interface, node 0 always exists, `group` is one of
    // the two defined values and `info` is a live, writable struct.
    unsafe { adapter.QueryVideoMemoryInfo(0, group, &mut info) }?;
    Ok(info.CurrentUsage)
}

/// GPU memory use of this process (`IDXGIAdapter3::QueryVideoMemoryInfo`).
///
/// Software adapters (such as the Microsoft Basic Render Driver) and adapters without
/// `IDXGIAdapter3` are skipped. If no adapter can be queried, this returns an error.
pub fn gpu_memory() -> Result<GpuMemoryUsage, WinError> {
    let context = "read the GPU memory use";
    // SAFETY: CreateDXGIFactory1 has no preconditions; it returns an owned interface.
    let factory: IDXGIFactory1 =
        unsafe { CreateDXGIFactory1() }.map_err(|source| WinError { context, source })?;

    let mut total = GpuMemoryUsage {
        dedicated_bytes: 0,
        shared_bytes: 0,
    };
    let mut queried = 0usize;
    for index in 0u32.. {
        // SAFETY: `factory` is a live COM interface; any index is allowed, and the end of
        // the list is reported as DXGI_ERROR_NOT_FOUND.
        let adapter = match unsafe { factory.EnumAdapters1(index) } {
            Ok(adapter) => adapter,
            Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
            Err(source) => return Err(WinError { context, source }),
        };
        // SAFETY: `adapter` is a live COM interface returned just above.
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        if desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0 {
            continue;
        }
        let Ok(adapter3) = adapter.cast::<IDXGIAdapter3>() else {
            continue;
        };
        let (Ok(local), Ok(non_local)) = (
            segment_usage(&adapter3, DXGI_MEMORY_SEGMENT_GROUP_LOCAL),
            segment_usage(&adapter3, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL),
        ) else {
            continue;
        };
        total.dedicated_bytes = total.dedicated_bytes.saturating_add(local);
        total.shared_bytes = total.shared_bytes.saturating_add(non_local);
        queried += 1;
    }

    if queried == 0 {
        return Err(WinError {
            context,
            source: windows::core::Error::new(
                DXGI_ERROR_NOT_FOUND,
                "no hardware GPU adapter could be queried",
            ),
        });
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filetime_conversion() {
        assert_eq!(
            filetime_to_system_time(FILETIME_UNIX_EPOCH),
            Some(SystemTime::UNIX_EPOCH)
        );
        // 2000-01-01T00:00:00Z is 946_684_800 s after the Unix epoch.
        assert_eq!(
            filetime_to_system_time(125_911_584_000_000_000),
            Some(SystemTime::UNIX_EPOCH + Duration::from_secs(946_684_800))
        );
        // One tick is 100 ns.
        assert_eq!(
            filetime_to_system_time(FILETIME_UNIX_EPOCH + 1),
            Some(SystemTime::UNIX_EPOCH + Duration::from_nanos(100))
        );
        // 1969-12-31T23:59:59Z.
        assert_eq!(
            filetime_to_system_time(FILETIME_UNIX_EPOCH - 10_000_000),
            Some(SystemTime::UNIX_EPOCH - Duration::from_secs(1))
        );
    }

    #[test]
    fn filetime_halves_combine() {
        let ft = FILETIME {
            dwLowDateTime: 0x8000_0001,
            dwHighDateTime: 0x01D0_0000,
        };
        assert_eq!(filetime_ticks(ft), 0x01D0_0000_8000_0001);
    }

    #[test]
    fn start_time_is_recent_past() {
        let start = process_start_time().expect("start time");
        let age = SystemTime::now()
            .duration_since(start)
            .expect("start time is in the past");
        assert!(age < Duration::from_secs(3600), "{age:?}");
    }

    #[test]
    fn memory_is_nonzero() {
        let mem = process_memory().expect("memory");
        assert!(mem.working_set_bytes > 0);
        assert!(mem.private_bytes > 0);
    }

    #[test]
    fn gpu_memory_ok_or_clean_error() {
        match gpu_memory() {
            Ok(usage) => {
                // Only check it does not look like garbage (under 1 TiB each).
                assert!(usage.dedicated_bytes < 1 << 40);
                assert!(usage.shared_bytes < 1 << 40);
            }
            Err(e) => assert!(!e.to_string().is_empty()),
        }
    }
}
