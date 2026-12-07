//! Shared state of the running app, handed to every view as `Rc<Services>`.
//!
//! The unlocked vault lives only in [`Services::vault`] (one [`Slot`]); views keep at most
//! its generation number. Locking clears the slot, which drops the vault and wipes its keys,
//! and cancels every unlock attempt in flight through [`Services::gate`].

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use futures::StreamExt as _;
use gpui::{App, AppContext as _, Entity, Task};
use shellf_core::paths::DataDir;
use shellf_core::settings::Settings;
use shellf_core::{KnownHost, VaultData};
use shellf_vault::{UnlockGuard, UnlockedVault, VaultStore, VaultWriter};

use crate::logic::gate::AttemptGate;
use crate::logic::panes::{Axis, MAIN_WINDOW, WindowKey};
use crate::logic::sequencer::Sequencer;
use crate::logic::slot::{Generation, Slot};
use crate::sessions::{FollowUp, Place, SessionId, SessionManager, Target, UiMsg};

/// Views observe this entity; it is notified after every saved vault edit, after unlock and
/// on lock, so views that show vault data (the sidebar) re-read or wipe it. Carries no data.
pub struct VaultChanged;

/// Views observe this entity; it is notified whenever any session changed (new output,
/// status, prompts). Carries no data.
pub struct SessionsChanged;

/// The root view observes this entity: a detached window asked to lock the app (its Lock
/// shortcut). Carries no data.
pub struct LockRequest;

/// Everything the views share.
pub struct Services {
    pub data_dir: DataDir,
    pub store: VaultStore,
    /// The single vault writer thread (threading rule 6). Shared with background tasks so
    /// [`Services::edit_vault`] can queue a save while it still holds the vault.
    pub writer: Arc<VaultWriter>,
    /// The one place the unlocked vault lives.
    pub vault: Arc<Slot<UnlockedVault>>,
    /// A vault with a new master password while it is being saved (M0 review N-A): kept
    /// here, not in a local, so a lock wipes it too. See [`Services::clear_vaults`].
    pub pending_vault: Arc<Slot<UnlockedVault>>,
    /// Unlock attempts in flight; a lock cancels them.
    pub gate: RefCell<AttemptGate>,
    /// Current settings; saved with [`Services::save_settings`].
    pub settings: RefCell<Settings>,
    /// The wrong-password counter (decision 008), shared by the unlock screen and Settings.
    /// `None` until `unlock-guard.toml` has been read.
    guard: RefCell<Option<UnlockGuard>>,
    /// Cold start time, set once the first lock-screen frame has been drawn.
    pub cold_start_ms: Cell<Option<u64>>,
    /// `--stress-tabs N`.
    pub stress_tabs: Option<usize>,
    settings_saves: Arc<Sequencer>,
    guard_saves: Arc<Sequencer>,
    /// The tokio runtime for SSH sessions (2 named worker threads). Only kept alive here:
    /// the session manager holds its handle, and dropping it stops every session.
    _runtime: tokio::runtime::Runtime,
    /// Every session; survives locks (decision 044).
    pub sessions: RefCell<SessionManager>,
    /// Notified when sessions change.
    pub sessions_changed: Entity<SessionsChanged>,
    /// The connected pane the pointer last moved over in the main window, with the focused
    /// pane at that time: the SSH browser shows it until the focus moves (feedback).
    pub browser_hover: Cell<Option<(SessionId, Option<SessionId>)>>,
    /// Notified when the vault's contents change (see [`VaultChanged`]).
    pub vault_changed: Entity<VaultChanged>,
    /// Built-in and user themes (spec F11). No machine data, so it survives locks.
    pub themes: RefCell<shellf_themes::ThemeRegistry>,
    /// Keyword highlighting (spec F12); user sets only while unlocked.
    pub highlight: RefCell<crate::highlighting::HighlightState>,
    /// The generation of the unlocked vault while unlocked, for saving known hosts.
    unlocked: Cell<Option<Generation>>,
    /// The vault was opened at least once since the app started: after a lock, the
    /// Windows account unlock (decision 144) waits for a click instead of running by itself.
    pub unlocked_once: Cell<bool>,
    /// A master password change is running. Shared with the background tasks: every vault
    /// edit checks it while it holds the vault, so no edit of the old vault is saved after
    /// the new one (decision 057). Trusted host keys wait in `pending_known_hosts` meanwhile.
    /// Keys trusted while locked wait there too (in memory only) until the next unlock.
    vault_busy: Arc<AtomicBool>,
    pending_known_hosts: RefCell<Vec<KnownHost>>,
    /// Passwords accepted with "Save in the vault" while a password change ran: kept in
    /// memory only (zeroized on drop), saved after the change, wiped on lock.
    pending_logins: RefCell<Vec<(shellf_core::SessionId, shellf_core::SecretString)>>,
    /// Detached tab windows (spec F4). They close when the app locks (hard rule 6).
    pub windows: RefCell<Vec<(WindowKey, gpui::AnyWindowHandle)>>,
    next_window: Cell<WindowKey>,
    /// Notified when a detached window asks to lock.
    pub lock_request: Entity<LockRequest>,
    /// File panel uploads and downloads (spec F6), on the tokio runtime.
    pub transfers: shellf_sftp::TransferQueue,
    /// Status checks (spec F14) on the same runtime.
    pub status: Rc<crate::status::StatusService>,
    /// AI access for Claude Code through `shellf.exe mcp` (decision 195).
    pub ai: Rc<crate::ai_access::AiAccessService>,
    /// Macro recording and replay (spec F8).
    pub macros: crate::macros::MacroState,
}

