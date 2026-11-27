//! Windows lock, session disconnect and sleep notifications (spec F9: "Auto-lock: ... on
//! Windows lock and on sleep").

use std::cell::RefCell;
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc;
use std::thread::JoinHandle;

use windows::Win32::Foundation::{
    E_INVALIDARG, E_UNEXPECTED, ERROR_CLASS_ALREADY_EXISTS, HANDLE, HINSTANCE, HWND, LPARAM,
    LRESULT, WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{
    HPOWERNOTIFY, RegisterSuspendResumeNotification, UnregisterSuspendResumeNotification,
};
use windows::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DEVICE_NOTIFY_WINDOW_HANDLE, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetMessageW, MSG, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND, PostMessageW,
    PostQuitMessage, PostThreadMessageW, RegisterClassExW, WM_CLOSE, WM_POWERBROADCAST, WM_QUIT,
    WM_WTSSESSION_CHANGE, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_OVERLAPPED, WTS_CONSOLE_DISCONNECT,
    WTS_REMOTE_DISCONNECT, WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
};
use windows::core::{HRESULT, PCWSTR, w};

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

/// Window class of the hidden listener window (one per process, never unregistered).
const CLASS_NAME: PCWSTR = w!("shellf.SystemEvents");

/// Listens for [`SystemEvent`]s on its own thread, with a hidden window that receives
/// `WM_WTSSESSION_CHANGE` (via `WTSRegisterSessionNotification`) and `WM_POWERBROADCAST`.
/// Dropping it unregisters, closes the window and joins the thread.
///
/// The window is a hidden top-level window, not a message-only window: message-only
/// windows do not receive broadcasts such as `WM_POWERBROADCAST`.
pub struct SystemEventListener {
    /// The hidden window's HWND as an integer (HWND is not `Send`).
    hwnd: isize,
    /// The listener thread's Windows thread id, for a fallback `WM_QUIT`.
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

/// What the listener thread keeps while its window exists.
struct ListenerState {
    on_event: Box<dyn Fn(SystemEvent)>,
    power: HPOWERNOTIFY,
}

thread_local! {
    /// Set only on a listener thread, between setup and teardown.
    static STATE: RefCell<Option<ListenerState>> = const { RefCell::new(None) };
}

/// Maps a `WM_WTSSESSION_CHANGE` reason code to an event.
fn session_event(reason: u32) -> Option<SystemEvent> {
    match reason {
        WTS_SESSION_LOCK => Some(SystemEvent::SessionLocked),
        WTS_SESSION_UNLOCK => Some(SystemEvent::SessionUnlocked),
        WTS_CONSOLE_DISCONNECT | WTS_REMOTE_DISCONNECT => Some(SystemEvent::SessionDisconnected),
        _ => None,
    }
}

/// Maps a `WM_POWERBROADCAST` code to an event.
fn power_event(code: u32) -> Option<SystemEvent> {
    match code {
        PBT_APMSUSPEND => Some(SystemEvent::Suspending),
        PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => Some(SystemEvent::Resumed),
        _ => None,
    }
}

/// Runs the callback; a panic in it is caught so it never unwinds into Windows.
fn deliver(event: SystemEvent) {
    STATE.with(|state| {
        if let Ok(state) = state.try_borrow()
            && let Some(state) = state.as_ref()
        {
            let _ = catch_unwind(AssertUnwindSafe(|| (state.on_event)(event)));
        }
    });
}

/// Unregisters both notifications and destroys the window, once. Safe to call again.
fn teardown(hwnd: HWND) {
    let Some(state) = STATE.with(|s| s.borrow_mut().take()) else {
        return;
    };
    // SAFETY: `hwnd` is the listener window, registered in `setup` on this thread.
    let _ = unsafe { WTSUnRegisterSessionNotification(hwnd) };
    // SAFETY: `state.power` is the handle RegisterSuspendResumeNotification returned in
    // `setup`; `take()` above guarantees it is unregistered only once.
    let _ = unsafe { UnregisterSuspendResumeNotification(state.power) };
    // SAFETY: the window was created on this thread, which is the only thread allowed to
    // destroy it; after `take()` nothing refers to it any more.
    let _ = unsafe { DestroyWindow(hwnd) };
    drop(state);
}

/// The window procedure. It is a safe function, so no unsafe precondition can leak from
/// Windows into Rust; panics are caught in [`deliver`].
extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_WTSSESSION_CHANGE => {
            if let Some(event) = u32::try_from(wparam.0).ok().and_then(session_event) {
                deliver(event);
            }
            LRESULT(0)
        }
        WM_POWERBROADCAST => {
            if let Some(event) = u32::try_from(wparam.0).ok().and_then(power_event) {
                deliver(event);
            }
            // TRUE: we do not object to the power change.
            LRESULT(1)
        }
        WM_CLOSE => {
            teardown(hwnd);
            // SAFETY: called on the thread whose message loop must end; no preconditions.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        // SAFETY: the standard default handling, called with the exact arguments Windows
        // passed to this window procedure.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn win_err(context: &'static str) -> impl FnOnce(windows::core::Error) -> WinError {
    move |source| WinError { context, source }
}

/// Registers the window class (once per process; a repeat registration is fine).
fn register_class(instance: HINSTANCE) -> Result<(), WinError> {
    let class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(wndproc),
        hInstance: instance,
        lpszClassName: CLASS_NAME,
        ..Default::default()
    };
    // SAFETY: `class` is fully initialised with `cbSize` set; the class name is a static
    // string and the window procedure a function that lives for the whole program.
    let atom = unsafe { RegisterClassExW(&class) };
    if atom != 0 {
        return Ok(());
    }
    let error = windows::core::Error::from_win32();
    if error.code() == HRESULT::from_win32(ERROR_CLASS_ALREADY_EXISTS.0) {
        // Another listener in this process registered it first, with the same procedure.
        return Ok(());
    }
    Err(win_err("register the system event window class")(error))
}

