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
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::channel::mpsc::UnboundedSender;
use shellf_core::{KnownHost, SecretString};
use shellf_ssh::{
    AuthPlan, ConnectParams, Event, KbdPrompt, KeySource, OutputSink, Prompt, PtySize,
    SessionHandle, Status, Timeouts,
};
use shellf_term::{TermConfig, TermHost, TermSize, Terminal};

use crate::logic::command_line::KeyEffect;
use crate::logic::multiexec::MultiExec;
use crate::logic::panes::{Axis, Layout, MAIN_WINDOW, Removed, TabId, WindowKey};
use crate::logic::reconnect::{Reached, should_retry};
use crate::logic::tabs::{TabState, tab_label};

/// Where a new session's pane goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// A new tab in this window.
    NewTab(WindowKey),
    /// Beside or below pane `at` (a new tab if that tab is full).
    Split { at: SessionId, axis: Axis },
    /// No tab yet: [`SessionManager::tile`] places it.
    Later,
}

/// Identifies one tab for the lifetime of the app.
pub type SessionId = u64;
/// Identifies one queued dialog.
pub type DialogId = u64;

/// How to log in for a quick connect. Holds no secrets: passwords are asked for through a
/// prompt each time. Saved sessions get their login from the vault at every (re)connect
/// (decision 063), see [`Target::saved`].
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

/// A tab opened from a saved session: which one, and what its login has saved (never the
/// secret itself; that is read from the vault right before each connect).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SavedRef {
    pub id: shellf_core::SessionId,
    /// The session logs in with a password (so the prompt may offer to save it).
    pub password_auth: bool,
    pub has_saved_password: bool,
    /// A key passphrase is saved: the first passphrase question is answered from the vault.
    pub has_saved_passphrase: bool,
}

/// Where to connect. Kept for reconnecting; for a saved session it is refreshed from the
/// vault at every connect. Holds no secrets. `Debug` hides the host and user.
#[derive(Clone)]
pub struct Target {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub auth: AuthChoice,
    /// `Some` for a saved session: the vault is read again at every (re)connect.
    pub saved: Option<SavedRef>,
    /// The tab title of a saved session (its name); `user@host` when `None`.
    pub name: Option<String>,
    /// Timeouts, keepalive, compression and older algorithms (spec F2 "Connection").
    pub connection: shellf_core::ConnectionOptions,
    /// Spec F2 "On login" (machine data, never logged).
    pub on_login: shellf_core::OnLogin,
    /// The tab's look, already resolved through the folders
    /// ([`shellf_core::VaultData::resolved_look`]). Default for quick connect. Filled by the
    /// sidebar when it opens a saved session; read by the terminal view and the tab bar.
    pub look: shellf_core::Look,
    /// Per-session Backspace, right-click paste and auto-reconnect (spec F2 "Keys").
    pub keys: shellf_core::KeyOptions,
    /// The file panel (spec F2 "Files"); SFTP with follow-folder for quick connect.
    pub files: shellf_core::FileOptions,
}

impl Target {
    /// A quick connect target: defaults everywhere.
    pub fn quick(host: String, port: u16, user: String, auth: AuthChoice) -> Self {
        Self {
            host,
            port,
            user,
            auth,
            saved: None,
            name: None,
            connection: Default::default(),
            on_login: Default::default(),
            look: Default::default(),
            keys: Default::default(),
            files: Default::default(),
        }
    }

    /// The tab of a saved session, read from the vault, and its login, jump hosts and proxy
    /// with their secrets (for this one connect only). `None` if the session, one of its jump
    /// hosts or a stored key no longer exists.
    pub fn from_vault(
        data: &shellf_core::VaultData,
        id: shellf_core::SessionId,
    ) -> Option<(Self, Login)> {
        let s = data.sessions.iter().find(|s| s.id == id)?;
        let (auth, plan, saved) = saved_login(data, s)?;
        let mut jumps = Vec::new();
        let mut jump_refs = Vec::new();
        // Only the session's own list is used: a jump host's own jump hosts are not
        // followed (decision 120).
        for jump in &s.network.jump {
            let hop = data.sessions.iter().find(|j| j.id == *jump)?;
            let (_, hop_plan, hop_saved) = saved_login(data, hop)?;
            jumps.push(shellf_ssh::Hop {
                name: hop.name.clone(),
                host: hop.host.clone(),
                port: hop.port,
                user: hop.user.clone(),
                auth: hop_plan,
                allow_legacy: hop.connection.allow_legacy,
            });
            jump_refs.push(hop_saved);
        }
        let proxy = s.network.proxy.as_ref().map(|p| shellf_ssh::Proxy {
            kind: match p.kind {
                shellf_core::ProxyType::Http => shellf_ssh::ProxyKind::Http,
                shellf_core::ProxyType::Socks4 => shellf_ssh::ProxyKind::Socks4,
                shellf_core::ProxyType::Socks5 => shellf_ssh::ProxyKind::Socks5,
            },
            host: p.host.clone(),
            port: p.port,
            user: p.user.clone().filter(|u| !u.is_empty()),
            password: p.password.clone(),
        });
        let target = Self {
            host: s.host.clone(),
            port: s.port,
            user: s.user.clone(),
            auth,
            saved: Some(saved),
            name: Some(s.name.clone()),
            connection: s.connection,
            on_login: s.on_login.clone(),
            look: data.resolved_look(s),
            keys: s.keys,
            files: s.files,
        };
        Some((
            target,
            Login {
                plan,
                jumps,
                jump_refs,
                proxy,
            },
        ))
    }
}

