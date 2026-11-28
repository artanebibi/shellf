//! The session manager (decision 044): owns every SSH session, its terminal and its state,
//! independent of the views. A lock drops the workspace view, not the sessions.
//!
//! Threads (spec threading rules 2 to 5):
//! - each session runs on the tokio runtime (`shellf_ssh::start`); server output goes
//!   straight to [`Sink`], which parses it with `Terminal::feed` on that task;
//! - a small tokio task per session forwards its [`Event`]s into one channel to the UI;
//! - [`Link`] (the terminal's host) forwards wake-ups, titles, bells and terminal replies.
//!
//! The UI thread only reads frames and applies events. Logs name sessions by their label
//! (`s1`, `s2`...), never by host or user.

use std::collections::VecDeque;
use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use futures::channel::mpsc::UnboundedSender;
use shellf_core::{KnownHost, SecretString};
use shellf_ssh::{
    AuthPlan, ConnectParams, Event, KbdPrompt, KeySource, OutputSink, Prompt, PtySize,
    SessionHandle, Status, Timeouts,
};
use shellf_term::{TermConfig, TermHost, TermSize, Terminal};

use crate::logic::tabs::{TabState, tab_label};

/// Identifies one tab for the lifetime of the app.
pub type SessionId = u64;
/// Identifies one queued dialog.
pub type DialogId = u64;

/// How to log in, as chosen in the connect form. Holds no secrets: passwords are asked for
/// through a prompt each time.
#[derive(Clone, PartialEq, Eq)]
pub enum AuthChoice {
    Auto,
    Password,
    KeyFile(PathBuf),
    Agent,
    KeyboardInteractive,
}

impl AuthChoice {
    fn plan(&self) -> AuthPlan {
        match self {
            Self::Auto => AuthPlan::Auto,
            Self::Password => AuthPlan::Password(None),
            Self::KeyFile(path) => AuthPlan::Key(KeySource::File(path.clone())),
            Self::Agent => AuthPlan::Agent,
            Self::KeyboardInteractive => AuthPlan::KeyboardInteractive,
        }
    }
}

/// Where to connect. Kept for reconnecting. `Debug` hides the host and user.
#[derive(Clone)]
pub struct Target {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub auth: AuthChoice,
    pub allow_legacy: bool,
    /// The tab's look, already resolved through the folders
    /// ([`shellf_core::VaultData::resolved_look`]). Default for quick connect. Filled by the
    /// sidebar when it opens a saved session; read by the terminal view and the tab bar.
    #[expect(
        dead_code,
        reason = "contract for the M2 theme worker, who removes this"
    )]
    pub look: shellf_core::Look,
}

impl fmt::Debug for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Target([masked])")
    }
}

/// A question waiting for the user, shown as a modal over the terminal.
enum Dialog {
    Prompt(Prompt),
    HostKeyChanged {
        host: String,
        port: u16,
        key_type: String,
        known_fingerprint: String,
        offered_fingerprint: String,
    },
}

/// What a dialog shows: copied out of the queue for rendering, no reply channels.
#[derive(Clone)]
pub enum DialogInfo {
    UnknownHostKey {
        host: String,
        port: u16,
        key_type: String,
        fingerprint: String,
        other_types_known: bool,
    },
    HostKeyChanged {
        host: String,
        port: u16,
        key_type: String,
        known_fingerprint: String,
        offered_fingerprint: String,
    },
    Password {
        user: String,
        retry: bool,
    },
    KeyPassphrase {
        key: String,
        retry: bool,
    },
    KeyboardInteractive {
        name: String,
        instructions: String,
        prompts: Vec<KbdPrompt>,
    },
}

/// The user's answer to a dialog.
pub enum Answer {
    Trust(bool),
    Secret(Option<SecretString>),
    Responses(Option<Vec<SecretString>>),
    /// Close a dialog that asks nothing (changed host key), or cancel any dialog.
    Dismiss,
}