/// Creates the hidden window and registers for notifications, on the listener thread.
fn setup(on_event: Box<dyn Fn(SystemEvent)>) -> Result<HWND, WinError> {
    // SAFETY: a null name asks for this executable's module handle, which needs no
    // freeing and lives as long as the process.
    let module = unsafe { GetModuleHandleW(PCWSTR::null()) }
        .map_err(win_err("find the program's module handle"))?;
    let instance = HINSTANCE::from(module);
    register_class(instance)?;

    // SAFETY: the class is registered above; the name strings are static; no parent, menu
    // or creation data. The window is never shown (no WS_VISIBLE, never ShowWindow), and
    // WS_EX_TOOLWINDOW keeps it out of the taskbar and Alt+Tab even if it were.
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            CLASS_NAME,
            w!("shellf system events"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )
    }
    .map_err(win_err("create the system event window"))?;

    // SAFETY: `hwnd` is a live window created on this thread just above.
    let session = unsafe { WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) };
    if let Err(source) = session {
        // SAFETY: the window was created on this thread and nothing else refers to it.
        let _ = unsafe { DestroyWindow(hwnd) };
        return Err(win_err("register for Windows lock notifications")(source));
    }

    // SAFETY: `hwnd` is a live window owned by this thread; with
    // DEVICE_NOTIFY_WINDOW_HANDLE the API expects the window handle as the recipient.
    let power =
        unsafe { RegisterSuspendResumeNotification(HANDLE(hwnd.0), DEVICE_NOTIFY_WINDOW_HANDLE) };
    let power = match power {
        Ok(power) => power,
        Err(source) => {
            // SAFETY: the session registration above succeeded for this window.
            let _ = unsafe { WTSUnRegisterSessionNotification(hwnd) };
            // SAFETY: the window was created on this thread and nothing else refers to it.
            let _ = unsafe { DestroyWindow(hwnd) };
            return Err(win_err("register for sleep notifications")(source));
        }
    };

    STATE.with(|s| *s.borrow_mut() = Some(ListenerState { on_event, power }));
    Ok(hwnd)
}

