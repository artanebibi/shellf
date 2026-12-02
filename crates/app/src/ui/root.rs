//! The root view: picks the one screen to show, and locks (spec F9, threading rule 7,
//! decision 009).
//!
//! Locking drops the unlocked vault (the slot in `Services`), the workspace view with all
//! its state and the settings panel, after wiping every text field that holds a secret.
//! It happens on Lock, Ctrl+Shift+L, after the chosen idle time, and when Windows locks,
//! disconnects the session or goes to sleep.

use std::rc::Rc;
use std::time::{Duration, SystemTime};

use futures::StreamExt as _;
use gpui::{ClickEvent, Context, Entity, FocusHandle, Subscription, Window, div, prelude::*};

use super::theme::px;
use shellf_vault::StoreState;
use shellf_win::events::{SystemEvent, SystemEventListener};

use super::new_password::{NewPasswordSaved, NewPasswordView};
use super::restore::{RestoreEvent, RestoreView};
use super::setup::{SetupEvent, SetupView};
use super::theme;
use super::unlock::{UnlockEvent, UnlockView, VaultProblem};
use super::widgets::{ButtonKind, button, heading, paragraph};
use super::workspace::{LockRequested, RestoreRequested, WorkspaceView};
use crate::actions::{
    FocusNext, FocusPrev, InterfaceLarger, InterfaceReset, InterfaceSmaller, LockNow, NextTab,
    PrevTab,
};
use crate::logic::format::millis;
use crate::logic::gate::{AfterSetupSave, after_setup_save};
use crate::logic::slot::Generation;
use crate::services::Services;

/// How often the idle time is checked.
const IDLE_POLL: Duration = Duration::from_secs(5);

enum Screen {
    Setup(Entity<SetupView>),
    Unlock(Entity<UnlockView>),
    NewPassword {
        view: Entity<NewPasswordView>,
        generation: Generation,
        from_backup: bool,
    },
    Problem(VaultProblem),
    Workspace(Entity<WorkspaceView>),
    /// Restore from a backup (spec F9).
    Restore(Entity<RestoreView>),
}

pub struct Root {
    services: Rc<Services>,
    screen: Screen,
    focus_handle: FocusHandle,
    /// The main button of the vault-error screen (F9).
    problem_focus: FocusHandle,
    /// A lock arrived while first-run setup was saving; lock as soon as it is done.
    lock_pending: bool,
    cold_start_recorded: bool,
    _screen_subscriptions: Vec<Subscription>,
    _system_events: Option<SystemEventListener>,
    _lock_request: Option<Subscription>,
}