/// Messages from the session threads to the UI thread.
pub enum UiMsg {
    /// New output was parsed: redraw.
    Wake,
    Title(SessionId, Option<String>),
    Bell(SessionId),
    Event(SessionId, Event),
}

/// The terminal's host: forwards everything to the UI channel or to the session.
pub struct Link {
    id: SessionId,
    handle: Mutex<Option<SessionHandle>>,
    ui: UnboundedSender<UiMsg>,
}

impl Link {
    fn set_handle(&self, handle: Option<SessionHandle>) {
        *self.handle.lock().unwrap_or_else(|e| e.into_inner()) = handle;
    }
}

impl TermHost for Link {
    fn reply(&self, bytes: Vec<u8>) {
        if let Some(handle) = self
            .handle
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
        {
            handle.send(bytes);
        }
    }

    fn wake(&self) {
        let _ = self.ui.unbounded_send(UiMsg::Wake);
    }

    fn title(&self, title: Option<String>) {
        let _ = self.ui.unbounded_send(UiMsg::Title(self.id, title));
    }

    fn bell(&self) {
        let _ = self.ui.unbounded_send(UiMsg::Bell(self.id));
    }
}

/// Feeds server output into the terminal, on the session's task.
struct Sink {
    terminal: Terminal,
    runtime: tokio::runtime::Handle,
    /// A timer for a held-back synchronized update is running.
    sync_timer: Arc<AtomicBool>,
}

impl OutputSink for Sink {
    fn output(&self, data: &[u8]) {
        self.terminal.feed(data);
        arm_sync_timer(&self.terminal, &self.runtime, &self.sync_timer);
    }
}

/// Synchronized updates (mode 2026): a program may hold back output and never release it.
/// Once `sync_deadline` has passed, `feed(&[])` shows it anyway. The timer runs on the
/// runtime (the parser never runs on the UI thread); at most one per terminal.
fn arm_sync_timer(terminal: &Terminal, runtime: &tokio::runtime::Handle, armed: &Arc<AtomicBool>) {
    if terminal.sync_deadline().is_none() || armed.swap(true, Ordering::SeqCst) {
        return;
    }
    let terminal = terminal.clone();
    let armed = armed.clone();
    runtime.spawn(async move {
        loop {
            while let Some(deadline) = terminal.sync_deadline() {
                tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)).await;
                terminal.feed(&[]);
                if terminal
                    .sync_deadline()
                    .is_some_and(|d| d <= std::time::Instant::now())
                {
                    // Not released by the empty feed: stop rather than spin.
                    break;
                }
            }
            armed.store(false, Ordering::SeqCst);
            // Output that arrived while finishing may have started a new held-back update.
            if terminal
                .sync_deadline()
                .is_none_or(|d| d <= std::time::Instant::now())
                || armed.swap(true, Ordering::SeqCst)
            {
                break;
            }
        }
    });
}

/// One tab.
pub struct Session {
    pub id: SessionId,
    /// For log lines: `s1`, `s2`...
    pub label: String,
    /// `user@host` (machine data: shown on screen only, never logged).
    pub title: String,
    /// `None` for a local demo terminal (`--stress-tabs`).
    pub target: Option<Target>,
    pub state: TabState,
    pub terminal: Terminal,
    link: Arc<Link>,
    handle: Option<SessionHandle>,
    dialogs: VecDeque<(DialogId, Dialog)>,
    /// The server's pre-login banner, until dismissed.
    pub banner: Option<String>,
    /// The title the remote program set (OSC 0/2).
    pub remote_title: Option<String>,
    /// The bell rang and the tab was not looked at since.
    pub bell: bool,
    /// Shown instead of the session's own close reason (for example after a lock).
    close_note: Option<&'static str>,
}

impl Session {
    pub fn has_dialog(&self) -> bool {
        !self.dialogs.is_empty()
    }