/// The listener thread: set up, report the outcome, then pump messages until WM_QUIT.
fn run(
    on_event: Box<dyn Fn(SystemEvent)>,
    ready: mpsc::SyncSender<Result<(isize, u32), WinError>>,
) {
    let hwnd = match setup(on_event) {
        Ok(hwnd) => hwnd,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    // SAFETY: GetCurrentThreadId has no preconditions.
    let thread_id = unsafe { GetCurrentThreadId() };
    if ready.send(Ok((hwnd.0 as isize, thread_id))).is_err() {
        teardown(hwnd);
        return;
    }
    drop(ready);

    let mut msg = MSG::default();
    loop {
        // SAFETY: `msg` is a live, writable MSG; `None` reads every message of this thread.
        let got = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        // 0 means WM_QUIT, -1 an error; either way the loop ends.
        if got.0 <= 0 {
            break;
        }
        // SAFETY: `msg` was just filled in by GetMessageW on this thread.
        unsafe { DispatchMessageW(&msg) };
    }
    // If the loop ended without WM_CLOSE (fallback WM_QUIT or an error), clean up here.
    teardown(hwnd);
}

impl SystemEventListener {
    /// Starts listening. `on_event` runs on the listener thread, so it must be quick:
    /// forward the event through a channel and return.
    ///
    /// Setup errors (window creation, notification registration) are returned here.
    /// A panic in `on_event` is caught and that event is dropped.
    pub fn start(on_event: impl Fn(SystemEvent) + Send + 'static) -> Result<Self, WinError> {
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let thread = std::thread::Builder::new()
            .name("shellf-system-events".into())
            .spawn(move || run(Box::new(on_event), ready_tx))
            .map_err(|_| WinError {
                context: "start the system event thread",
                source: windows::core::Error::from_hresult(E_UNEXPECTED),
            })?;
        let outcome = ready_rx.recv().unwrap_or_else(|_| {
            Err(WinError {
                context: "start the system event thread (it stopped early)",
                source: windows::core::Error::from_hresult(E_UNEXPECTED),
            })
        });
        match outcome {
            Ok((hwnd, thread_id)) => Ok(Self {
                hwnd,
                thread_id,
                thread: Some(thread),
            }),
            Err(e) => {
                let _ = thread.join();
                Err(e)
            }
        }
    }

    fn hwnd(&self) -> HWND {
        HWND(self.hwnd as *mut c_void)
    }

    /// Test hook: posts a fake `WM_WTSSESSION_CHANGE` or `WM_POWERBROADCAST` with the
    /// given `wparam` to the listener window, as Windows would. Other messages are
    /// refused with `E_INVALIDARG`. Not part of the stable API.
    #[doc(hidden)]
    pub fn post_test_message(&self, message: u32, wparam: usize) -> Result<(), WinError> {
        let context = "post a test message to the system event window";
        if message != WM_WTSSESSION_CHANGE && message != WM_POWERBROADCAST {
            return Err(WinError {
                context,
                source: windows::core::Error::from_hresult(E_INVALIDARG),
            });
        }
        // SAFETY: the window lives until `Drop` runs, which needs `&mut self`, so it is
        // alive during this call; posting to another thread's window is allowed.
        unsafe { PostMessageW(Some(self.hwnd()), message, WPARAM(wparam), LPARAM(0)) }
            .map_err(win_err(context))
    }
}

impl Drop for SystemEventListener {
    fn drop(&mut self) {
        // SAFETY: the window is alive until the listener thread handles this WM_CLOSE;
        // posting to a window of another thread is allowed.
        let closed = unsafe { PostMessageW(Some(self.hwnd()), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        let stopping = closed.is_ok() || {
            // Fallback: end the loop directly; the thread then cleans up after it.
            // SAFETY: `thread_id` is the listener thread, which has a message queue
            // (it created a window); the call has no other preconditions.
            unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) }.is_ok()
        };
        if let Some(thread) = self.thread.take()
            && stopping
        {
            let _ = thread.join();
        }
        // If neither message could be posted the thread is left running rather than
        // hanging the caller; it holds no Rust borrows of `self`.
    }
}

impl std::fmt::Debug for SystemEventListener {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SystemEventListener")
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::RecvTimeoutError;
    use std::time::Duration;

    use super::*;

    const WAIT: Duration = Duration::from_secs(10);

    #[test]
    fn maps_codes() {
        assert_eq!(
            session_event(WTS_SESSION_LOCK),
            Some(SystemEvent::SessionLocked)
        );
        assert_eq!(
            session_event(WTS_SESSION_UNLOCK),
            Some(SystemEvent::SessionUnlocked)
        );
        assert_eq!(
            session_event(WTS_CONSOLE_DISCONNECT),
            Some(SystemEvent::SessionDisconnected)
        );
        assert_eq!(
            session_event(WTS_REMOTE_DISCONNECT),
            Some(SystemEvent::SessionDisconnected)
        );
        assert_eq!(session_event(1), None); // WTS_CONSOLE_CONNECT
        assert_eq!(power_event(PBT_APMSUSPEND), Some(SystemEvent::Suspending));
        assert_eq!(
            power_event(PBT_APMRESUMEAUTOMATIC),
            Some(SystemEvent::Resumed)
        );
        assert_eq!(
            power_event(PBT_APMRESUMESUSPEND),
            Some(SystemEvent::Resumed)
        );
        assert_eq!(power_event(10), None); // PBT_APMPOWERSTATUSCHANGE
    }

    #[test]
    fn starts_and_stops() {
        let listener = SystemEventListener::start(|_| {}).expect("start");
        drop(listener);
        // A second one in the same process reuses the window class.
        let again = SystemEventListener::start(|_| {}).expect("start again");
        drop(again);
    }

    #[test]
    fn delivers_injected_events() {
        let (tx, rx) = mpsc::channel();
        let listener = SystemEventListener::start(move |event| {
            let _ = tx.send(event);
        })
        .expect("start");

        listener
            .post_test_message(WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK as usize)
            .expect("post lock");
        assert_eq!(rx.recv_timeout(WAIT), Ok(SystemEvent::SessionLocked));

        listener
            .post_test_message(WM_POWERBROADCAST, PBT_APMSUSPEND as usize)
            .expect("post suspend");
        assert_eq!(rx.recv_timeout(WAIT), Ok(SystemEvent::Suspending));

        // An unrelated code produces no event.
        listener
            .post_test_message(WM_POWERBROADCAST, 10)
            .expect("post other");
        assert_eq!(
            rx.recv_timeout(Duration::from_millis(300)),
            Err(RecvTimeoutError::Timeout)
        );

        drop(listener);
        // The callback (and with it `tx`) is dropped when the listener stops.
        assert_eq!(rx.recv_timeout(WAIT), Err(RecvTimeoutError::Disconnected));
    }

    #[test]
    fn refuses_other_test_messages() {
        let listener = SystemEventListener::start(|_| {}).expect("start");
        assert!(listener.post_test_message(WM_CLOSE, 0).is_err());
    }

    #[test]
    fn survives_a_panicking_callback() {
        let (tx, rx) = mpsc::channel();
        let listener = SystemEventListener::start(move |event| {
            if event == SystemEvent::SessionLocked {
                panic!("test panic in callback");
            }
            let _ = tx.send(event);
        })
        .expect("start");
        listener
            .post_test_message(WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK as usize)
            .expect("post lock");
        listener
            .post_test_message(WM_WTSSESSION_CHANGE, WTS_SESSION_UNLOCK as usize)
            .expect("post unlock");
        assert_eq!(rx.recv_timeout(WAIT), Ok(SystemEvent::SessionUnlocked));
        drop(listener);
    }
}