impl Services {
    pub fn new(
        data_dir: DataDir,
        store: VaultStore,
        settings: Settings,
        stress_tabs: Option<usize>,
        cx: &mut App,
    ) -> anyhow::Result<Rc<Self>> {
        let writer = Arc::new(VaultWriter::spawn(store.clone()));
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("shellf-ssh")
            .enable_all()
            .build()?;
        let (ui_tx, ui_rx) = futures::channel::mpsc::unbounded();
        let transfers = shellf_sftp::TransferQueue::new(runtime.handle());
        let sessions = RefCell::new(SessionManager::new(runtime.handle().clone(), ui_tx));
        let status = crate::status::StatusService::new(runtime.handle(), cx);
        let ai = crate::ai_access::AiAccessService::new(cx);
        let sessions_changed = cx.new(|_| SessionsChanged);
        let vault_changed = cx.new(|_| VaultChanged);
        let lock_request = cx.new(|_| LockRequest);
        let services = Rc::new(Self {
            data_dir,
            store,
            writer,
            vault: Arc::new(Slot::new()),
            pending_vault: Arc::new(Slot::new()),
            gate: RefCell::new(AttemptGate::new()),
            settings: RefCell::new(settings),
            guard: RefCell::new(None),
            cold_start_ms: Cell::new(None),
            stress_tabs,
            settings_saves: Arc::new(Sequencer::new()),
            guard_saves: Arc::new(Sequencer::new()),
            _runtime: runtime,
            sessions,
            sessions_changed,
            browser_hover: Cell::new(None),
            vault_changed,
            themes: RefCell::new(shellf_themes::ThemeRegistry::builtin()),
            highlight: RefCell::new(Default::default()),
            unlocked: Cell::new(None),
            unlocked_once: Cell::new(false),
            vault_busy: Arc::new(AtomicBool::new(false)),
            pending_known_hosts: RefCell::new(Vec::new()),
            pending_logins: RefCell::new(Vec::new()),
            windows: RefCell::new(Vec::new()),
            next_window: Cell::new(MAIN_WINDOW + 1),
            lock_request,
            transfers,
            status,
            ai,
            macros: Default::default(),
        });
        crate::status::StatusService::attach(&services, cx);
        crate::ai_access::AiAccessService::attach(&services, cx);
        services.clone().start_pump(ui_rx, cx);
        services.apply_window_style();
        services.load_user_themes(cx);
        services.warm_highlight(cx);
        Ok(services)
    }