    /// The first queued dialog, for display.
    pub fn front_dialog(&self) -> Option<(DialogId, DialogInfo)> {
        let (id, dialog) = self.dialogs.front()?;
        let info = match dialog {
            Dialog::Prompt(Prompt::UnknownHostKey {
                host,
                port,
                key_type,
                fingerprint,
                other_types_known,
                ..
            }) => DialogInfo::UnknownHostKey {
                host: host.clone(),
                port: *port,
                key_type: key_type.clone(),
                fingerprint: fingerprint.clone(),
                other_types_known: *other_types_known,
            },
            Dialog::Prompt(Prompt::Password { user, retry, .. }) => DialogInfo::Password {
                user: user.clone(),
                retry: *retry,
            },
            Dialog::Prompt(Prompt::KeyPassphrase { key, retry, .. }) => DialogInfo::KeyPassphrase {
                key: key.clone(),
                retry: *retry,
            },
            Dialog::Prompt(Prompt::KeyboardInteractive {
                name,
                instructions,
                prompts,
                ..
            }) => DialogInfo::KeyboardInteractive {
                name: name.clone(),
                instructions: instructions.clone(),
                prompts: prompts.clone(),
            },
            Dialog::HostKeyChanged {
                host,
                port,
                key_type,
                known_fingerprint,
                offered_fingerprint,
            } => DialogInfo::HostKeyChanged {
                host: host.clone(),
                port: *port,
                key_type: key_type.clone(),
                known_fingerprint: known_fingerprint.clone(),
                offered_fingerprint: offered_fingerprint.clone(),
            },
        };
        Some((*id, info))
    }

    /// Drops every waiting prompt: dropping a reply channel counts as Cancel.
    fn cancel_prompts(&mut self) {
        self.dialogs
            .retain(|(_, d)| matches!(d, Dialog::HostKeyChanged { .. }));
    }
}

/// All sessions. Lives in `Services`, used on the UI thread only.
pub struct SessionManager {
    sessions: Vec<Session>,
    active: Option<SessionId>,
    next_id: SessionId,
    next_dialog: DialogId,
    locked: bool,
    ui: UnboundedSender<UiMsg>,
    runtime: tokio::runtime::Handle,
}

/// A size to start with until the view has measured itself.
const START_SIZE: TermSize = TermSize {
    cols: 80,
    rows: 24,
    cell_width: 8,
    cell_height: 17,
};

impl SessionManager {
    pub fn new(runtime: tokio::runtime::Handle, ui: UnboundedSender<UiMsg>) -> Self {
        Self {
            sessions: Vec::new(),
            active: None,
            next_id: 1,
            next_dialog: 1,
            // Nothing can reach a session before the first unlock.
            locked: true,
            ui,
            runtime,
        }
    }

    pub fn sessions(&self) -> &[Session] {
        &self.sessions
    }

    pub fn get(&self, id: SessionId) -> Option<&Session> {
        self.sessions.iter().find(|s| s.id == id)
    }

    fn get_mut(&mut self, id: SessionId) -> Option<&mut Session> {
        self.sessions.iter_mut().find(|s| s.id == id)
    }

    pub fn active(&self) -> Option<&Session> {
        self.active.and_then(|id| self.get(id))
    }

    pub fn active_id(&self) -> Option<SessionId> {
        self.active
    }

    pub fn set_active(&mut self, id: SessionId) {
        if let Some(session) = self.get_mut(id) {
            session.bell = false;
            self.active = Some(id);
        }
    }

    /// Ctrl+Tab / Ctrl+Shift+Tab.
    pub fn cycle(&mut self, forward: bool) {
        let ids: Vec<SessionId> = self.sessions.iter().map(|s| s.id).collect();
        let Some(current) = self.active.and_then(|a| ids.iter().position(|&i| i == a)) else {
            return;
        };
        let next = crate::logic::stress::cycle_index(current, ids.len(), forward);
        self.set_active(ids[next]);
    }

    fn new_link(&mut self) -> (SessionId, Arc<Link>) {
        let id = self.next_id;
        self.next_id += 1;
        let link = Arc::new(Link {
            id,
            handle: Mutex::new(None),
            ui: self.ui.clone(),
        });
        (id, link)
    }