/// A saved session's login method and secret, and what it has saved.
fn saved_login(
    data: &shellf_core::VaultData,
    s: &shellf_core::Session,
) -> Option<(AuthChoice, AuthPlan, SavedRef)> {
    use shellf_core::{Auth, KeyRef};
    {
        let id = s.id;
        let mut saved = SavedRef {
            id,
            password_auth: false,
            has_saved_password: false,
            has_saved_passphrase: false,
        };
        let (auth, plan) = match &s.auth {
            Auth::Auto => (AuthChoice::Auto, AuthPlan::Auto),
            Auth::Agent => (AuthChoice::Agent, AuthPlan::Agent),
            Auth::KeyboardInteractive => (
                AuthChoice::KeyboardInteractive,
                AuthPlan::KeyboardInteractive,
            ),
            Auth::Password { saved: password } => {
                saved.password_auth = true;
                saved.has_saved_password = password.is_some();
                (AuthChoice::Password, AuthPlan::Password(password.clone()))
            }
            Auth::Key {
                key, passphrase, ..
            } => {
                saved.has_saved_passphrase = passphrase.is_some();
                match key {
                    KeyRef::File(path) => (
                        AuthChoice::KeyFile(path.clone()),
                        AuthPlan::Key(KeySource::File(path.clone())),
                    ),
                    KeyRef::Vault(key_id) => {
                        let stored = data.keys.iter().find(|k| k.id == *key_id)?;
                        (
                            // The tab never keeps the key; reconnects read the vault again.
                            AuthChoice::Auto,
                            AuthPlan::Key(KeySource::Vault(stored.private_key.clone())),
                        )
                    }
                }
            }
        };
        Some((auth, plan, saved))
    }
}

/// The login of one connect, with its secrets: dropped once the session has it.
pub struct Login {
    pub plan: AuthPlan,
    /// Jump hosts, first one first, and what each has saved (for prompts).
    pub jumps: Vec<shellf_ssh::Hop>,
    pub jump_refs: Vec<SavedRef>,
    pub proxy: Option<shellf_ssh::Proxy>,
}

impl Login {
    /// A login without jump hosts or proxy (quick connect).
    fn direct(plan: AuthPlan) -> Self {
        Self {
            plan,
            jumps: Vec::new(),
            jump_refs: Vec::new(),
            proxy: None,
        }
    }
}

impl Target {
    fn title(&self) -> String {
        match &self.name {
            Some(name) if !name.trim().is_empty() => name.clone(),
            _ => tab_label(&self.user, &self.host, self.port),
        }
    }

    fn timeouts(&self) -> Timeouts {
        let defaults = Timeouts::default();
        Timeouts {
            connect: self
                .connection
                .connect_timeout_secs
                .map_or(defaults.connect, |s| Duration::from_secs(s.into())),
            keepalive: match self.connection.keepalive_secs {
                None => defaults.keepalive,
                Some(0) => None,
                Some(s) => Some(Duration::from_secs(s.into())),
            },
        }
    }

    fn login_actions(&self) -> shellf_ssh::LoginActions {
        shellf_ssh::LoginActions {
            env: self
                .on_login
                .env
                .iter()
                .map(|v| (v.name.clone(), v.value.clone()))
                .collect(),
            command: self
                .on_login
                .command
                .clone()
                .filter(|c| !c.trim().is_empty()),
            stay_open: self.on_login.stay_open,
        }
    }
}

impl fmt::Debug for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Target([masked])")
    }
}

/// Whether the password prompt offers to keep the typed password in the vault.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveOffer {
    No,
    /// "Save in the vault" (a saved session without a saved password).
    Save,
    /// The saved password was not accepted: "Replace the saved password".
    Replace,
}

/// Work the UI thread does after applying a session message.
pub enum FollowUp {
    /// A host key the user trusted, to save in the vault.
    Trusted(KnownHost),
    /// The login worked: save this password in the saved session (decision 063).
    SaveLogin {
        saved: shellf_core::SessionId,
        password: SecretString,
    },
    /// Answer this passphrase question with the passphrase saved in the vault.
    SavedPassphrase {
        saved: shellf_core::SessionId,
        reply: tokio::sync::oneshot::Sender<Option<SecretString>>,
    },
    /// The connection dropped and a retry waits (auto-reconnect).
    RetryScheduled(SessionId),
    /// A saved session's tab logged in: start its "with the session" tunnels and the ones
    /// the user started by hand while it connected (spec F7).
    StartTunnels {
        id: SessionId,
        saved: shellf_core::SessionId,
        manual: Vec<shellf_core::TunnelId>,
    },
    /// The shell of tab `id` is ready (logged in, first output arrived): run its saved
    /// session's start macro (spec F8), also after a reconnect.
    StartMacro {
        id: SessionId,
        start_macro: shellf_core::MacroId,
    },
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
        save: SaveOffer,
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
    /// The shell reported its folder (follow terminal folder, decision 122).
    Cwd(SessionId, shellf_sftp::CwdReport),
    /// Remote monitoring (decision 141): a report for one start of a tab's monitor.
    Monitor(SessionId, u64, crate::monitoring::MonitorMsg),
    /// The server's command names for autocomplete (decision 161).
    Commands(SessionId, Vec<String>),
    /// The first output of a connection arrived (start macro, spec F8).
    FirstOutput(SessionId),
    /// A command ran in the terminal: the SSH browser re-reads its folder (decision 196).
    FilesStale(SessionId),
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
    /// "Follow terminal folder": scans the output for the shell's folder (on the session
    /// task, never the UI thread).
    cwd: Option<Arc<CwdScan>>,
    /// Tells the UI once about the connection's first output.
    first_output: AtomicBool,
    ui: UnboundedSender<UiMsg>,
    id: SessionId,
}

struct CwdScan {
    tracker: Mutex<shellf_sftp::CwdTracker>,
    ui: UnboundedSender<UiMsg>,
    id: SessionId,
    /// The folder probe answered at least once: window titles (often stale) are ignored.
    probe_works: AtomicBool,
    /// The folder the probe reported last; the same folder is not reported again, so a
    /// folder opened by hand in the browser stays until the terminal really moves.
    last_probe: Mutex<Option<String>>,
}

impl CwdScan {
    fn saw_osc7(&self) -> bool {
        self.tracker.lock().map(|t| t.saw_osc7()).unwrap_or(false)
    }
}