impl Root {
    pub fn new(
        services: Rc<Services>,
        state: StoreState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            services,
            screen: Screen::Problem(VaultProblem::Other(String::new())),
            focus_handle: cx.focus_handle(),
            problem_focus: cx
                .focus_handle()
                .tab_index(super::widgets::CONTROL_TAB_INDEX)
                .tab_stop(true),
            lock_pending: false,
            cold_start_recorded: false,
            _screen_subscriptions: Vec::new(),
            _system_events: None,
            _lock_request: None,
        };
        match state {
            StoreState::Missing => this.show_setup(window, cx),
            StoreState::Present => this.show_unlock(window, cx),
        }
        this.start_idle_watch(window, cx);
        this._system_events = this.start_system_events(window, cx);
        // Ctrl+Shift+L pressed in a detached tab window.
        let lock_request = this.services.lock_request.clone();
        this._lock_request = Some(cx.observe_in(&lock_request, window, |this, _, window, cx| {
            this.lock("Ctrl+Shift+L", window, cx)
        }));
        this
    }

    // ----- Screens -----

    fn show_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let services = self.services.clone();
        let view = cx.new(|cx| SetupView::new(services, window, cx));
        self._screen_subscriptions = vec![cx.subscribe_in(
            &view,
            window,
            |this, view, event: &SetupEvent, window, cx| {
                let (saved, generation) = match event {
                    SetupEvent::Finished { generation } => (true, Some(*generation)),
                    SetupEvent::SaveFailed => (false, None),
                    SetupEvent::Restore => {
                        view.update(cx, |v, cx| v.wipe(cx));
                        this.services.clear_vaults();
                        this.show_restore(window, cx);
                        return;
                    }
                };
                // F2: a lock that waited for the save applies now, saved or not.
                let lock_pending = std::mem::take(&mut this.lock_pending);
                match after_setup_save(saved, lock_pending) {
                    AfterSetupSave::OpenWorkspace => {
                        if let Some(generation) = generation {
                            this.show_workspace(generation, false, window, cx);
                        }
                    }
                    AfterSetupSave::Lock => {
                        this.services.clear_vaults();
                        log::info!("locked (requested while setup was saving)");
                        this.show_unlock(window, cx);
                    }
                    AfterSetupSave::RestartSetup => {
                        view.update(cx, |v, cx| v.wipe(cx));
                        this.services.clear_vaults();
                        log::info!("setup restarted (lock requested while saving)");
                        this.show_setup(window, cx);
                    }
                    AfterSetupSave::ShowError => {}
                }
            },
        )];
        self.lock_pending = false;
        view.read(cx).focus(window, cx);
        self.screen = Screen::Setup(view);
        cx.notify();
    }

    fn show_unlock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let services = self.services.clone();
        let view = cx.new(|cx| UnlockView::new(services, window, cx));
        self._screen_subscriptions =
            vec![
                cx.subscribe_in(&view, window, |this, _, event: &UnlockEvent, window, cx| {
                    match event {
                        UnlockEvent::Unlocked {
                            generation,
                            from_backup,
                        } => this.show_workspace(*generation, *from_backup, window, cx),
                        UnlockEvent::Recovered {
                            generation,
                            from_backup,
                        } => this.show_new_password(*generation, *from_backup, window, cx),
                        UnlockEvent::Restore => this.show_restore(window, cx),
                        UnlockEvent::Problem(problem) => {
                            this._screen_subscriptions.clear();
                            this.screen = Screen::Problem(problem.clone());
                            window.focus(&this.problem_focus);
                            cx.notify();
                        }
                    }
                }),
            ];
        view.read(cx).focus(window, cx);
        self.screen = Screen::Unlock(view);
        cx.notify();
    }

    fn show_restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let services = self.services.clone();
        let view = cx.new(|cx| RestoreView::new(services, window, cx));
        self._screen_subscriptions = vec![cx.subscribe_in(
            &view,
            window,
            |this, _, event: &RestoreEvent, window, cx| match event {
                RestoreEvent::Cancelled => match this.services.store.state() {
                    StoreState::Missing => this.show_setup(window, cx),
                    StoreState::Present => this.show_unlock(window, cx),
                },
                RestoreEvent::Restored {
                    generation,
                    needs_new_password,
                } => {
                    if *needs_new_password {
                        this.show_new_password(*generation, false, window, cx);
                    } else {
                        this.show_workspace(*generation, false, window, cx);
                    }
                }
            },
        )];
        window.focus(&self.focus_handle);
        self.screen = Screen::Restore(view);
        cx.notify();
    }

    fn show_new_password(
        &mut self,
        generation: Generation,
        from_backup: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let services = self.services.clone();
        let view = cx.new(|cx| NewPasswordView::new(services, generation, window, cx));
        self._screen_subscriptions = vec![cx.subscribe_in(
            &view,
            window,
            |this, _, _: &NewPasswordSaved, window, cx| {
                if let Screen::NewPassword {
                    generation,
                    from_backup,
                    ..
                } = this.screen
                {
                    this.show_workspace(generation, from_backup, window, cx);
                }
            },
        )];
        view.read(cx).focus(window, cx);
        self.screen = Screen::NewPassword {
            view,
            generation,
            from_backup,
        };
        cx.notify();
    }

    fn show_workspace(
        &mut self,
        generation: Generation,
        from_backup: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Sessions take input again, and trusted host keys can be saved (decision 044).
        self.services.on_unlock(generation, cx);
        // Host keys trusted while locked are saved now (they were kept in memory only).
        self.services.flush_pending_known_hosts(cx);
        let services = self.services.clone();
        let view = cx.new(|cx| WorkspaceView::new(services, generation, from_backup, window, cx));
        self._screen_subscriptions = vec![
            cx.subscribe_in(&view, window, |this, _, _: &LockRequested, window, cx| {
                this.lock("Lock button", window, cx)
            }),
            cx.subscribe_in(
                &view,
                window,
                |this, _, _: &RestoreRequested, window, cx| {
                    // Restore replaces the open vault: lock first (spec F9).
                    this.lock("restore from a backup", window, cx);
                    if matches!(this.screen, Screen::Unlock(_)) {
                        this.show_restore(window, cx);
                    }
                },
            ),
        ];
        view.update(cx, |v, cx| v.initial_focus(window, cx));
        log::info!(
            "keys pinned in memory: {}",
            if shellf_vault::key_memory_pinned() {
                "yes"
            } else {
                "no"
            }
        );
        self.screen = Screen::Workspace(view);
        cx.notify();
    }

    // ----- Locking -----

    /// Locks if anything secret is open. `reason` goes to the log.
    fn lock(&mut self, reason: &str, window: &mut Window, cx: &mut Context<Self>) {
        match &self.screen {
            Screen::Workspace(view) => view.update(cx, |v, cx| v.wipe(cx)),
            Screen::NewPassword { view, .. } => view.update(cx, |v, cx| v.wipe(cx)),
            Screen::Setup(view) => {
                // Decision 025: a lock during first run restarts setup (nothing was saved
                // yet), except while the vault is being written, when it waits for that.
                let (saving, secrets) = {
                    let setup = view.read(cx);
                    (setup.is_saving(), setup.holds_secrets())
                };
                if saving {
                    log::info!("lock requested ({reason}) while setup is saving; locking after");
                    self.lock_pending = true;
                    return;
                }
                if secrets {
                    view.update(cx, |v, cx| v.wipe(cx));
                    self.services.clear_vaults();
                    log::info!("setup restarted ({reason})");
                    self.show_setup(window, cx);
                }
                return;
            }
            Screen::Unlock(view) => {
                // F1 and F13: an attempt in flight must not open the workspace, and what
                // was typed so far goes.
                self.services.gate.borrow_mut().cancel_all();
                view.update(cx, |v, cx| v.on_lock(cx));
                return;
            }
            Screen::Problem(_) => return,
            Screen::Restore(view) => {
                // An opened backup waiting for "Replace" is dropped; a write in flight
                // finishes but the vault is not opened (gate).
                self.services.gate.borrow_mut().cancel_all();
                view.update(cx, |v, cx| v.wipe(cx));
                self.services.clear_vaults();
                return;
            }
        }
        self.services.gate.borrow_mut().cancel_all();
        self.services.clear_vaults();
        // Sessions keep running (decision 044) but take no input, and open prompts are
        // cancelled; with "Disconnect SSH sessions when shellf locks" they are closed.
        self.services.on_lock(cx);
        log::info!("locked ({reason})");
        self.show_unlock(window, cx);
    }

    fn is_unlocked(&self) -> bool {
        matches!(
            self.screen,
            Screen::Workspace(_) | Screen::NewPassword { .. }
        )
    }

    fn lock_now(&mut self, _: &LockNow, window: &mut Window, cx: &mut Context<Self>) {
        self.lock("Ctrl+Shift+L", window, cx);
    }

    /// Polls Windows' idle time every 5 s (decision 009). Does nothing while locked.
    fn start_idle_watch(&self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(IDLE_POLL).await;
                let alive = this.update_in(cx, |this, window, cx| {
                    let watching = this.is_unlocked()
                        || matches!(&this.screen, Screen::Setup(v) if v.read(cx).holds_secrets())
                        || matches!(&this.screen, Screen::Restore(v) if v.read(cx).holds_secrets());
                    if !watching {
                        return;
                    }
                    let limit = this.services.settings.borrow().auto_lock_after();
                    if shellf_win::idle::idle_time() >= limit {
                        this.lock("idle", window, cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Windows lock, session disconnect and sleep (spec F9). The listener thread forwards
    /// events through a channel to a task on the UI thread.
    fn start_system_events(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<SystemEventListener> {
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<SystemEvent>();
        let listener = match SystemEventListener::start(move |event| {
            // The receiver only goes away when the window closes.
            let _ = tx.unbounded_send(event);
        }) {
            Ok(listener) => listener,
            Err(err) => {
                log::warn!("cannot watch for Windows lock and sleep: {err}");
                return None;
            }
        };
        cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = rx.next().await {
                let reason = match event {
                    SystemEvent::SessionLocked => "Windows locked",
                    SystemEvent::SessionDisconnected => "Windows session disconnected",
                    SystemEvent::Suspending => "going to sleep",
                    SystemEvent::SessionUnlocked | SystemEvent::Resumed => continue,
                };
                if this
                    .update_in(cx, |this, window, cx| this.lock(reason, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        Some(listener)
    }

    // ----- Rendering -----

    /// F14: GPUI runs `on_next_frame` callbacks at the start of the next frame request,
    /// before that frame is drawn. The first frame is drawn while the window opens and
    /// presented at the following frame request, so a callback registered from inside the
    /// first `on_next_frame` callback runs after the first frame has been shown (at most one
    /// refresh interval late).
    fn schedule_cold_start(&mut self, window: &mut Window) {
        if self.cold_start_recorded {
            return;
        }
        self.cold_start_recorded = true;
        let services = self.services.clone();
        window.on_next_frame(move |window, _| {
            window.on_next_frame(move |_, _| record_cold_start(&services));
        });
    }

    fn render_problem(&self, problem: &VaultProblem, cx: &mut Context<Self>) -> gpui::Div {
        let explanation = match problem {
            VaultProblem::TooNew => "Your vault was created by a newer version of shellf. \
                Install that version (or a later one) to open it."
                .to_string(),
            VaultProblem::Damaged => "Your vault file is damaged, and its backup copy could \
                not be opened either."
                .to_string(),
            VaultProblem::Unreadable(detail) => format!(
                "shellf could not read your vault file. Another program (antivirus, backup or \
                 sync software) may be using it. Wait a moment, then try again. Details: {detail}"
            ),
            VaultProblem::Other(detail) => {
                format!("shellf could not read your vault files. {detail}")
            }
        };
        let retry = matches!(problem, VaultProblem::Unreadable(_));
        let body = div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(heading("shellf cannot open your vault"))
            .child(paragraph(explanation))
            .child(paragraph("Your files are in this folder:"))
            .child(
                div()
                    .p(px(10.))
                    .rounded(px(theme::radius::LG))
                    .bg(theme::field_bg())
                    .font_family(theme::MONO_FONT)
                    .text_size(px(theme::text::MD))
                    .child(self.services.data_dir.path().display().to_string()),
            )
            .child(paragraph(
                "shellf will not create a new vault over these files. Keep a copy of the \
                 folder before you change anything in it.",
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap(px(10.))
                    .child(
                        button(
                            "problem-quit",
                            "Close shellf",
                            if retry {
                                ButtonKind::Normal
                            } else {
                                ButtonKind::Primary
                            },
                            true,
                            cx.listener(|_, _: &ClickEvent, _, cx| cx.quit()),
                        )
                        .when(!retry, |b| b.track_focus(&self.problem_focus)),
                    )
                    .when(retry, |d| {
                        d.child(
                            button(
                                "problem-retry",
                                "Try again",
                                ButtonKind::Primary,
                                true,
                                // Back to the unlock screen; its next attempt flushes queued
                                // saves and reads the files again.
                                cx.listener(|this, _: &ClickEvent, window, cx| {
                                    log::info!("trying to read the vault again");
                                    this.show_unlock(window, cx);
                                }),
                            )
                            .track_focus(&self.problem_focus),
                        )
                    }),
            );
        super::centered_card(body, px(560.))
    }
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.schedule_cold_start(window);
        // Decision 152: GPUI's rem-based sizes follow the interface size too.
        window.set_rem_size(theme::rem_size());
        // The workspace draws its own title bar with the app's actions; every other screen
        // (lock, setup, errors) gets the plain one: hard rule 6, nothing but the unlock UI.
        let plain_bar = !matches!(self.screen, Screen::Workspace(_));
        let screen = match &self.screen {
            Screen::Setup(view) => view.clone().into_any_element(),
            Screen::Unlock(view) => view.clone().into_any_element(),
            Screen::NewPassword { view, .. } => view.clone().into_any_element(),
            Screen::Workspace(view) => view.clone().into_any_element(),
            Screen::Restore(view) => view.clone().into_any_element(),
            Screen::Problem(problem) => {
                let problem = problem.clone();
                self.render_problem(&problem, cx).into_any_element()
            }
        };
        // Title bar drag (decision 190): no element that tracks focus may cover a title bar.
        // GPUI hands a press on the bar to the app first, and a focus change there counts
        // as "handled", so Windows would never start moving the window.
        div()
            .size_full()
            .flex()
            .flex_col()
            .on_action(cx.listener(Self::lock_now))
            // Ctrl+Tab reaches the workspace even when nothing in it has focus (for example
            // after a click on the title bar).
            .on_action(cx.listener(|this, _: &NextTab, window, cx| {
                if let Screen::Workspace(view) = &this.screen {
                    view.update(cx, |w, cx| w.cycle_tabs(true, window, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &PrevTab, window, cx| {
                if let Screen::Workspace(view) = &this.screen {
                    view.update(cx, |w, cx| w.cycle_tabs(false, window, cx));
                }
            }))
            .on_action(cx.listener(|this, _: &InterfaceLarger, _, cx| {
                let size = this
                    .services
                    .settings
                    .borrow()
                    .appearance
                    .stepped_interface_size(true);
                this.services.set_interface_size(size, cx);
            }))
            .on_action(cx.listener(|this, _: &InterfaceSmaller, _, cx| {
                let size = this
                    .services
                    .settings
                    .borrow()
                    .appearance
                    .stepped_interface_size(false);
                this.services.set_interface_size(size, cx);
            }))
            .on_action(cx.listener(|this, _: &InterfaceReset, _, cx| {
                this.services
                    .set_interface_size(shellf_core::settings::DEFAULT_INTERFACE_SIZE, cx);
            }))
            .on_action(cx.listener(|_, _: &FocusNext, window, _| window.focus_next()))
            .on_action(cx.listener(|_, _: &FocusPrev, window, _| window.focus_prev()))
            .font_family(theme::UI_FONT)
            .text_size(px(theme::text::MD))
            .bg(theme::bg())
            .when(plain_bar, |d| {
                d.child(super::title_bar::title_bar(
                    window,
                    vec![super::title_bar::app_title().into_any_element()],
                    None,
                    Vec::new(),
                ))
            })
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .when(plain_bar, |d| d.track_focus(&self.focus_handle))
                    .when(!plain_bar, |d| {
                        // The workspace draws its own bar: keep the handle on a hidden anchor.
                        d.child(div().absolute().size_0().track_focus(&self.focus_handle))
                    })
                    .child(screen),
            )
    }
}

fn record_cold_start(services: &Services) {
    match shellf_win::metrics::process_start_time() {
        Ok(start) => {
            let elapsed = SystemTime::now()
                .duration_since(start)
                .unwrap_or(Duration::ZERO);
            let ms = millis(elapsed);
            services.cold_start_ms.set(Some(ms));
            log::info!("cold start: {ms} ms (first frame shown)");
        }
        Err(err) => log::warn!("cannot measure cold start: {err}"),
    }
}
