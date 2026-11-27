//! How long the user has been away (for auto-lock, spec F9).

use std::time::Duration;

use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};

/// Time since the last keyboard or mouse input anywhere in this Windows session
/// (`GetLastInputInfo`). Handles the 49.7-day tick-count wrap. Cheap; fine to call from a
/// timer every few seconds.
///
/// If Windows cannot report the last input time, this returns [`Duration::ZERO`], so a
/// failure never causes a false auto-lock (the lock on Windows lock and sleep still works).
pub fn idle_time() -> Duration {
    let mut info = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: `info` is a valid LASTINPUTINFO with `cbSize` set, as the API requires;
    // the call only writes `dwTime`.
    let ok = unsafe { GetLastInputInfo(&mut info) };
    if !ok.as_bool() {
        return Duration::ZERO;
    }
    // Read the clock after the last-input time, so `now` is never older than it.
    // SAFETY: GetTickCount has no preconditions.
    let now = unsafe { GetTickCount() };
    Duration::from_millis(u64::from(elapsed_ms(now, info.dwTime)))
}

/// Milliseconds from `last` to `now` on the 32-bit tick counter, which wraps every
/// 2^32 ms (about 49.7 days).
fn elapsed_ms(now: u32, last: u32) -> u32 {
    now.wrapping_sub(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elapsed_without_wrap() {
        assert_eq!(elapsed_ms(10_000, 4_000), 6_000);
        assert_eq!(elapsed_ms(5, 5), 0);
    }

    #[test]
    fn elapsed_across_wrap() {
        assert_eq!(elapsed_ms(100, u32::MAX - 99), 200);
        assert_eq!(elapsed_ms(0, u32::MAX), 1);
    }

    #[test]
    fn idle_time_is_bounded() {
        // CI machines may have had no input for days, so only check the type's bound:
        // the tick counter cannot express more than about 49.7 days.
        let idle = idle_time();
        assert!(idle <= Duration::from_millis(u64::from(u32::MAX)));
    }
}