impl OutputSink for Sink {
    fn output(&self, data: &[u8]) {
        if let Some(scan) = &self.cwd {
            let found = scan.tracker.lock().ok().and_then(|mut t| t.feed(data));
            let stale_title = matches!(found, Some(shellf_sftp::CwdReport::Title(_)))
                && scan.probe_works.load(Ordering::Relaxed);
            if let Some(report) = found.filter(|_| !stale_title) {
                let _ = scan.ui.unbounded_send(UiMsg::Cwd(scan.id, report));
            }
        }
        self.terminal.feed(data);
        arm_sync_timer(&self.terminal, &self.runtime, &self.sync_timer);
        if !data.is_empty() && !self.first_output.swap(true, Ordering::SeqCst) {
            let _ = self.ui.unbounded_send(UiMsg::FirstOutput(self.id));
        }
    }
}

/// Asks the server for the terminal's folder ([`shellf_sftp::CWD_PROBE`]) on a side channel
/// of the same connection. `None` when it cannot tell (not Linux, another user's shell).
async fn probe_cwd(handle: &SessionHandle) -> Option<String> {
    use tokio::io::AsyncReadExt;
    let limit = std::time::Duration::from_secs(5);
    let open = handle.open_exec(shellf_sftp::follow::cwd_probe_command());
    let mut stream = tokio::time::timeout(limit, open).await.ok()?.ok()?;
    let mut out = Vec::new();
    let mut buf = [0u8; 1024];
    let read = async {
        loop {
            match stream.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    out.extend_from_slice(&buf[..n]);
                    if out.len() > 8192 {
                        break;
                    }
                }
            }
        }
    };
    tokio::time::timeout(limit, read).await.ok()?;
    shellf_sftp::follow::parse_probe(&out)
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
    /// A password typed at the prompt with "Save in the vault": kept only until the login
    /// worked (then saved) or failed (then wiped).
    pending_login: Option<SecretString>,
    /// What each jump host of the current connect has saved, first one first.
    jump_refs: Vec<SavedRef>,
    /// The jump host the session is logging in to now (`Some(index)`), or the target.
    /// Prompts are about this hop.
    pub hop: Option<(usize, String)>,
    /// Auto-reconnect state.
    backoff: crate::logic::reconnect::Backoff,
    /// Ctrl+= / Ctrl+- steps for a session with its own font size (P-009); not saved.
    pub zoom: f32,
    /// The file panel of this tab (spec F6).
    pub files: crate::files::TabFiles,
    /// "Follow terminal folder" of the current connection (shared with its output sink).
    cwd_scan: Option<Arc<CwdScan>>,
    /// Bumped on every Enter typed: only the latest one's probes and refreshes run.
    enter_generation: Arc<AtomicU64>,
    /// Run this instead of the login shell, whatever the saved session says: a file opened
    /// in vim from the SSH browser (decision 196). Machine data, never logged.
    pub command_override: Option<String>,
    /// Remote monitoring of this tab's connection (decision 141).
    pub monitor: crate::monitoring::TabMonitor,
    /// Command autocomplete (decision 161): typed line, history, server commands.
    pub complete: crate::completion::TabComplete,
    /// Tunnels running on this tab's connection (spec F7).
    pub tunnels: Vec<(shellf_core::TunnelId, shellf_ssh::TunnelHandle)>,
    /// Tunnels the user started while this tab was connecting: started once it is up.
    pub pending_tunnels: Vec<shellf_core::TunnelId>,
    /// Just logged in: its tunnels are to be started.
    tunnels_due: bool,
    /// Logged in with a start macro (spec F8): it runs once output arrived.
    macro_due: bool,
    /// This connection's first output arrived.
    got_output: bool,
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
            Dialog::Prompt(Prompt::Password {
                user,
                retry,
                saved_rejected,
                ..
            }) => DialogInfo::Password {
                user: user.clone(),
                retry: *retry,
                save: self.save_offer(*saved_rejected),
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

    /// `saved_rejected`: the wrong password was the saved one (not one the user typed).
    fn save_offer(&self, saved_rejected: bool) -> SaveOffer {
        if self.hop.is_some() {
            // A jump host's password is saved in its own session (decision 120).
            return SaveOffer::No;
        }
        save_offer(self.target.as_ref().and_then(|t| t.saved), saved_rejected)
    }

    /// The saved session the current prompts are about: a jump host, or this tab's own.
    fn prompt_saved(&self) -> Option<SavedRef> {
        match &self.hop {
            Some((index, _)) => self.jump_refs.get(*index).copied(),
            None => self.target.as_ref().and_then(|t| t.saved),
        }
    }

    /// The saved session this tab was opened from.
    /// The name tabs and pane headers show: the saved session's name, else the host or
    /// IP address (never the remote window title). Machine data: on screen only.
    pub fn display_name(&self) -> String {
        self.tab_title(None)
    }

    /// The tab's title with its own name (Rename) first.
    pub fn tab_title(&self, own: Option<&str>) -> String {
        match &self.target {
            Some(t) => crate::logic::tabs::tab_title(own, t.name.as_deref(), &t.host),
            None => crate::logic::tabs::tab_title(own, None, &self.title),
        }
    }

    pub fn saved_id(&self) -> Option<shellf_core::SessionId> {
        self.target.as_ref().and_then(|t| t.saved).map(|s| s.id)
    }

    /// Seconds until the next automatic reconnect, while one waits.
    pub fn retry_in(&self) -> Option<u64> {
        self.backoff.seconds_left(std::time::Instant::now())
    }

    /// Drops every waiting prompt: dropping a reply channel counts as Cancel.
    fn cancel_prompts(&mut self) {
        self.pending_login = None;
        self.dialogs
            .retain(|(_, d)| matches!(d, Dialog::HostKeyChanged { .. }));
    }
}

/// All sessions. Lives in `Services`, used on the UI thread only.
pub struct SessionManager {
    sessions: Vec<Session>,
    /// Which tab and pane each session is in (split view, detach).
    layout: Layout<SessionId>,
    multiexec: MultiExec<SessionId>,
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
            layout: Layout::new(),
            multiexec: MultiExec::new(),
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