    /// The one UI-thread task that applies session messages. It drains everything queued,
    /// then notifies the views once (wake-ups are coalesced).
    fn start_pump(
        self: Rc<Self>,
        mut rx: futures::channel::mpsc::UnboundedReceiver<UiMsg>,
        cx: &mut App,
    ) {
        cx.spawn(async move |cx| {
            while let Some(first) = rx.next().await {
                let mut batch = vec![first];
                while let Ok(more) = rx.try_recv() {
                    batch.push(more);
                }
                let applied = cx.update(|cx| {
                    let mut follow_ups = Vec::new();
                    {
                        let mut sessions = self.sessions.borrow_mut();
                        for message in batch {
                            follow_ups.extend(sessions.apply(message));
                        }
                    }
                    let mut trusted = Vec::new();
                    for follow_up in follow_ups {
                        match follow_up {
                            FollowUp::Trusted(known) => trusted.push(known),
                            FollowUp::SaveLogin { saved, password } => {
                                self.save_login(saved, password, cx)
                            }
                            FollowUp::SavedPassphrase { saved, reply } => {
                                self.send_saved_passphrase(saved, reply, cx)
                            }
                            FollowUp::RetryScheduled(id) => self.start_retry_timer(id, cx),
                            FollowUp::StartTunnels { id, saved, manual } => {
                                self.start_tunnels(id, saved, manual, cx)
                            }
                            FollowUp::StartMacro { id, start_macro } => {
                                self.run_saved_macro(start_macro, vec![id], cx)
                            }
                        }
                    }
                    if !trusted.is_empty() {
                        self.save_known_hosts(trusted, cx);
                    }
                    self.notify_sessions(cx);
                });
                if applied.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Tells the views that sessions changed.
    pub fn notify_sessions(&self, cx: &mut App) {
        self.sessions_changed.update(cx, |_, cx| cx.notify());
    }

    /// Terminal options from the settings, for a tab with no look of its own (see
    /// `appearance.rs` for themes).
    pub fn term_config(&self) -> shellf_term::TermConfig {
        self.term_config_for(None)
    }

    /// Tells the views that the vault's contents changed (or it locked or unlocked).
    pub fn notify_vault(&self, cx: &mut App) {
        self.vault_changed.update(cx, |_, cx| cx.notify());
    }

    /// True while the vault is unlocked.
    pub fn is_unlocked(&self) -> bool {
        self.unlocked.get().is_some()
    }

    /// The vault was unlocked (generation `generation`): sessions take input again.
    pub fn on_unlock(self: &Rc<Self>, generation: Generation, cx: &mut App) {
        self.unlocked.set(Some(generation));
        self.unlocked_once.set(true);
        self.sessions.borrow_mut().unlock();
        self.load_highlight_sets(cx);
        self.notify_vault(cx);
    }

    /// The app locks: no input reaches sessions, open prompts are cancelled, and with
    /// "Disconnect SSH sessions when shellf locks" every session is closed.
    pub fn on_lock(&self, cx: &mut App) {
        self.unlocked.set(None);
        // Wiped (zeroized) now: they may only wait in memory while unlocked.
        self.pending_logins.borrow_mut().clear();
        // A recording may hold a typed password: wiped, never saved while locked.
        self.cancel_recording();
        self.stop_macro(cx);
        self.clear_highlight();
        self.status.pause(cx);
        self.ai.switch_off(cx);
        let disconnect = self.settings.borrow().disconnect_on_lock;
        self.close_detached_windows(cx);
        self.sessions.borrow_mut().lock(disconnect);
        self.notify_sessions(cx);
        self.notify_vault(cx);
    }

    /// A key for a new detached window.
    pub fn new_window_key(&self) -> WindowKey {
        let key = self.next_window.get();
        self.next_window.set(key + 1);
        key
    }

    /// Hard rule 6: on lock every detached window closes at once and its tabs go back to
    /// the main window, which shows only the unlock screen.
    pub fn close_detached_windows(&self, cx: &mut App) {
        let windows = std::mem::take(&mut *self.windows.borrow_mut());
        for (key, handle) in windows {
            self.sessions.borrow_mut().return_to_main(key);
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
    }

    /// A detached window closed (its close button or its last tab left).
    pub fn forget_window(&self, key: WindowKey) {
        self.windows.borrow_mut().retain(|(k, _)| *k != key);
        self.sessions.borrow_mut().return_to_main(key);
    }

    /// A copy of the vault's known hosts, read on a background thread.
    pub fn known_hosts(&self, cx: &App) -> Task<Option<Vec<KnownHost>>> {
        self.read_vault(|data| data.known_hosts.clone(), cx)
    }

    /// Reads from the unlocked vault on a background thread (threading rule 1). `None` if
    /// it is locked. Copy out only what the caller needs: anything copied must be wiped when
    /// the app locks (hard rule 5), and secrets only where a connection needs them.
    /// The session the SSH browser shows: the hovered connected pane (see
    /// [`Services::browser_hover`]) while the focus has not moved, else the focused pane.
    pub fn browser_session(&self) -> Option<SessionId> {
        let sessions = self.sessions.borrow();
        let active = sessions.active_id();
        match self.browser_hover.get() {
            Some((hovered, focused_then))
                if focused_then == active
                    && sessions
                        .get(hovered)
                        .is_some_and(|s| s.state == crate::logic::tabs::TabState::Connected) =>
            {
                Some(hovered)
            }
            _ => active,
        }
    }

    pub fn read_vault<R: Send + 'static>(
        &self,
        read: impl FnOnce(&VaultData) -> R + Send + 'static,
        cx: &App,
    ) -> Task<Option<R>> {
        let slot = self.vault.clone();
        let generation = self.unlocked.get();
        cx.background_spawn(async move { slot.with(generation?, |v| read(v.data())) })
    }

    /// Changes the vault on a background thread, seals it and queues the save, then
    /// notifies [`Services::vault_changed`]. Resolves to the closure's result, or to plain
    /// words for the screen. The edit, the seal and the queueing all happen while the vault
    /// is held, so saves reach the disk in the order the edits were made.
    pub fn edit_vault<R: Send + 'static>(
        self: &Rc<Self>,
        edit: impl FnOnce(&mut VaultData) -> R + Send + 'static,
        cx: &mut App,
    ) -> Task<Result<R, String>> {
        let Some(generation) = self.unlocked.get() else {
            return Task::ready(Err("The vault is locked.".to_string()));
        };
        if self.is_vault_busy() {
            return Task::ready(Err(EditFailure::Busy.into_message()));
        }
        let task = self.edit_vault_at(generation, edit, cx);
        cx.spawn(async move |_| task.await.map_err(EditFailure::into_message))
    }

    fn is_vault_busy(&self) -> bool {
        self.vault_busy.load(Ordering::SeqCst)
    }

    fn edit_vault_at<R: Send + 'static>(
        self: &Rc<Self>,
        generation: Generation,
        edit: impl FnOnce(&mut VaultData) -> R + Send + 'static,
        cx: &mut App,
    ) -> Task<Result<R, EditFailure>> {
        let services = self.clone();
        let slot = self.vault.clone();
        let writer = self.writer.clone();
        let busy = self.vault_busy.clone();
        cx.spawn(async move |cx| {
            let queued = cx
                .background_spawn(async move {
                    slot.with(generation, |v| {
                        // Checked while the vault is held: a password change that started
                        // before this point gets nothing from this edit (decision 057).
                        if busy.load(Ordering::SeqCst) {
                            return Err(EditFailure::Busy);
                        }
                        let out = edit(v.data_mut());
                        v.seal()
                            .map(|sealed| {
                                let done =
                                    writer.save(sealed, shellf_vault::BackupPolicy::KeepPrevious);
                                (out, done)
                            })
                            .map_err(|err| EditFailure::Failed(crate::ui::plain_vault_error(&err)))
                    })
                })
                .await;
            let result = match queued {
                None => Err(EditFailure::Locked),
                Some(Err(failure)) => Err(failure),
                Some(Ok((out, done))) => match done.await {
                    Ok(Ok(())) => Ok(out),
                    Ok(Err(err)) => Err(EditFailure::Failed(crate::ui::plain_vault_error(&err))),
                    Err(_) => Err(EditFailure::Failed("The vault writer stopped.".to_string())),
                },
            };
            if result.is_ok() {
                let _ = cx.update(|cx| services.notify_vault(cx));
            }
            result
        })
    }

    /// Opens a saved session in a new tab and connects at once with its saved login
    /// (decision 062). The vault is read on a background thread; the tab keeps no secret.
    pub fn open_saved(self: &Rc<Self>, saved: shellf_core::SessionId, cx: &mut App) {
        self.open_saved_at(saved, Place::NewTab(MAIN_WINDOW), cx);
    }

    /// Like [`Self::open_saved`], with the new pane at `place` ("Open in split").
    pub fn open_saved_at(
        self: &Rc<Self>,
        saved: shellf_core::SessionId,
        place: Place,
        cx: &mut App,
    ) {
        let read = self.read_vault(
            move |data| Target::from_vault(data, saved).map(|(target, _login)| target),
            cx,
        );
        let services = self.clone();
        cx.spawn(async move |cx| match read.await {
            Some(Some(target)) => {
                let _ = cx.update(|cx| {
                    services.connect_at(target, place, cx);
                    services.note_opened(saved, cx);
                });
            }
            Some(None) => log::warn!("a saved session could not be opened: it no longer exists"),
            None => log::info!("a saved session was not opened: the vault is locked"),
        })
        .detach();
    }

    /// Records a command run in saved session `saved` in the vault's history for
    /// autocomplete (decision 161). The line moves into the edit and is wiped after it.
    pub fn record_command(
        self: &Rc<Self>,
        saved: shellf_core::SessionId,
        line: zeroize::Zeroizing<String>,
        cx: &mut App,
    ) {
        let edit = self.edit_vault(move |data| data.record_command(saved, &line), cx);
        cx.spawn(async move |_| {
            if edit.await.is_err() {
                log::info!("a command line was not added to the vault history (locked or busy)");
            }
        })
        .detach();
    }

    /// Remembers in the vault that `saved` was opened (home screen's recent sessions).
    fn note_opened(self: &Rc<Self>, saved: shellf_core::SessionId, cx: &mut App) {
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        self.edit_vault(move |data| data.note_opened(saved, at), cx)
            .detach();
    }

    /// A tab logged in: starts its saved session's "with the session" tunnels and the ones
    /// started by hand while it connected (spec F7). The vault is read off the UI thread.
    fn start_tunnels(
        self: &Rc<Self>,
        id: SessionId,
        saved: shellf_core::SessionId,
        manual: Vec<shellf_core::TunnelId>,
        cx: &mut App,
    ) {
        let read = self.read_vault(
            move |data| {
                data.tunnels
                    .iter()
                    .filter(|t| t.session == saved && (t.auto_start || manual.contains(&t.id)))
                    .map(|t| (t.id, tunnel_spec(t)))
                    .collect::<Vec<_>>()
            },
            cx,
        );
        let services = self.clone();
        cx.spawn(async move |cx| {
            let Some(tunnels) = read.await else {
                return;
            };
            if tunnels.is_empty() {
                return;
            }
            let _ = cx.update(|cx| {
                {
                    let mut sessions = services.sessions.borrow_mut();
                    for (tunnel, spec) in tunnels {
                        sessions.start_tunnel(id, tunnel, spec);
                    }
                }
                services.notify_sessions(cx);
            });
        })
        .detach();
    }

    /// Starts a saved tunnel by hand: on an open tab of its session, or in a new tab of it.
    pub fn start_saved_tunnel(self: &Rc<Self>, tunnel: shellf_core::TunnelId, cx: &mut App) {
        let read = self.read_vault(
            move |data| {
                let t = data.tunnels.iter().find(|t| t.id == tunnel)?;
                let target = Target::from_vault(data, t.session).map(|(target, _)| target);
                Some((t.session, tunnel_spec(t), target))
            },
            cx,
        );
        let services = self.clone();
        cx.spawn(async move |cx| {
            let Some(Some((saved, spec, target))) = read.await else {
                return;
            };
            let _ = cx.update(|cx| {
                let live = services.sessions.borrow().live_tab_of(saved);
                if let Some(id) = live {
                    services
                        .sessions
                        .borrow_mut()
                        .start_tunnel(id, tunnel, spec);
                    services.notify_sessions(cx);
                    return;
                }
                let Some(target) = target else {
                    log::warn!("a tunnel's session no longer exists");
                    return;
                };
                let config = services.term_config_for(Some(&target.look));
                let id = {
                    let mut sessions = services.sessions.borrow_mut();
                    let id = sessions.open(target, config, Place::NewTab(MAIN_WINDOW));
                    if let Some(s) = sessions.get_mut(id) {
                        s.pending_tunnels.push(tunnel);
                    }
                    id
                };
                services.notify_sessions(cx);
                services.start_session(id, cx);
            });
        })
        .detach();
    }

    /// Opens saved sessions as tiled panes, up to four per tab (spec F1 "open a folder as
    /// tiled panes"). One vault read for all of them, on a background thread.
    pub fn open_saved_tiled(self: &Rc<Self>, saved: Vec<shellf_core::SessionId>, cx: &mut App) {
        let read = self.read_vault(
            move |data| {
                saved
                    .iter()
                    .filter_map(|&id| Target::from_vault(data, id).map(|(target, _login)| target))
                    .collect::<Vec<_>>()
            },
            cx,
        );
        let services = self.clone();
        cx.spawn(async move |cx| match read.await {
            Some(targets) => {
                let _ = cx.update(|cx| {
                    let ids: Vec<SessionId> = targets
                        .into_iter()
                        .map(|target| {
                            let config = services.term_config_for(Some(&target.look));
                            services
                                .sessions
                                .borrow_mut()
                                .open(target, config, Place::Later)
                        })
                        .collect();
                    services.sessions.borrow_mut().tile(&ids, MAIN_WINDOW);
                    services.notify_sessions(cx);
                    for id in ids {
                        services.start_session(id, cx);
                    }
                });
            }
            None => log::info!("saved sessions were not opened: the vault is locked"),
        })
        .detach();
    }

    /// Opens a tab and connects (quick connect or the connect form).
    pub fn connect(self: &Rc<Self>, target: Target, cx: &mut App) {
        self.connect_at(target, Place::NewTab(MAIN_WINDOW), cx);
    }

    /// Opens a pane at `place` and connects.
    pub fn connect_at(self: &Rc<Self>, target: Target, place: Place, cx: &mut App) {
        let config = self.term_config_for(Some(&target.look));
        let id = self.sessions.borrow_mut().open(target, config, place);
        self.notify_sessions(cx);
        self.start_session(id, cx);
    }

    /// Double-click on a file in the SSH browser (decision 196): a new connection to the
    /// same machine runs `vim` on the file, in a window of its own. Quitting vim ends it.
    pub fn open_in_editor(self: &Rc<Self>, from: SessionId, path: &str, cx: &mut App) {
        let Some(mut target) = self
            .sessions
            .borrow()
            .get(from)
            .and_then(|s| s.target.clone())
        else {
            return;
        };
        let file = path.rsplit('/').next().unwrap_or(path).to_owned();
        // vim if the server has it, else vi; the path is one quoted word.
        let command = format!(
            "sh -c 'if command -v vim >/dev/null 2>&1; then exec vim -- \"$1\"; else exec vi -- \"$1\"; fi' sh {}",
            shellf_mcp::template::quote(path)
        );
        target.on_login.command = Some(command.clone());
        target.on_login.stay_open = false;
        target.on_login.start_macro = None;
        target.name = Some(format!("vim {file}"));
        let config = self.term_config_for(Some(&target.look));
        let id = self
            .sessions
            .borrow_mut()
            .open(target, config, Place::NewTab(MAIN_WINDOW));
        if let Some(s) = self.sessions.borrow_mut().get_mut(id) {
            s.command_override = Some(command);
        }
        let tab = self.sessions.borrow().layout().tab_of(id).map(|t| t.id);
        self.notify_sessions(cx);
        self.start_session(id, cx);
        if let Some(tab) = tab {
            crate::ui::detached::open(self.clone(), tab, cx);
        }
    }

    /// Split right / split down (Ctrl+Shift+D / Ctrl+Shift+E): a new session to the same
    /// machine beside the focused pane of `window`. A saved session reads its login again
    /// from the vault; a quick-connect one reuses its target (it holds no secret). Returns
    /// false if there is no pane to split or its tab already has four panes.
    pub fn split_focused(self: &Rc<Self>, window: WindowKey, axis: Axis, cx: &mut App) -> bool {
        let (at, target, title) = {
            let sessions = self.sessions.borrow();
            let Some(at) = sessions.focused_in(window) else {
                return false;
            };
            if !sessions.layout().can_split(at) {
                return false;
            }
            let Some(session) = sessions.get(at) else {
                return false;
            };
            (at, session.target.clone(), session.title.clone())
        };
        let place = Place::Split { at, axis };
        match target {
            Some(target) => self.connect_at(target, place, cx),
            None => {
                // A demo terminal (`--stress-tabs`): another demo pane.
                let pattern = crate::logic::stress::ansi_pattern(
                    at,
                    crate::logic::stress::GRID_ROWS,
                    crate::logic::stress::GRID_COLS,
                );
                self.sessions
                    .borrow_mut()
                    .open_demo(title, self.term_config(), pattern, place);
                self.notify_sessions(cx);
            }
        }
        true
    }

    /// R on a disconnected tab: reconnect with the same parameters.
    pub fn reconnect(self: &Rc<Self>, id: SessionId, cx: &mut App) {
        if self.sessions.borrow_mut().prepare_reconnect(id) {
            self.notify_sessions(cx);
            self.start_session(id, cx);
        }
    }

    fn start_session(self: &Rc<Self>, id: SessionId, cx: &mut App) {
        // A saved session reads its target and login again at every (re)connect, so the tab
        // never keeps a secret (decision 063) and edits apply on the next reconnect.
        let saved = self.sessions.borrow().get(id).and_then(|s| s.saved_id());
        let snapshot = self.read_vault(
            move |data| {
                let fresh = saved.map(|saved| Target::from_vault(data, saved));
                // The saved session's command history, for autocomplete (decision 161).
                let history = saved.and_then(|saved| data.command_history(saved).cloned());
                (data.known_hosts.clone(), fresh, history)
            },
            cx,
        );
        let services = self.clone();
        cx.spawn(async move |cx| {
            let Some((known_hosts, fresh, history)) = snapshot.await else {
                log::warn!("session s{id}: not started, the vault is locked");
                let _ = cx.update(|cx| {
                    services
                        .sessions
                        .borrow_mut()
                        .mark_closed(id, "shellf locked before the session could start.");
                    services.notify_sessions(cx);
                });
                return;
            };
            let _ = cx.update(|cx| {
                // Keys trusted but not saved yet count too, so nobody is asked twice.
                let mut known_hosts = known_hosts;
                crate::logic::known_hosts::merge(
                    &mut known_hosts,
                    services.pending_known_hosts.borrow().clone(),
                );
                match fresh {
                    Some(None) => {
                        log::warn!("session s{id}: its saved session or key no longer exists");
                        services
                            .sessions
                            .borrow_mut()
                            .mark_closed(id, "This saved session (or its stored key) was deleted.");
                    }
                    Some(Some(fresh)) => {
                        // The saved session's look may have changed since the tab opened:
                        // palette, cursor, scrollback and font size follow it.
                        let config = services.term_config_for(Some(&fresh.0.look));
                        let mut sessions = services.sessions.borrow_mut();
                        if let Some(session) = sessions.get_mut(id) {
                            session.terminal.set_config(config);
                            session.complete.history = history.unwrap_or_default();
                        }
                        sessions.start(id, known_hosts, Some(fresh));
                    }
                    None => services.sessions.borrow_mut().start(id, known_hosts, None),
                }
                services.notify_sessions(cx);
            });
        })
        .detach();
    }

    /// The server accepted a password typed with "Save in the vault": store it in the saved
    /// session. The password moves into the vault edit; no other copy is kept.
    fn save_login(
        self: &Rc<Self>,
        saved: shellf_core::SessionId,
        password: shellf_core::SecretString,
        cx: &mut App,
    ) {
        let Some(generation) = self.unlocked.get() else {
            // Wiped: a password is never kept while locked.
            log::info!("login not saved: the vault is locked");
            return;
        };
        if self.is_vault_busy() {
            log::info!("login kept in memory until the master password change is finished");
            self.pending_logins.borrow_mut().push((saved, password));
            return;
        }
        // The edit takes the password out of this cell; if it never runs, it is still here.
        let cell = Arc::new(std::sync::Mutex::new(Some(password)));
        let in_edit = cell.clone();
        let task = self.edit_vault_at(
            generation,
            move |data| {
                let Some(password) = in_edit.lock().ok().and_then(|mut p| p.take()) else {
                    return false;
                };
                let session = data.sessions.iter_mut().find(|s| s.id == saved);
                match session.map(|s| &mut s.auth) {
                    Some(shellf_core::Auth::Password { saved: slot }) => {
                        *slot = Some(password);
                        true
                    }
                    _ => false,
                }
            },
            cx,
        );
        let services = self.clone();
        cx.spawn(async move |cx| match task.await {
            Err(EditFailure::Busy) => {
                let password = cell.lock().ok().and_then(|mut p| p.take());
                if let Some(password) = password {
                    log::info!("login kept in memory until the master password change is finished");
                    let _ = cx.update(|_| {
                        if services.unlocked.get().is_some() {
                            services.pending_logins.borrow_mut().push((saved, password));
                        }
                    });
                }
            }
            Ok(true) => {
                log::info!("a login password was saved in the vault");
                let _ = cx.update(|cx| {
                    services.sessions.borrow_mut().mark_password_saved(saved);
                    services.notify_sessions(cx);
                });
            }
            Ok(false) => log::info!("login not saved: the saved session changed meanwhile"),
            Err(failure) => log::warn!("could not save the login: {}", failure.into_message()),
        })
        .detach();
    }

    /// Saves the logins accepted while a master password change ran.
    fn flush_pending_logins(self: &Rc<Self>, cx: &mut App) {
        let pending = std::mem::take(&mut *self.pending_logins.borrow_mut());
        for (saved, password) in pending {
            self.save_login(saved, password, cx);
        }
    }

    /// Answers a key passphrase question with the passphrase saved in the vault, read and
    /// sent on a background thread. Locked or missing: the question is cancelled.
    fn send_saved_passphrase(
        &self,
        saved: shellf_core::SessionId,
        reply: tokio::sync::oneshot::Sender<Option<shellf_core::SecretString>>,
        cx: &mut App,
    ) {
        self.read_vault(
            move |data| {
                let passphrase =
                    data.sessions
                        .iter()
                        .find(|s| s.id == saved)
                        .and_then(|s| match &s.auth {
                            shellf_core::Auth::Key { passphrase, .. } => passphrase.clone(),
                            _ => None,
                        });
                let _ = reply.send(passphrase);
            },
            cx,
        )
        .detach();
    }

    /// Auto-reconnect: ticks once a second (the banner counts down) and reconnects when the
    /// wait is over. Stops when Esc, R, a close or a good connection ends the wait.
    fn start_retry_timer(self: &Rc<Self>, id: SessionId, cx: &mut App) {
        let services = self.clone();
        cx.spawn(async move |cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
                let tick = cx.update(|cx| {
                    let tick = services.sessions.borrow_mut().retry_tick(id);
                    if tick == Some(true) {
                        services.reconnect(id, cx);
                    }
                    services.notify_sessions(cx);
                    tick
                });
                if !matches!(tick, Ok(Some(false))) {
                    break;
                }
            }
        })
        .detach();
    }

