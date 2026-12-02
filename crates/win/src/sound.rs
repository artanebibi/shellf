//! The system notification sound, for "beep when data arrives" in the network playground.

use windows::Win32::System::Diagnostics::Debug::MessageBeep;
use windows::Win32::UI::WindowsAndMessaging::MB_OK;

/// Plays the default system sound (asynchronously; Windows queues it). Errors are ignored:
/// a missing sound is not worth reporting.
pub fn beep() {
    // SAFETY: MessageBeep takes a plain flag value and touches no memory of ours.
    let _ = unsafe { MessageBeep(MB_OK) };
}