    /// The connection handle of a tab (for the file panel and tunnels).
    pub fn handle_of(&self, id: SessionId) -> Option<SessionHandle> {
        self.get(id)?.handle.clone()
    }

    /// The connection handles of every open tab of a saved session, newest first (status
    /// checks reach machines behind a jump host through them, decision 130).
    pub fn saved_handles(&self) -> Vec<(shellf_core::SessionId, SessionHandle)> {
        self.sessions
            .iter()
            .rev()
            .filter(|s| !matches!(s.state, TabState::Disconnected { .. }))
            .filter_map(|s| Some((s.saved_id()?, s.handle.clone()?)))
            .collect()
    }

    /// The runtime the sessions run on.
    pub fn runtime(&self) -> tokio::runtime::Handle {
        self.runtime.clone()
    }

    /// The channel to the UI thread, for background tasks that report to a tab.
    pub fn ui_sender(&self) -> UnboundedSender<UiMsg> {
        self.ui.clone()
    }

    /// A tab of saved session `saved` that is connecting or connected (the newest).
    pub fn live_tab_of(&self, saved: shellf_core::SessionId) -> Option<SessionId> {
        self.sessions
            .iter()
            .rev()
            .find(|s| {
                s.saved_id() == Some(saved) && !matches!(s.state, TabState::Disconnected { .. })
            })
            .map(|s| s.id)
    }

    /// Where a saved tunnel is: running on some tab, waiting for one, or `None` (stopped).
    pub fn tunnel_state(&self, tunnel: shellf_core::TunnelId) -> Option<shellf_ssh::TunnelState> {
        for s in &self.sessions {
            if let Some((_, handle)) = s.tunnels.iter().find(|(t, _)| *t == tunnel) {
                return Some(handle.state());
            }
            if s.pending_tunnels.contains(&tunnel) {
                return Some(shellf_ssh::TunnelState::Waiting);
            }
        }
        None
    }

    /// Stops a saved tunnel wherever it runs.
    pub fn stop_tunnel(&mut self, tunnel: shellf_core::TunnelId) {
        for s in &mut self.sessions {
            s.pending_tunnels.retain(|t| *t != tunnel);
            s.tunnels.retain(|(t, handle)| {
                if *t == tunnel {
                    handle.stop();
                    false
                } else {
                    true
                }
            });
        }
    }

    /// Starts a tunnel on tab `id`'s connection (it waits for the login). A tunnel that is
    /// already running there is left alone. False if the tab has no connection.
    pub fn start_tunnel(
        &mut self,
        id: SessionId,
        tunnel: shellf_core::TunnelId,
        spec: shellf_ssh::TunnelSpec,
    ) -> bool {
        let Some(session) = self.get_mut(id) else {
            return false;
        };
        if session.tunnels.iter().any(|(t, h)| {
            *t == tunnel
                && !matches!(
                    h.state(),
                    shellf_ssh::TunnelState::Stopped | shellf_ssh::TunnelState::Failed(_)
                )
        }) {
            return true;
        }
        let Some(handle) = session.handle.clone() else {
            return false;
        };
        session.tunnels.retain(|(t, _)| *t != tunnel);
        log::info!("session {}: starting a tunnel", session.label);
        session.tunnels.push((tunnel, handle.start_tunnel(spec)));
        true
    }

    pub fn get(&self, id: SessionId) -> Option<&Session> {
        self.sessions.iter().find(|s| s.id == id)
    }

    pub fn get_mut(&mut self, id: SessionId) -> Option<&mut Session> {
        self.sessions.iter_mut().find(|s| s.id == id)
    }

    /// The focused pane of the main window's active tab.
    pub fn active(&self) -> Option<&Session> {
        self.active_id().and_then(|id| self.get(id))
    }

    pub fn active_id(&self) -> Option<SessionId> {
        self.layout.focused(MAIN_WINDOW)
    }

    /// The focused pane of `window`'s active tab.
    pub fn focused_in(&self, window: WindowKey) -> Option<SessionId> {
        self.layout.focused(window)
    }

    pub fn layout(&self) -> &Layout<SessionId> {
        &self.layout
    }

    pub fn multiexec(&self) -> &MultiExec<SessionId> {
        &self.multiexec
    }

    /// Gives pane `id` focus and shows its tab.
    pub fn set_active(&mut self, id: SessionId) {
        if self.layout.focus(id)
            && let Some(session) = self.get_mut(id)
        {
            session.bell = false;
        }
    }

    /// Shows tab `tab` in its window.
    pub fn activate_tab(&mut self, tab: TabId) {
        if self.layout.activate_tab(tab)
            && let Some(id) = self.layout.tab(tab).map(|t| t.focused)
        {
            self.set_active(id);
        }
    }

    /// Ctrl+Tab / Ctrl+Shift+Tab among the tabs of `window`.
    pub fn cycle(&mut self, window: WindowKey, forward: bool) {
        self.layout.cycle(window, forward);
        if let Some(id) = self.layout.focused(window) {
            self.set_active(id);
        }
    }

    /// Moves focus to the pane beside the focused one; returns the pane that got it.
    pub fn focus_towards(
        &mut self,
        window: WindowKey,
        direction: crate::logic::panes::Direction,
    ) -> Option<SessionId> {
        let id = self.layout.focus_towards(window, direction)?;
        self.set_active(id);
        Some(id)
    }

    pub fn set_ratio(&mut self, tab: TabId, key: SessionId, ratio: f32) -> bool {
        self.layout.set_ratio(tab, key, ratio)
    }

    /// Detach (or bring back): moves tab `tab` to `window`.
    pub fn move_tab(&mut self, tab: TabId, window: WindowKey) -> bool {
        let moved = self.layout.move_tab(tab, window);
        if moved {
            log::info!("tab moved to window w{window}");
        }
        moved
    }

    /// Rename a tab (memory only); `None` or a blank name goes back to the session's.
    pub fn rename_tab(&mut self, tab: TabId, name: Option<String>) -> bool {
        self.layout.rename_tab(tab, name)
    }