    /// `--stress-tabs N`: local demo terminals fed with a colourful test pattern.
    pub fn open_demo_tabs(&self, count: usize, cx: &mut App) {
        {
            let mut sessions = self.sessions.borrow_mut();
            for n in 1..=count {
                let pattern = crate::logic::stress::ansi_pattern(
                    n as u64,
                    crate::logic::stress::GRID_ROWS,
                    crate::logic::stress::GRID_COLS,
                );
                sessions.open_demo(
                    format!("Test tab {n}"),
                    self.term_config(),
                    pattern,
                    Place::NewTab(MAIN_WINDOW),
                );
            }
            if let Some(first) = sessions.sessions().first().map(|s| s.id) {
                sessions.set_active(first);
            }
        }
        log::info!("GPU stress mode: {count} demo terminals");
        self.notify_sessions(cx);
    }

    /// Saves host keys the user trusted (Event::NewHostKey) in the vault. While locked, or
    /// while a password change runs, they wait in memory only (never on disk) and are saved
    /// by [`Self::flush_pending_known_hosts`] after the next unlock or the change.
    fn save_known_hosts(self: &Rc<Self>, trusted: Vec<KnownHost>, cx: &mut App) {
        let generation = self.unlocked.get().filter(|_| !self.is_vault_busy());
        let Some(generation) = generation else {
            log::info!(
                "{} trusted host key(s) kept in memory until the vault can be saved",
                trusted.len()
            );
            self.pending_known_hosts.borrow_mut().extend(trusted);
            return;
        };
        let retry = trusted.clone();
        let task = self.edit_known_hosts(
            generation,
            move |hosts| crate::logic::known_hosts::merge(hosts, trusted),
            cx,
        );
        let services = self.clone();
        cx.spawn(async move |_| {
            if let Err(EditFailure::Locked | EditFailure::Busy) = task.await {
                // Locked, or a password change started: keep them for the next unlock or
                // the end of the change.
                log::info!("trusted host key(s) kept in memory until the vault can be saved");
                services.pending_known_hosts.borrow_mut().extend(retry);
            }
        })
        .detach();
    }

