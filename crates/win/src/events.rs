//! Windows lock, session disconnect and sleep notifications (spec F9: "Auto-lock: ... on
//! Windows lock and on sleep").

use crate::error::WinError;

/// Something happened to the Windows session or the power state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemEvent {
    /// The Windows session was locked (Win+L, screen saver lock, ...).
    SessionLocked,
    /// The Windows session was unlocked.
    SessionUnlocked,
    /// The session was disconnected (remote desktop or fast user switching).
    SessionDisconnected,
    /// The PC is about to sleep or hibernate.
    Suspending,
    /// The PC woke up.
    Resumed,
}

/// Listens for [`SystemEvent`]s on its own thread, with a hidden window that receives
/// `WM_WTSSESSION_CHANGE` (via `WTSRegisterSessionNotification`) and `WM_POWERBROADCAST`.
/// Dropping it unregisters, closes the window and joins the thread.
pub struct SystemEventListener {
    _private: (),
}

impl SystemEventListener {
    /// Starts listening. `on_event` runs on the listener thread, so it must be quick:
    /// forward the event through a channel and return.
    pub fn start(on_event: impl Fn(SystemEvent) + Send + 'static) -> Result<Self, WinError> {
        let _ = on_event;
        unimplemented!("win worker")
    }
}