    /// Opens a tab in the Connecting state; call [`Self::start`] once the known hosts are
    /// ready.
    pub fn open(&mut self, target: Target, config: TermConfig) -> SessionId {
        let (id, link) = self.new_link();
        let terminal = Terminal::new(START_SIZE, config, link.clone());
        self.sessions.push(Session {
            id,
            label: format!("s{id}"),
            title: tab_label(&target.user, &target.host, target.port),
            target: Some(target),
            state: TabState::Connecting,
            terminal,
            link,
            handle: None,
            dialogs: VecDeque::new(),
            banner: None,
            remote_title: None,
            bell: false,
            close_note: None,
        });
        self.active = Some(id);
        log::info!("session s{id}: opened");
        id
    }

    /// Starts (or restarts) the SSH connection of a tab, with a snapshot of known hosts.
    pub fn start(&mut self, id: SessionId, known_hosts: Vec<KnownHost>) {
        let runtime = self.runtime.clone();
        let ui = self.ui.clone();
        let Some(session) = self.get_mut(id) else {
            return;
        };
        let Some(target) = session.target.clone() else {
            return;
        };
        let size = session.terminal.size();
        let params = ConnectParams {
            label: session.label.clone(),
            host: target.host,
            port: target.port,
            user: target.user,
            auth: target.auth.plan(),
            term: "xterm-256color".to_string(),
            pty: pty_size(size),
            known_hosts,
            timeouts: Timeouts::default(),
            allow_legacy: target.allow_legacy,
            compression: false,
            on_login: shellf_ssh::LoginActions::default(),
        };
        let sink = Arc::new(Sink {
            terminal: session.terminal.clone(),
            runtime: runtime.clone(),
            sync_timer: Arc::new(AtomicBool::new(false)),
        });
        let (handle, mut events) = shellf_ssh::start(&runtime, params, sink);
        session.link.set_handle(Some(handle.clone()));
        session.handle = Some(handle);
        session.state = TabState::Connecting;
        session.close_note = None;
        // Forward this session's events to the UI thread, off the UI thread.
        runtime.spawn(async move {
            while let Some(event) = events.recv().await {
                if ui.unbounded_send(UiMsg::Event(id, event)).is_err() {
                    break;
                }
            }
        });
    }

    /// A local terminal with no connection (GPU stress mode), fed with `output`.
    pub fn open_demo(&mut self, title: String, config: TermConfig, output: Vec<u8>) {
        let (id, link) = self.new_link();
        // Sized like the pattern, so it does not wrap before the view measures itself.
        let size = TermSize {
            cols: crate::logic::stress::GRID_COLS as u16,
            rows: crate::logic::stress::GRID_ROWS as u16,
            ..START_SIZE
        };
        let terminal = Terminal::new(size, config, link.clone());
        let feeder = terminal.clone();
        // The parser never runs on the UI thread.
        self.runtime.spawn(async move { feeder.feed(&output) });
        self.sessions.push(Session {
            id,
            label: format!("s{id}"),
            title,
            target: None,
            state: TabState::Connected,
            terminal,
            link,
            handle: None,
            dialogs: VecDeque::new(),
            banner: None,
            remote_title: None,
            bell: false,
            close_note: None,
        });
        if self.active.is_none() {
            self.active = Some(id);
        }
    }

    /// Feeds a short note into a terminal, on the runtime.
    fn note(&self, terminal: &Terminal, text: &'static str) {
        let terminal = terminal.clone();
        self.runtime
            .spawn(async move { terminal.feed(text.as_bytes()) });
    }

    /// R on a disconnected tab: same parameters, same terminal. Returns true if a
    /// reconnect is needed (the caller then fetches known hosts and calls `start`).
    pub fn prepare_reconnect(&mut self, id: SessionId) -> bool {
        let Some(session) = self.get(id) else {
            return false;
        };
        if !session.state.can_reconnect() || session.target.is_none() {
            return false;
        }
        let terminal = session.terminal.clone();
        self.note(&terminal, "\r\n\x1b[2m[Reconnecting\u{2026}]\x1b[0m\r\n");
        if let Some(session) = self.get_mut(id) {
            session.state = TabState::Connecting;
            session.banner = None;
            log::info!("session {}: reconnecting", session.label);
        }
        true
    }