    /// Saves host keys that were trusted while locked or during a password change. Called
    /// after each unlock and after a password change.
    pub fn flush_pending_known_hosts(self: &Rc<Self>, cx: &mut App) {
        let pending = std::mem::take(&mut *self.pending_known_hosts.borrow_mut());
        if !pending.is_empty() {
            self.save_known_hosts(pending, cx);
        }
    }

    /// Removes one known host (Settings → Known hosts). Resolves to `Err` with plain words.
    pub fn remove_known_host(
        self: &Rc<Self>,
        host: String,
        port: u16,
        key_type: String,
        public_key: String,
        cx: &mut App,
    ) -> Task<Result<(), String>> {
        let Some(generation) = self.unlocked.get() else {
            return Task::ready(Err("The vault is locked.".to_string()));
        };
        if self.is_vault_busy() {
            return Task::ready(Err(EditFailure::Busy.into_message()));
        }
        let task = self.edit_known_hosts(
            generation,
            move |hosts| {
                hosts.retain(|k| {
                    !(k.host == host
                        && k.port == port
                        && k.key_type == key_type
                        && k.public_key == public_key)
                })
            },
            cx,
        );
        cx.spawn(async move |_| task.await.map_err(EditFailure::into_message))
    }

    /// Changes the known hosts list, seals in the background and saves (`KeepPrevious`).
    fn edit_known_hosts(
        self: &Rc<Self>,
        generation: Generation,
        edit: impl FnOnce(&mut Vec<KnownHost>) + Send + 'static,
        cx: &mut App,
    ) -> Task<Result<(), EditFailure>> {
        let task = self.edit_vault_at(generation, move |data| edit(&mut data.known_hosts), cx);
        cx.spawn(async move |_| {
            let result = task.await;
            match &result {
                Ok(()) => log::info!("known hosts saved"),
                Err(EditFailure::Locked) => {
                    log::info!("known hosts not saved: the vault is locked")
                }
                Err(EditFailure::Busy) => {
                    log::info!("known hosts not saved yet: the master password is changing")
                }
                Err(EditFailure::Failed(err)) => {
                    log::error!("could not save the known hosts: {err}")
                }
            }
            result
        })
    }