    /// A tab's colour (index into `ui::theme::TAB_COLORS`), or none.
    pub fn set_tab_color(&mut self, tab: TabId, color: Option<usize>) -> bool {
        self.layout.set_tab_color(tab, color)
    }

    /// Drag to reorder tabs.
    pub fn reorder_tab(&mut self, tab: TabId, to: TabId) -> bool {
        self.layout.reorder_tab(tab, to)
    }

    /// Drag a tab onto a pane's edge: its panes join that pane's tab on `side`.
    pub fn merge_tab(
        &mut self,
        tab: TabId,
        at: SessionId,
        side: crate::logic::panes::Side,
    ) -> Result<(), crate::logic::panes::SplitError> {
        self.layout.merge_tab(tab, at, side)?;
        if let Some(id) = self.layout.tab_of(at).map(|t| t.focused) {
            self.set_active(id);
        }
        log::info!("tab t{tab} moved into a split");
        Ok(())
    }

    /// A detached window closed: its tabs go back to the main window.
    pub fn return_to_main(&mut self, window: WindowKey) {
        self.layout.return_to_main(window);
    }

    /// Ctrl+Shift+M. Returns the new state.
    pub fn toggle_multiexec(&mut self) -> bool {
        let on = self.multiexec.toggle();
        log::info!("MultiExec {}", if on { "on" } else { "off" });
        on
    }

    /// A pane's MultiExec checkbox.
    pub fn toggle_multiexec_pane(&mut self, id: SessionId) {
        self.multiexec.toggle_pane(id);
    }

    /// How many panes take part in MultiExec (0 while off).
    pub fn multiexec_count(&self) -> usize {
        self.multiexec.count(self.sessions.iter().map(|s| s.id))
    }

    /// Typed input and pastes (spec F5): with MultiExec on and `origin` taking part, every
    /// taking-part pane that is not disconnected gets `encode(its terminal)`; otherwise only
    /// `origin`. Each pane encodes with its own terminal modes (cursor keys, bracketed
    /// paste), goes back to live output and loses its selection. Returns true if anything
    /// was sent. Nothing is sent while locked.
    pub fn send_each(
        &self,
        origin: SessionId,
        mut encode: impl FnMut(&Terminal) -> Option<Vec<u8>>,
    ) -> bool {
        if self.locked {
            return false;
        }
        let broadcast = self.multiexec.is_target(origin);
        let mut sent = false;
        for session in &self.sessions {
            let wanted = if broadcast {
                self.multiexec.includes(session.id)
            } else {
                session.id == origin
            };
            if !wanted || session.state.can_reconnect() {
                continue;
            }
            let Some(handle) = &session.handle else {
                continue;
            };
            if let Some(bytes) = encode(&session.terminal) {
                session.terminal.scroll_to_bottom();
                session.terminal.clear_selection();
                handle.send(bytes);
                sent = true;
            }
        }
        sent
    }

    /// Macro replay (spec F8): sends `encode(pane)` to each of `ids` that still exists, is
    /// not disconnected and has a connection. Returns how many received it. Nothing is
    /// sent while locked.
    pub fn send_to(
        &self,
        ids: &[SessionId],
        mut encode: impl FnMut(&Session) -> Option<Vec<u8>>,
    ) -> usize {
        if self.locked {
            return 0;
        }
        let mut sent = 0;
        for session in self.sessions.iter().filter(|s| ids.contains(&s.id)) {
            if session.state.can_reconnect() {
                continue;
            }
            let Some(handle) = &session.handle else {
                continue;
            };
            if let Some(bytes) = encode(session) {
                session.terminal.scroll_to_bottom();
                session.terminal.clear_selection();
                handle.send(bytes);
                sent += 1;
            }
        }
        sent
    }

    /// The panes that take part in MultiExec (empty while it is off).
    pub fn multiexec_panes(&self) -> Vec<SessionId> {
        if !self.multiexec.is_on() {
            return Vec::new();
        }
        self.sessions
            .iter()
            .map(|s| s.id)
            .filter(|id| self.multiexec.includes(*id))
            .collect()
    }

    /// Follows input sent with [`Self::send_each`] in each receiving tab's typed-line
    /// tracker (autocomplete, decision 161). Returns the line `origin` ran, if any, and only
    /// when the input went to `origin` alone (MultiExec lines are not recorded).
    /// `follow` is false on the alternate screen: the keys are for a full-screen program.
    pub fn track_input(
        &mut self,
        origin: SessionId,
        follow: bool,
        mut track: impl FnMut(&mut crate::logic::command_line::LineTracker) -> KeyEffect,
    ) -> Option<zeroize::Zeroizing<String>> {
        if !follow {
            return None;
        }
        let broadcast = self.multiexec.is_target(origin);
        let mut ran = None;
        for session in &mut self.sessions {
            let wanted = if broadcast {
                self.multiexec.includes(session.id)
            } else {
                session.id == origin
            };
            if !wanted || session.state.can_reconnect() {
                continue;
            }
            if let KeyEffect::Ran(line) = track(&mut session.complete.tracker)
                && !broadcast
            {
                session.complete.history.record(&line);
                ran = Some(line);
            }
        }
        ran
    }