    /// Marks a tab whose session never started as disconnected.
    pub fn mark_closed(&mut self, id: SessionId, reason: &str) {
        if let Some(session) = self.get_mut(id) {
            session.state = TabState::Disconnected {
                reason: reason.to_string(),
            };
        }
    }

    /// Ctrl+Shift+W: closes the session and removes its tab.
    pub fn close_tab(&mut self, id: SessionId) {
        let Some(index) = self.sessions.iter().position(|s| s.id == id) else {
            return;
        };
        let active_index = self
            .active
            .and_then(|a| self.sessions.iter().position(|s| s.id == a))
            .unwrap_or(index);
        let session = self.sessions.remove(index);
        if let Some(handle) = &session.handle {
            handle.close();
        }
        session.link.set_handle(None);
        log::info!("session {}: tab closed", session.label);
        self.active =
            crate::logic::tabs::active_after_close(active_index, index, self.sessions.len() + 1)
                .and_then(|i| self.sessions.get(i))
                .map(|s| s.id);
    }

    /// Keyboard input, paste and mouse reports. Nothing reaches a session while locked.
    pub fn send_input(&self, id: SessionId, bytes: Vec<u8>) {
        if self.locked {
            return;
        }
        if let Some(handle) = self.get(id).and_then(|s| s.handle.as_ref()) {
            handle.send(bytes);
        }
    }

    /// The view measured a new size: resize the grid and tell the server at once.
    pub fn resize(&self, id: SessionId, size: TermSize) {
        let Some(session) = self.get(id) else {
            return;
        };
        if session.terminal.size() == size {
            return;
        }
        session.terminal.resize(size);
        if let Some(handle) = &session.handle {
            handle.resize(pty_size(size));
        }
    }

    /// Applies new terminal options to every open terminal.
    pub fn set_config(&self, config: &TermConfig) {
        for session in &self.sessions {
            session.terminal.set_config(config.clone());
        }
    }

    /// The app locked: cancel every open prompt; with `disconnect`, close every session.
    pub fn lock(&mut self, disconnect: bool) {
        self.locked = true;
        for session in &mut self.sessions {
            session.cancel_prompts();
            if disconnect && let Some(handle) = &session.handle {
                session.close_note = Some("The session was closed when shellf locked.");
                handle.close();
            }
        }
        if disconnect && !self.sessions.is_empty() {
            log::info!("all sessions closed on lock");
        }
    }

    pub fn unlock(&mut self) {
        self.locked = false;
    }

    pub fn dismiss_banner(&mut self, id: SessionId) {
        if let Some(session) = self.get_mut(id) {
            session.banner = None;
        }
    }

    /// Answers dialog `dialog` of session `id`. Wrong-kind answers count as Cancel.
    pub fn answer(&mut self, id: SessionId, dialog: DialogId, answer: Answer) {
        let Some(session) = self.get_mut(id) else {
            return;
        };
        let Some(index) = session.dialogs.iter().position(|(d, _)| *d == dialog) else {
            return;
        };
        let Some((_, queued)) = session.dialogs.remove(index) else {
            return;
        };
        match (queued, answer) {
            (Dialog::Prompt(Prompt::UnknownHostKey { reply, .. }), Answer::Trust(trust)) => {
                log::info!(
                    "session {}: host key {}",
                    session.label,
                    if trust { "trusted" } else { "not trusted" }
                );
                let _ = reply.send(trust);
            }
            (Dialog::Prompt(Prompt::Password { reply, .. }), Answer::Secret(secret))
            | (Dialog::Prompt(Prompt::KeyPassphrase { reply, .. }), Answer::Secret(secret)) => {
                let _ = reply.send(secret);
            }
            (
                Dialog::Prompt(Prompt::KeyboardInteractive { reply, .. }),
                Answer::Responses(responses),
            ) => {
                let _ = reply.send(responses);
            }
            // Dismiss, or a mismatched answer: dropping the reply cancels.
            _ => {}
        }
    }