    /// Writes `settings.toml` on a background thread. Only the newest snapshot is written
    /// if saves overlap. The returned task resolves when done.
    pub fn save_settings(&self, cx: &App) -> Task<()> {
        let settings = self.settings.borrow().clone();
        let path = self.data_dir.settings_file();
        let saves = self.settings_saves.clone();
        let number = saves.next();
        cx.background_spawn(async move {
            match saves.write_if_newest(number, || settings.save(&path)) {
                Some(Ok(())) => log::info!("settings saved"),
                Some(Err(err)) => log::warn!("could not save the settings: {err}"),
                None => {}
            }
        })
    }

    /// Reads `unlock-guard.toml` on a background thread.
    pub fn load_guard(&self, cx: &App) -> Task<UnlockGuard> {
        let path = self.data_dir.unlock_guard_file();
        cx.background_spawn(async move { UnlockGuard::load(&path) })
    }

    /// Stores the guard read from disk (only if none is held yet).
    pub fn set_guard(&self, guard: UnlockGuard) {
        let mut slot = self.guard.borrow_mut();
        if slot.is_none() {
            *slot = Some(guard);
        }
    }

    /// True once the guard has been read; attempts wait until then.
    pub fn guard_ready(&self) -> bool {
        self.guard.borrow().is_some()
    }

