//! Local wall-clock time, for "offline since 14:02" (spec F14).

use std::time::SystemTime;

use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

/// 100-ns intervals between 1601-01-01 (FILETIME's start) and 1970-01-01.
const UNIX_EPOCH_AS_FILETIME: u64 = 116_444_736_000_000_000;

/// The hour and minute of `time` in the user's time zone, or `None` if Windows cannot
/// convert it.
pub fn local_hour_minute(time: SystemTime) -> Option<(u16, u16)> {
    local_time(time).map(|(h, m, _, _)| (h, m))
}

/// Hour, minute, second and millisecond of `time` in the user's time zone (the network
/// playground's log), or `None` if Windows cannot convert it.
pub fn local_time(time: SystemTime) -> Option<(u16, u16, u16, u16)> {
    let since_unix = time.duration_since(SystemTime::UNIX_EPOCH).ok()?;
    let ticks =
        UNIX_EPOCH_AS_FILETIME.checked_add(u64::try_from(since_unix.as_nanos() / 100).ok()?)?;
    let file_time = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    // SAFETY: both pointers refer to valid, live structs for the duration of the call.
    unsafe { FileTimeToSystemTime(&file_time, &mut utc) }.ok()?;
    let mut local = SYSTEMTIME::default();
    // SAFETY: `None` means the current time zone; both pointers are valid structs.
    unsafe { SystemTimeToTzSpecificLocalTime(None, &utc, &mut local) }.ok()?;
    Some((
        local.wHour,
        local.wMinute,
        local.wSecond,
        local.wMilliseconds,
    ))
}