    /// Ctrl+= / Ctrl+- for a session with its own font size (P-009): changes its zoom so
    /// the size stays in `range`. False if the session follows the Settings font size.
    pub fn zoom(&mut self, id: SessionId, step: f32, range: (f32, f32)) -> bool {
        let Some(session) = self.get_mut(id) else {
            return false;
        };
        let Some(own) = session
            .target
            .as_ref()
            .and_then(|t| t.look.font_size)
            .filter(|s| s.is_finite())
        else {
            return false;
        };
        let own = own.clamp(range.0, range.1);
        let next = (own + session.zoom + step).clamp(range.0, range.1);
        session.zoom = next - own;
        true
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
    pub fn open(&mut self, target: Target, config: TermConfig, place: Place) -> SessionId {
        let (id, link) = self.new_link();
        let terminal = Terminal::new(START_SIZE, config, link.clone());
        self.sessions.push(Session {
            id,
            label: format!("s{id}"),
            title: target.title(),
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
            pending_login: None,
            jump_refs: Vec::new(),
            hop: None,
            files: Default::default(),
            cwd_scan: None,
            enter_generation: Arc::default(),
            command_override: None,
            monitor: Default::default(),
            complete: Default::default(),
            tunnels: Vec::new(),
            pending_tunnels: Vec::new(),
            tunnels_due: false,
            macro_due: false,
            got_output: false,
            backoff: Default::default(),
            zoom: 0.0,
        });
        self.place(id, place);
        log::info!("session s{id}: opened");
        id
    }

    /// Puts sessions opened with [`Place::Later`] into tiled tabs of up to four panes
    /// (spec F1 "open a folder as tiled panes").
    pub fn tile(&mut self, ids: &[SessionId], window: WindowKey) {
        let free: Vec<SessionId> = ids
            .iter()
            .copied()
            .filter(|&id| self.get(id).is_some() && self.layout.tab_of(id).is_none())
            .collect();
        self.layout.open_tiled(&free, window);
    }

    /// Starts (or restarts) the SSH connection of a tab, with a snapshot of known hosts.
    /// `fresh` is a saved session's target and login, just read from the vault; without it
    /// the tab's own target is used (quick connect: no secrets).
    pub fn start(
        &mut self,
        id: SessionId,
        known_hosts: Vec<KnownHost>,
        fresh: Option<(Target, Login)>,
    ) {
        let runtime = self.runtime.clone();
        let ui = self.ui.clone();
        let Some(session) = self.get_mut(id) else {
            return;
        };
        let (mut target, login) = match fresh {
            Some((mut target, login)) => {
                if let Some(command) = &session.command_override {
                    target.on_login.command = Some(command.clone());
                    target.on_login.stay_open = false;
                    target.on_login.start_macro = None;
                }
                session.title = target.title();
                session.target = Some(target.clone());
                (target, login)
            }
            None => {
                let Some(target) = session.target.clone() else {
                    return;
                };
                let login = Login::direct(target.auth.plan());
                (target, login)
            }
        };
        if let Some(command) = &session.command_override {
            target.on_login.command = Some(command.clone());
            target.on_login.stay_open = false;
            target.on_login.start_macro = None;
        }
        let Login {
            plan,
            jumps,
            jump_refs,
            proxy,
        } = login;
        session.jump_refs = jump_refs;
        session.hop = None;
        let size = session.terminal.size();
        let params = ConnectParams {
            label: session.label.clone(),
            timeouts: target.timeouts(),
            allow_legacy: target.connection.allow_legacy,
            compression: target.connection.compression,
            on_login: target.login_actions(),
            host: target.host,
            port: target.port,
            user: target.user,
            auth: plan,
            term: "xterm-256color".to_string(),
            pty: pty_size(size),
            known_hosts,
            jumps,
            proxy,
        };
        let follow = target.files.follow_cwd && target.files.panel != shellf_core::FilePanel::Off;
        let cwd_scan = follow.then(|| {
            Arc::new(CwdScan {
                tracker: Mutex::new(shellf_sftp::CwdTracker::new()),
                ui: ui.clone(),
                id,
                probe_works: AtomicBool::new(false),
                last_probe: Mutex::new(None),
            })
        });
        session.cwd_scan = cwd_scan.clone();
        let sink = Arc::new(Sink {
            terminal: session.terminal.clone(),
            runtime: runtime.clone(),
            sync_timer: Arc::new(AtomicBool::new(false)),
            cwd: cwd_scan.clone(),
            first_output: AtomicBool::new(false),
            ui: ui.clone(),
            id,
        });
        session.macro_due = false;
        session.got_output = false;
        // A new connection: a new file panel connection and new tunnels.
        session.files = crate::files::TabFiles::default();
        session.monitor = Default::default();
        session.tunnels.clear();
        let (handle, mut events) = shellf_ssh::start(&runtime, params, sink);
        session.link.set_handle(Some(handle.clone()));
        session.handle = Some(handle);
        session.state = TabState::Connecting;
        session.close_note = None;
        session.pending_login = None;
        session.backoff.stop();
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
    pub fn open_demo(&mut self, title: String, config: TermConfig, output: Vec<u8>, place: Place) {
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
            pending_login: None,
            jump_refs: Vec::new(),
            hop: None,
            files: Default::default(),
            cwd_scan: None,
            enter_generation: Arc::default(),
            command_override: None,
            monitor: Default::default(),
            complete: Default::default(),
            tunnels: Vec::new(),
            pending_tunnels: Vec::new(),
            tunnels_due: false,
            macro_due: false,
            got_output: false,
            backoff: Default::default(),
            zoom: 0.0,
        });
        self.place(id, place);
    }