    /// How long the user must still wait before the next password or recovery-key try.
    pub fn guard_wait(&self) -> Option<Duration> {
        self.guard
            .borrow_mut()
            .as_mut()
            .and_then(|g| g.remaining_wait(SystemTime::now()))
    }

    /// Counts a wrong password or recovery key and saves the counter.
    pub fn record_failure(&self, cx: &App) {
        let mut guard = self.guard.borrow_mut();
        let guard = guard.get_or_insert_with(UnlockGuard::default);
        guard.record_failure(SystemTime::now());
        log::info!(
            "wrong password or recovery key ({} in a row)",
            guard.failures()
        );
        self.save_guard(guard.clone(), cx);
    }

    /// Clears the counter after a right password or recovery key, and saves it.
    pub fn record_success(&self, cx: &App) {
        let mut guard = self.guard.borrow_mut();
        let guard = guard.get_or_insert_with(UnlockGuard::default);
        if guard.failures() > 0 {
            guard.record_success();
            self.save_guard(guard.clone(), cx);
        }
    }

    /// Writes `unlock-guard.toml` on a background thread, newest snapshot wins.
    fn save_guard(&self, guard: UnlockGuard, cx: &App) {
        let path = self.data_dir.unlock_guard_file();
        let saves = self.guard_saves.clone();
        let number = saves.next();
        cx.background_spawn(async move {
            if let Some(Err(err)) = saves.write_if_newest(number, || guard.save(&path)) {
                log::warn!("could not save the wrong-password counter: {err}");
            }
        })
        .detach();
    }
}

/// Why a vault edit was not saved.
enum EditFailure {
    /// The vault was locked (or replaced) before the edit could be sealed.
    Locked,
    /// A master password change is running; nothing was changed.
    Busy,
    /// Plain words for the screen.
    Failed(String),
}

impl EditFailure {
    /// Plain words for the screen.
    fn into_message(self) -> String {
        match self {
            Self::Locked => "The vault is locked.".to_string(),
            Self::Busy => {
                "Wait until the master password change is finished, then try again.".to_string()
            }
            Self::Failed(message) => message,
        }
    }
}

/// How a master password change ended.
pub enum PasswordChange {
    /// Saved and now in use.
    Changed,
    /// The current password typed for the check was wrong; nothing changed.
    WrongCurrent,
    /// The app locked meanwhile; the in-memory vault is gone (the file may hold the change).
    Locked,
    /// Not saved: the old password still works. Plain words for the screen.
    Failed(String),
}

impl Services {
    /// Drops every decrypted vault this app holds: the unlocked one and one still being
    /// saved after a password change. Never blocks (threading rule 7).
    pub fn clear_vaults(&self) {
        self.vault.clear();
        self.pending_vault.clear();
    }

    /// Changes the master password (F4 in the M0 review): builds a new vault in memory with
    /// `with_new_password`, seals and saves it with `ReplaceWithNew`, and only after the save
    /// succeeded swaps it into the slot. A failed save leaves everything as it was.
    ///
    /// With `current`, the current password is checked first. *Slow* (up to three Argon2id
    /// runs, on background threads).
    pub async fn change_master_password(
        self: Rc<Self>,
        generation: crate::logic::slot::Generation,
        current: Option<shellf_core::SecretString>,
        new: shellf_core::SecretString,
        cx: &gpui::AsyncApp,
    ) -> PasswordChange {
        // Other vault edits (trusted host keys) wait until the new vault is in place, so no
        // save of the old vault can land after the new one (M0 review re-check N-C).
        // Set before the change reads the vault; edits check it while they hold the vault.
        self.vault_busy.store(true, Ordering::SeqCst);
        let result = self
            .clone()
            .change_master_password_inner(generation, current, new, cx)
            .await;
        // Cleared after the swap (or the failure).
        self.vault_busy.store(false, Ordering::SeqCst);
        let services = self.clone();
        let _ = cx.update(|cx| {
            services.flush_pending_known_hosts(cx);
            services.flush_pending_logins(cx);
        });
        result
    }