    /// Applies one message from the session threads. Returns a host key the user trusted,
    /// for the caller to save in the vault.
    pub fn apply(&mut self, message: UiMsg) -> Option<KnownHost> {
        let locked = self.locked;
        let active = self.active;
        match message {
            UiMsg::Wake => None,
            UiMsg::Title(id, title) => {
                if let Some(s) = self.get_mut(id) {
                    s.remote_title = title.filter(|t| !t.trim().is_empty());
                }
                None
            }
            UiMsg::Bell(id) => {
                if let Some(s) = self.get_mut(id)
                    && active != Some(id)
                {
                    s.bell = true;
                }
                None
            }
            UiMsg::Event(id, event) => {
                let next_dialog = self.next_dialog;
                let session = self.get_mut(id)?;
                let mut used_dialog_id = false;
                let trusted = match event {
                    Event::Status(status) => {
                        session.state = match status {
                            Status::Connecting => TabState::Connecting,
                            Status::Authenticating => TabState::Authenticating,
                            Status::Connected => TabState::Connected,
                        };
                        log::info!("session {}: {}", session.label, session.state.word());
                        None
                    }
                    Event::Prompt(prompt) => {
                        if locked {
                            // No questions while locked: dropping the reply cancels.
                            log::info!("session {}: prompt cancelled (locked)", session.label);
                            drop(prompt);
                        } else {
                            session
                                .dialogs
                                .push_back((next_dialog, Dialog::Prompt(prompt)));
                            used_dialog_id = true;
                        }
                        None
                    }
                    Event::Banner(text) => {
                        session.banner = Some(text);
                        None
                    }
                    Event::NewHostKey(known) => Some(known),
                    Event::HostKeyChanged {
                        host,
                        port,
                        key_type,
                        known_fingerprint,
                        offered_fingerprint,
                    } => {
                        log::warn!("session {}: the server's host key changed", session.label);
                        session.dialogs.push_back((
                            next_dialog,
                            Dialog::HostKeyChanged {
                                host,
                                port,
                                key_type,
                                known_fingerprint,
                                offered_fingerprint,
                            },
                        ));
                        used_dialog_id = true;
                        None
                    }
                    Event::ExitStatus(code) => {
                        log::info!("session {}: remote exit status {code}", session.label);
                        None
                    }
                    Event::Closed(reason) => {
                        log::info!(
                            "session {}: closed ({})",
                            session.label,
                            close_kind(&reason)
                        );
                        session.state = TabState::Disconnected {
                            reason: session
                                .close_note
                                .take()
                                .map_or_else(|| reason.to_string(), str::to_string),
                        };
                        session.handle = None;
                        session.link.set_handle(None);
                        session.cancel_prompts();
                        None
                    }
                };
                if used_dialog_id {
                    self.next_dialog += 1;
                }
                trusted
            }
        }
    }
}

fn pty_size(size: TermSize) -> PtySize {
    PtySize {
        cols: size.cols,
        rows: size.rows,
        width_px: size.cols.saturating_mul(size.cell_width),
        height_px: size.rows.saturating_mul(size.cell_height),
    }
}

/// The kind of close reason, for logs (the reason text may name a host or user).
fn close_kind(reason: &shellf_ssh::CloseReason) -> &'static str {
    use shellf_ssh::CloseReason as R;
    match reason {
        R::Exited => "shell exited",
        R::ByUser => "closed by the user",
        R::AuthFailed(_) => "login failed",
        R::HostKeyRejected => "host key not trusted",
        R::HostKeyChanged => "host key changed",
        R::Timeout => "timeout",
        R::LoginTimeout => "server stopped answering during login",
        R::CommandExited(_) => "login command ended",
        R::Network(_) => "network error",
        R::Other(_) => "other",
    }
}