    fn place(&mut self, id: SessionId, place: Place) {
        match place {
            Place::NewTab(window) => {
                self.layout.open_tab(id, window);
            }
            Place::Split { at, axis } => {
                if self.layout.split(at, id, axis).is_err() {
                    // The tab is full (or gone): a new tab in the same window instead.
                    let window = self.layout.tab_of(at).map_or(MAIN_WINDOW, |t| t.window);
                    self.layout.open_tab(id, window);
                }
            }
            Place::Later => {}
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
            session.backoff.stop();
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

    /// Closes session `id` and removes its pane; a tab with no panes left closes.
    pub fn close_pane(&mut self, id: SessionId) -> Option<Removed> {
        let index = self.sessions.iter().position(|s| s.id == id)?;
        let session = self.sessions.remove(index);
        if let Some(handle) = &session.handle {
            handle.close();
        }
        session.link.set_handle(None);
        self.multiexec.forget(id);
        log::info!("session {}: pane closed", session.label);
        let removed = self.layout.remove(id);
        if let Some(window) = removed.map(|r| r.window)
            && let Some(next) = self.layout.focused(window)
        {
            self.set_active(next);
        }
        removed
    }

    /// The tab close button: closes every pane of tab `tab`.
    pub fn close_tab(&mut self, tab: TabId) {
        let panes = self
            .layout
            .tab(tab)
            .map(|t| t.root.panes())
            .unwrap_or_default();
        for id in panes {
            self.close_pane(id);
        }
    }

    /// Keyboard input, paste and mouse reports. Nothing reaches a session while locked.
    pub fn send_input(&self, id: SessionId, bytes: Vec<u8>) {
        if self.locked {
            return;
        }
        let enter = bytes.iter().any(|b| *b == b'\r' || *b == b'\n');
        if let Some(handle) = self.get(id).and_then(|s| s.handle.as_ref()) {
            handle.send(bytes);
        }
        if enter {
            self.after_enter(id);
        }
    }

    /// A command was (probably) run: find the shell's folder again and re-read the SSH
    /// browser's folder a few times while the command works (decision 196). Every Enter
    /// starts over; only the latest one's checks run.
    fn after_enter(&self, id: SessionId) {
        let Some(s) = self.get(id) else {
            return;
        };
        if s.state != TabState::Connected {
            return;
        }
        let Some(handle) = s.handle.clone() else {
            return;
        };
        let scan = s.cwd_scan.clone();
        if scan.is_none() && s.files.remote.is_none() {
            return;
        }
        let counter = s.enter_generation.clone();
        let generation = counter.fetch_add(1, Ordering::SeqCst) + 1;
        let ui = self.ui.clone();
        self.runtime.spawn(async move {
            // Waits before each round: quick for `cd`, later ones for slower commands
            // (an unzip, a build) that create or delete files.
            for (round, wait_ms) in [300u64, 1200, 2500].into_iter().enumerate() {
                tokio::time::sleep(std::time::Duration::from_millis(wait_ms)).await;
                if counter.load(Ordering::SeqCst) != generation {
                    return;
                }
                if let Some(scan) = &scan
                    && round < 2
                    && !scan.saw_osc7()
                    && let Some(dir) = probe_cwd(&handle).await
                {
                    scan.probe_works.store(true, Ordering::Relaxed);
                    let changed = scan
                        .last_probe
                        .lock()
                        .map(|mut last| {
                            let changed = last.as_deref() != Some(dir.as_str());
                            *last = Some(dir.clone());
                            changed
                        })
                        .unwrap_or(true);
                    if changed {
                        let _ =
                            ui.unbounded_send(UiMsg::Cwd(id, shellf_sftp::CwdReport::Path(dir)));
                    }
                }
                if ui.unbounded_send(UiMsg::FilesStale(id)).is_err() {
                    return;
                }
            }
        });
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

    /// The app locked: cancel every open prompt; with `disconnect`, close every session.
    pub fn lock(&mut self, disconnect: bool) {
        self.locked = true;
        for session in &mut self.sessions {
            session.cancel_prompts();
            // A start macro never runs into a locked app (it would type unseen).
            session.macro_due = false;
            // Remote monitoring figures are machine data: gone on lock (decision 141).
            session.monitor = Default::default();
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

    /// The prompt's "Save in the vault" was ticked: keep this password until the login
    /// worked (then [`FollowUp::SaveLogin`]) or failed (then it is wiped).
    pub fn remember_login(&mut self, id: SessionId, password: SecretString) {
        if let Some(session) = self.get_mut(id) {
            session.pending_login = Some(password);
        }
    }

    /// The password of saved session `saved` is now in the vault.
    pub fn mark_password_saved(&mut self, saved: shellf_core::SessionId) {
        for session in &mut self.sessions {
            if let Some(target) = session.target.as_mut()
                && let Some(r) = target.saved.as_mut()
                && r.id == saved
            {
                r.has_saved_password = true;
            }
        }
    }

    /// Esc on the "Reconnecting in N s" banner. Returns true if a retry was waiting.
    pub fn stop_retry(&mut self, id: SessionId) -> bool {
        let Some(session) = self.get_mut(id) else {
            return false;
        };
        let waiting = session.backoff.is_waiting();
        session.backoff.stop();
        if waiting {
            log::info!("session {}: auto-reconnect stopped", session.label);
        }
        waiting
    }

    /// The auto-reconnect timer ticked: `Some(true)` when the retry should start now,
    /// `Some(false)` while it still waits, `None` when nothing waits any more.
    pub fn retry_tick(&mut self, id: SessionId) -> Option<bool> {
        let locked = self.locked;
        let session = self.get_mut(id)?;
        if !session.backoff.is_waiting() || !session.state.can_reconnect() {
            return None;
        }
        if locked {
            // Nothing connects for the user while locked; try again after the unlock.
            return Some(false);
        }
        Some(session.backoff.take_due(std::time::Instant::now()))
    }

    /// Applies one message from the session threads. Returns work for the UI thread: a host
    /// key to save, a login to save, a saved passphrase to send, a retry to time, tunnels to
    /// start.
    pub fn apply(&mut self, message: UiMsg) -> Vec<FollowUp> {
        let mut out: Vec<FollowUp> = self.apply_one(message).into_iter().collect();
        for session in &mut self.sessions {
            if std::mem::take(&mut session.tunnels_due)
                && let Some(saved) = session.saved_id()
            {
                out.push(FollowUp::StartTunnels {
                    id: session.id,
                    saved,
                    manual: std::mem::take(&mut session.pending_tunnels),
                });
            }
            if session.macro_due
                && session.got_output
                && session.state == TabState::Connected
                && !self.locked
            {
                session.macro_due = false;
                if let Some(start_macro) =
                    session.target.as_ref().and_then(|t| t.on_login.start_macro)
                {
                    out.push(FollowUp::StartMacro {
                        id: session.id,
                        start_macro,
                    });
                }
            }
        }
        out
    }

    fn apply_one(&mut self, message: UiMsg) -> Option<FollowUp> {
        let locked = self.locked;
        match message {
            UiMsg::Wake => None,
            UiMsg::Title(id, title) => {
                if let Some(s) = self.get_mut(id) {
                    s.remote_title = title.filter(|t| !t.trim().is_empty());
                }
                None
            }
            UiMsg::Monitor(id, generation, msg) => {
                if let Some(s) = self.get_mut(id) {
                    s.monitor.apply(generation, msg);
                }
                None
            }
            UiMsg::Commands(id, names) => {
                if let Some(s) = self.get_mut(id) {
                    s.complete.set_commands(names);
                }
                None
            }
            UiMsg::FirstOutput(id) => {
                if let Some(s) = self.get_mut(id) {
                    s.got_output = true;
                }
                None
            }
            UiMsg::FilesStale(id) => {
                if let Some(s) = self.get_mut(id) {
                    s.files.stale = true;
                }
                None
            }
            UiMsg::Cwd(id, report) => {
                if let Some(s) = self.get_mut(id) {
                    s.files.reported = Some(report);
                }
                None
            }
            UiMsg::Bell(id) => {
                // A pane on screen in some window has been looked at.
                let shown = self.layout.is_visible(id)
                    && self.layout.tab_of(id).is_some_and(|t| t.focused == id);
                if let Some(s) = self.get_mut(id)
                    && !shown
                {
                    s.bell = true;
                }
                None
            }
            UiMsg::Event(id, event) => {
                let next_dialog = self.next_dialog;
                let session = self.get_mut(id)?;
                let mut used_dialog_id = false;
                let follow_up = match event {
                    Event::Status(status) => {
                        session.state = match status {
                            Status::Connecting => TabState::Connecting,
                            Status::Authenticating => TabState::Authenticating,
                            Status::Connected => TabState::Connected,
                        };
                        log::info!("session {}: {}", session.label, session.state.word());
                        if status == Status::Connected {
                            session.backoff.connected(std::time::Instant::now());
                            // The server accepted the password: now it may be saved.
                            session.tunnels_due = true;
                            session.macro_due = session
                                .target
                                .as_ref()
                                .is_some_and(|t| t.on_login.start_macro.is_some());
                            match (session.pending_login.take(), session.saved_id()) {
                                (Some(password), Some(saved)) => {
                                    Some(FollowUp::SaveLogin { saved, password })
                                }
                                _ => None,
                            }
                        } else {
                            None
                        }
                    }
                    Event::Prompt(Prompt::KeyPassphrase {
                        retry: false,
                        reply,
                        ..
                    }) if !locked
                        && session
                            .prompt_saved()
                            .is_some_and(|s| s.has_saved_passphrase) =>
                    {
                        // Answered from the vault on a background thread (decision 063).
                        session
                            .prompt_saved()
                            .map(|saved| FollowUp::SavedPassphrase {
                                saved: saved.id,
                                reply,
                            })
                    }
                    Event::Hop(name) => {
                        session.hop = name.map(|name| {
                            let index = session.hop.as_ref().map_or(0, |(i, _)| i + 1);
                            (index, name)
                        });
                        None
                    }
                    Event::Prompt(prompt) => {
                        if matches!(prompt, Prompt::Password { .. }) {
                            // A new question (for example after a wrong password): a copy kept
                            // for saving belongs to the old answer.
                            session.pending_login = None;
                        }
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
                    Event::NewHostKey(known) => Some(FollowUp::Trusted(known)),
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
                        // Closed by shellf itself ("disconnect on lock"): never retried.
                        let by_lock = session.close_note.is_some();
                        // How far this attempt got (decision 066).
                        let reached = match session.state {
                            TabState::Connected => Reached::Connected,
                            TabState::Authenticating => Reached::Authenticating,
                            _ => Reached::Connecting,
                        };
                        session.state = TabState::Disconnected {
                            reason: session
                                .close_note
                                .take()
                                .map_or_else(|| reason.to_string(), str::to_string),
                        };
                        session.handle = None;
                        session.link.set_handle(None);
                        session.cancel_prompts();
                        let wanted = session
                            .target
                            .as_ref()
                            .is_some_and(|t| t.keys.auto_reconnect);
                        let now = std::time::Instant::now();
                        if wanted && !by_lock && should_retry(reached, end_kind(&reason)) {
                            let due = session.backoff.schedule(now);
                            let secs = due.saturating_duration_since(now).as_secs();
                            log::info!(
                                "session {}: auto-reconnect in about {secs} s",
                                session.label
                            );
                            Some(FollowUp::RetryScheduled(id))
                        } else {
                            session.backoff.ended(now);
                            None
                        }
                    }
                };
                if used_dialog_id {
                    self.next_dialog += 1;
                }
                follow_up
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

/// Whether the password prompt of saved session `saved` offers to keep the typed password.
/// "Replace" (and "The saved password was not accepted") only when the try that failed
/// really used the saved password.
fn save_offer(saved: Option<SavedRef>, saved_rejected: bool) -> SaveOffer {
    match saved {
        Some(saved) if saved.password_auth && !saved.has_saved_password => SaveOffer::Save,
        Some(saved) if saved.password_auth && saved_rejected => SaveOffer::Replace,
        _ => SaveOffer::No,
    }
}

/// The kind of close reason, for auto-reconnect.
fn end_kind(reason: &shellf_ssh::CloseReason) -> crate::logic::reconnect::EndKind {
    use crate::logic::reconnect::EndKind as K;
    use shellf_ssh::CloseReason as R;
    match reason {
        R::Exited => K::Exited,
        R::ByUser => K::ByUser,
        R::AuthFailed(_) => K::AuthFailed,
        R::HostKeyRejected | R::HostKeyChanged => K::HostKey,
        R::Timeout => K::Timeout,
        // A finished login command is like an exited shell.
        R::LoginTimeout => K::LoginTimeout,
        R::CommandExited(_) => K::Exited,
        R::Network(_) => K::Network,
        // A proxy that refuses needs the user to change something.
        R::Proxy(_) => K::Other,
        R::Jump { reason, .. } => end_kind(reason),
        R::Other(_) => K::Other,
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
        R::Proxy(_) => "proxy error",
        R::Jump { .. } => "jump host failed",
        R::Other(_) => "other",
    }
}
