//! A plain Windows message box, for errors before the GPUI window exists (for example
//! "shellf is already running").

use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MessageBoxW};
use windows::core::HSTRING;

/// Shows a modal error message box (`MessageBoxW`) and waits for OK.
///
/// Blocks the calling thread until the person closes the box. A failure to show it is
/// ignored: there is nowhere else to report it.
pub fn show_error(title: &str, message: &str) {
    let title = HSTRING::from(title);
    let message = HSTRING::from(message);
    // SAFETY: both strings are NUL-terminated wide strings that outlive the call, there
    // is no owner window (`None`) and the style flags are documented values.
    let _ = unsafe {
        MessageBoxW(
            None,
            &message,
            &title,
            MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
        )
    };
}