    async fn change_master_password_inner(
        self: Rc<Self>,
        generation: crate::logic::slot::Generation,
        current: Option<shellf_core::SecretString>,
        new: shellf_core::SecretString,
        cx: &gpui::AsyncApp,
    ) -> PasswordChange {
        let slot = self.vault.clone();
        let built = cx
            .background_spawn(async move {
                slot.with(generation, |vault| {
                    if let Some(current) = &current
                        && !vault.verify_password(current)
                    {
                        return Ok(None);
                    }
                    let next = vault.with_new_password(&new, vault.kdf_params())?;
                    let sealed = next.seal()?;
                    Ok::<_, shellf_vault::VaultError>(Some((next, sealed)))
                })
            })
            .await;
        let (next, sealed) = match built {
            None => return PasswordChange::Locked,
            Some(Ok(None)) => return PasswordChange::WrongCurrent,
            Some(Err(err)) => return PasswordChange::Failed(crate::ui::plain_vault_error(&err)),
            Some(Ok(Some(pair))) => pair,
        };
        // While the save runs, the new vault waits where a lock can wipe it.
        let pending = self.pending_vault.clone();
        let pending_generation = cx.background_spawn(async move { pending.put(next) }).await;
        let saved = match self
            .writer
            .save(sealed, shellf_vault::BackupPolicy::ReplaceWithNew)
            .await
        {
            Ok(Ok(())) => Ok(()),
            Ok(Err(err)) => Err(crate::ui::plain_vault_error(&err)),
            Err(_) => Err("The vault writer stopped.".to_string()),
        };
        let pending = self.pending_vault.clone();
        let next = cx
            .background_spawn(async move { pending.take(pending_generation) })
            .await;
        if let Err(message) = saved {
            return PasswordChange::Failed(message);
        }
        let Some(next) = next else {
            // A lock wiped the new vault while it was being saved.
            return PasswordChange::Locked;
        };
        let slot = self.vault.clone();
        let swapped = cx
            .background_spawn(async move { slot.replace(generation, next) })
            .await;
        if swapped {
            log::info!("master password changed and saved");
            // Decision 037 replaced the data key: the Windows account copy follows it.
            self.refresh_device_unlock(generation, cx).await;
            PasswordChange::Changed
        } else {
            PasswordChange::Locked
        }
    }
}

// ----- Open without the master password on this Windows account (decision 144) -----

impl Services {
    /// "Open shellf without the master password on this Windows account" is on.
    pub fn device_unlock_on(&self) -> bool {
        crate::device::is_on(&self.data_dir.device_unlock_file())
    }

    /// Switches it on after checking the master password: the data key is protected with
    /// DPAPI and written to the data folder. `Ok(false)`: the password is wrong. *Slow*
    /// (Argon2id), on a background thread.
    pub fn enable_device_unlock(
        &self,
        generation: Generation,
        password: shellf_core::SecretString,
        cx: &App,
    ) -> Task<Result<bool, &'static str>> {
        let slot = self.vault.clone();
        let path = self.data_dir.device_unlock_file();
        cx.background_spawn(async move {
            let key = slot
                .with(generation, |v| {
                    v.verify_password(&password).then(|| v.device_unlock_key())
                })
                .ok_or("shellf is locked.")?;
            let Some(key) = key else {
                return Ok(false);
            };
            crate::device::write_key(&path, &key)?;
            log::info!("open without the master password: switched on");
            Ok(true)
        })
    }

    /// Switches it off: the file is removed. True if it is gone.
    pub fn disable_device_unlock(&self, cx: &App) -> Task<bool> {
        let path = self.data_dir.device_unlock_file();
        cx.background_spawn(async move {
            let gone = crate::device::remove(&path);
            log::info!("open without the master password: switched off (removed: {gone})");
            gone
        })
    }

    /// After a password change: protects the new data key again, or removes the file if
    /// that fails (an old key opens nothing, so the password screen would show anyway).
    async fn refresh_device_unlock(&self, generation: Generation, cx: &gpui::AsyncApp) {
        let slot = self.vault.clone();
        let path = self.data_dir.device_unlock_file();
        cx.background_spawn(async move {
            if !crate::device::is_on(&path) {
                return;
            }
            let written = slot
                .with(generation, |v| v.device_unlock_key())
                .map(|key| crate::device::write_key(&path, &key));
            if !matches!(written, Some(Ok(()))) {
                let removed = crate::device::remove(&path);
                log::warn!(
                    "the Windows account key could not be renewed after a password change; \
                     removed: {removed}"
                );
            } else {
                log::info!("the Windows account key was renewed after a password change");
            }
        })
        .await;
    }
}

/// What the SSH layer runs for a saved tunnel.
fn tunnel_spec(t: &shellf_core::Tunnel) -> shellf_ssh::TunnelSpec {
    match t.kind {
        shellf_core::TunnelKind::Local => shellf_ssh::TunnelSpec::Local {
            listen: t.listen_host.clone(),
            listen_port: t.listen_port,
            target: t.target_host.clone(),
            target_port: t.target_port,
        },
        shellf_core::TunnelKind::Remote => shellf_ssh::TunnelSpec::Remote {
            bind: t.listen_host.clone(),
            bind_port: t.listen_port,
            target: t.target_host.clone(),
            target_port: t.target_port,
        },
        shellf_core::TunnelKind::Dynamic => shellf_ssh::TunnelSpec::Dynamic {
            listen: t.listen_host.clone(),
            listen_port: t.listen_port,
        },
    }
}
