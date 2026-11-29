//! The unlocked main window (spec "UI layout"): toolbar with quick connect, sessions
//! sidebar, tab bar, terminal area, file panel and status bar, plus the settings panel,
//! the connect form and session prompts as overlays.
//!
//! This view exists only while the vault is unlocked; locking drops it with all its state.
//! The SSH sessions themselves live in `Services` and survive the lock (decision 044).

use std::rc::Rc;

use gpui::{
    ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, SharedString, Subscription,
    Window, div, prelude::*, px,
};
use shellf_core::quick_connect;
use shellf_vault::BackupPolicy;

use super::panes::{PaneArea, state_dot};
use super::prompt::PromptView;
use super::session_form::{FormStart, SessionForm, SessionFormEvent};
use super::settings::{SettingsEvent, SettingsView};
use super::sidebar::{SidebarEvent, SidebarView};
use super::text_field::{TextField, TextFieldEvent};
use super::theme;
use super::theme_picker::{ThemePicker, ThemePickerClosed, has_theme_files};
use super::widgets::{ButtonKind, button, error_text, tooltip};
use crate::actions::{
    CloseTab, FocusPaneDown, FocusPaneLeft, FocusPaneRight, FocusPaneUp, FocusQuickConnect,
    NewSession, NextTab, OpenThemePicker, PrevTab, SplitDown, SplitRight, ToggleFilePanel,
    ToggleMap, ToggleMultiExec, ToggleSidebar,
};
use crate::logic::format::auto_lock_status;
use crate::logic::multiexec::label as multiexec_label;
use crate::logic::panes::{Axis, Direction, MAIN_WINDOW, TabId};
use crate::logic::session_form::sentence;
use crate::logic::slot::Generation;
use crate::logic::tabs::{status_line, tab_count};
use crate::services::Services;
use crate::sessions::{AuthChoice, Place, SessionId, Target};

/// What the left panel shows; the activity bar on the far left switches it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LeftPanel {
    Sessions,
    Browser,
}

/// The workspace asks the root view to lock.
pub struct LockRequested;

pub struct WorkspaceView {
    services: Rc<Services>,
    generation: Generation,
    focus_handle: FocusHandle,
    notice: Option<SharedString>,
    settings: Option<Entity<SettingsView>>,
    /// The left panel is open (Ctrl+Shift+S).
    show_sidebar: bool,
    /// What the left panel shows (activity bar, decision 140).
    left: LeftPanel,
    panes: Entity<PaneArea>,
    /// The pane that had focus when sessions last changed, to follow focus moves.
    last_focused: Option<SessionId>,
    quick_connect: Entity<TextField>,
    quick_error: Option<SharedString>,
    connect_form: Option<Entity<SessionForm>>,
    sidebar: Entity<SidebarView>,
    /// The file panel on the right (spec F6), for the focused tab.
    file_panel: Entity<super::file_panel::FilePanel>,
    /// The tunnel manager dialog (spec F7), while open.
    tunnels: Option<Entity<super::tunnels::TunnelManager>>,
    _tunnels_subscription: Option<Subscription>,
    /// After a quick connect: offer "Save as session…" (host, port, user; machine data,
    /// gone with the view on lock).
    save_offer: Option<(String, u16, String)>,
    prompt: Option<Entity<PromptView>>,
    /// The home screen, shown while no session is open (decision 142).
    home: Entity<super::home::HomeView>,
    _subscriptions: Vec<Subscription>,
    _overlay_subscription: Option<Subscription>,
    /// The theme picker (Ctrl+Shift+T), floating over the top right while open.
    theme_picker: Option<Entity<ThemePicker>>,
    _theme_picker_subscription: Option<Subscription>,
    /// The machine map (spec F13), replacing the terminal area while open.
    map: Option<(Entity<super::map_view::MapView>, Subscription)>,
}

impl EventEmitter<LockRequested> for WorkspaceView {}

impl Focusable for WorkspaceView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl WorkspaceView {
    pub fn new(
        services: Rc<Services>,
        generation: Generation,
        from_backup: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let panes = {
            let services = services.clone();
            cx.new(|cx| PaneArea::new(services, MAIN_WINDOW, cx))
        };
        let quick_connect = cx.new(|cx| TextField::new(cx, "user@host:port", false, 1));
        let sidebar = {
            let services = services.clone();
            cx.new(|cx| SidebarView::new(services, window, cx))
        };
        let file_panel = {
            let services = services.clone();
            cx.new(|cx| super::file_panel::FilePanel::new(services, window, cx))
        };
        let home = {
            let services = services.clone();
            cx.new(|cx| super::home::HomeView::new(services, cx))
        };
        let subscriptions = vec![
            cx.subscribe_in(
                &home,
                window,
                |this, _, action: &super::home::HomeAction, window, cx| {
                    use super::home::HomeAction;
                    match action {
                        HomeAction::NewSession => this.new_session(&NewSession, window, cx),
                        HomeAction::QuickConnect => {
                            this.focus_quick_connect(&FocusQuickConnect, window, cx)
                        }
                        HomeAction::OpenMap => this.toggle_map(&ToggleMap, window, cx),
                        HomeAction::Themes => this.open_theme_picker(window, cx),
                    }
                },
            ),
            cx.observe(&services.status.changed, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &sidebar,
                window,
                |this, _, event: &SidebarEvent, window, cx| match event {
                    SidebarEvent::Open(ids) => {
                        for id in ids {
                            this.services.open_saved(*id, cx);
                        }
                    }
                    SidebarEvent::OpenSplit(id) => {
                        let place = match this.services.sessions.borrow().active_id() {
                            Some(at) => Place::Split {
                                at,
                                axis: Axis::Horizontal,
                            },
                            None => Place::NewTab(MAIN_WINDOW),
                        };
                        this.services.open_saved_at(*id, place, cx);
                    }
                    SidebarEvent::OpenTiled(ids) => {
                        this.services.open_saved_tiled(ids.clone(), cx);
                    }
                    SidebarEvent::NewSession(folder) => this.open_form(
                        FormStart::New {
                            folder: *folder,
                            host: None,
                            port: 22,
                            user: None,
                        },
                        window,
                        cx,
                    ),
                    SidebarEvent::Edit(id) => this.open_form(FormStart::Edit(*id), window, cx),
                },
            ),
            cx.observe_in(&services.sessions_changed, window, |this, _, window, cx| {
                this.follow_focus(window, cx);
                cx.notify();
            }),
            cx.subscribe_in(
                &quick_connect,
                window,
                |this, _, event: &TextFieldEvent, window, cx| match event {
                    TextFieldEvent::Submitted => this.quick_connect(window, cx),
                    TextFieldEvent::Changed => {
                        if this.quick_error.take().is_some() {
                            cx.notify();
                        }
                    }
                },
            ),
        ];
        if let Some(n) = services.stress_tabs {
            let has_demo = services
                .sessions
                .borrow()
                .sessions()
                .iter()
                .any(|s| s.target.is_none());
            if !has_demo {
                services.open_demo_tabs(n, cx);
            }
        }
        let mut this = Self {
            services,
            generation,
            focus_handle: cx.focus_handle(),
            notice: None,
            settings: None,
            show_sidebar: true,
            left: LeftPanel::Sessions,
            panes,
            last_focused: None,
            quick_connect,
            quick_error: None,
            connect_form: None,
            sidebar,
            file_panel,
            home,
            tunnels: None,
            _tunnels_subscription: None,
            save_offer: None,
            prompt: None,
            _subscriptions: subscriptions,
            map: None,
            _overlay_subscription: None,
            theme_picker: None,
            _theme_picker_subscription: None,
        };
        if from_backup {
            this.notice = Some(
                "Your vault file was damaged, so shellf opened the backup copy. \
                 Saving a fresh copy now\u{2026}"
                    .into(),
            );
            this.resave_after_backup(cx);
        }
        this
    }

    /// Where keyboard focus goes when the workspace opens: the terminal if a session is
    /// open, else the workspace itself (so the shortcuts work).
    pub fn initial_focus(&self, window: &mut Window, cx: &mut gpui::App) {
        if !self.panes.update(cx, |p, cx| p.focus_current(window, cx)) {
            window.focus(&self.focus_handle);
        }
    }

    /// Keyboard focus to the focused pane (if any).
    fn toggle_map(&mut self, _: &ToggleMap, window: &mut Window, cx: &mut Context<Self>) {
        if self.map.is_some() {
            self.close_map(window, cx);
            return;
        }
        if !self.services.is_unlocked() {
            return;
        }
        let services = self.services.clone();
        let map = cx.new(|cx| super::map_view::MapView::new(services, window, cx));
        let subscription = cx.subscribe_in(
            &map,
            window,
            |this, _, event: &super::map_view::MapEvent, window, cx| {
                use super::map_view::MapEvent;
                match event {
                    MapEvent::Close => this.close_map(window, cx),
                    MapEvent::Open(id) => {
                        this.close_map(window, cx);
                        this.services.open_saved(*id, cx);
                    }
                    MapEvent::OpenFiles(id) => {
                        this.close_map(window, cx);
                        this.show_sidebar = true;
                        this.left = LeftPanel::Browser;
                        this.services.open_saved(*id, cx);
                    }
                    MapEvent::Edit(id) => this.open_form(FormStart::Edit(*id), window, cx),
                }
            },
        );
        self.map = Some((map, subscription));
        cx.notify();
    }

    /// Closes the map; its copied machine data is wiped.
    fn close_map(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((map, _)) = self.map.take() {
            map.update(cx, |m, cx| m.wipe(cx));
            self.focus_terminal(window, cx);
            cx.notify();
        }
    }

    fn focus_terminal(&self, window: &mut Window, cx: &mut gpui::App) {
        self.panes.update(cx, |p, cx| p.focus_current(window, cx));
    }

    /// A new tab, split, close or tab switch moved the focused pane: keyboard focus
    /// follows, unless a dialog or panel is open.
    fn follow_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = self.services.sessions.borrow().active_id();
        if now == self.last_focused {
            return;
        }
        self.last_focused = now;
        let overlay = self.settings.is_some()
            || self.connect_form.is_some()
            || self.prompt.is_some()
            || self.theme_picker.is_some()
            || self.tunnels.is_some();
        if !overlay {
            self.initial_focus(window, cx);
        }
    }

    /// Decision 014: after opening the backup, save at once so both files hold good data.
    ///
    /// It seals whatever vault the slot holds when it runs, with `ReplaceWithNew`. That is
    /// safe today because it runs as soon as the workspace opens, before any password
    /// change can start; if later saves are added, keep them ordered after it (M0 review
    /// re-check N-C), or a late resave could write back an older password and data key.
    fn resave_after_backup(&mut self, cx: &mut Context<Self>) {
        let services = self.services.clone();
        let slot = services.vault.clone();
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let sealed = cx
                .background_spawn(async move { slot.with(generation, |v| v.seal()) })
                .await;
            let result = match sealed {
                Some(Ok(sealed)) => {
                    match services
                        .writer
                        .save(sealed, BackupPolicy::ReplaceWithNew)
                        .await
                    {
                        Ok(Ok(())) => Ok(()),
                        Ok(Err(err)) => Err(err.to_string()),
                        Err(_) => Err("the vault writer stopped".to_string()),
                    }
                }
                Some(Err(err)) => Err(err.to_string()),
                None => return, // locked in the meantime
            };
            this.update(cx, |this, cx| {
                this.notice = Some(match result {
                    Ok(()) => {
                        log::info!("vault re-saved after opening the backup copy");
                        "Your vault file was damaged, so shellf opened the backup copy. \
                         A fresh copy of your vault has been saved."
                            .into()
                    }
                    Err(err) => {
                        log::error!("could not re-save the vault after opening the backup: {err}");
                        format!(
                            "Your vault file was damaged, so shellf opened the backup copy. \
                             Saving a fresh copy failed: {err}"
                        )
                        .into()
                    }
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Wipes secrets held by child views before the workspace goes (on lock).
    pub fn wipe(&mut self, cx: &mut Context<Self>) {
        if let Some(settings) = self.settings.take() {
            settings.update(cx, |s, cx| s.wipe(cx));
        }
        if let Some(form) = self.connect_form.take() {
            form.update(cx, |f, cx| f.wipe(cx));
        }
        if let Some(prompt) = self.prompt.take() {
            prompt.update(cx, |p, cx| p.wipe(cx));
        }
        self.quick_connect.update(cx, |f, cx| f.clear(cx));
        self.sidebar.update(cx, |s, cx| s.wipe(cx));
        self.file_panel.update(cx, |p, cx| p.wipe(cx));
        self.home.update(cx, |h, cx| h.wipe(cx));
        if let Some(tunnels) = self.tunnels.take() {
            tunnels.update(cx, |t, cx| t.wipe(cx));
        }
        self._tunnels_subscription = None;
        self.save_offer = None;
        self._overlay_subscription = None;
        if self.theme_picker.take().is_some() {
            // Undo a preview that was never applied.
            self.services.apply_appearance(cx);
        }
        self._theme_picker_subscription = None;
    }

    fn open_settings(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.is_some() {
            return;
        }
        let services = self.services.clone();
        let generation = self.generation;
        let settings = cx.new(|cx| SettingsView::new(services, generation, window, cx));
        self._overlay_subscription = Some(cx.subscribe_in(
            &settings,
            window,
            |this, _, event: &SettingsEvent, window, cx| match event {
                SettingsEvent::Close => this.close_settings(window, cx),
                SettingsEvent::Changed => cx.notify(),
                SettingsEvent::OpenThemePicker => {
                    this.close_settings(window, cx);
                    this.open_theme_picker(window, cx);
                }
            },
        ));
        settings.read(cx).focus(window);
        self.settings = Some(settings);
        cx.notify();
    }

    fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(settings) = self.settings.take() {
            settings.update(cx, |s, cx| s.wipe(cx));
        }
        self._overlay_subscription = None;
        self.initial_focus(window, cx);
        cx.notify();
    }

    fn toggle_sidebar(&mut self, _: &ToggleSidebar, _: &mut Window, cx: &mut Context<Self>) {
        self.show_sidebar = !self.show_sidebar;
        cx.notify();
    }

    fn toggle_files(&mut self, _: &ToggleFilePanel, _: &mut Window, cx: &mut Context<Self>) {
        if self.show_sidebar && self.left == LeftPanel::Browser {
            self.left = LeftPanel::Sessions;
        } else {
            self.show_sidebar = true;
            self.left = LeftPanel::Browser;
        }
        cx.notify();
    }

    fn next_tab(&mut self, _: &NextTab, window: &mut Window, cx: &mut Context<Self>) {
        self.services.sessions.borrow_mut().cycle(MAIN_WINDOW, true);
        self.focus_terminal(window, cx);
        self.services.notify_sessions(cx);
    }

    fn prev_tab(&mut self, _: &PrevTab, window: &mut Window, cx: &mut Context<Self>) {
        self.services
            .sessions
            .borrow_mut()
            .cycle(MAIN_WINDOW, false);
        self.focus_terminal(window, cx);
        self.services.notify_sessions(cx);
    }

    /// Ctrl+Shift+W: closes the focused pane; the tab closes with its last pane.
    fn close_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        let active = self.services.sessions.borrow().active_id();
        if let Some(id) = active {
            self.services.sessions.borrow_mut().close_pane(id);
            self.services.notify_sessions(cx);
        }
        self.initial_focus(window, cx);
    }

    fn split(&mut self, axis: Axis, window: &mut Window, cx: &mut Context<Self>) {
        if !self.services.split_focused(MAIN_WINDOW, axis, cx) {
            let has_pane = self.services.sessions.borrow().active_id().is_some();
            if has_pane {
                self.notice = Some("A tab holds at most four panes.".into());
            }
        }
        self.focus_terminal(window, cx);
        cx.notify();
    }

    fn split_right(&mut self, _: &SplitRight, window: &mut Window, cx: &mut Context<Self>) {
        self.split(Axis::Horizontal, window, cx);
    }

    fn split_down(&mut self, _: &SplitDown, window: &mut Window, cx: &mut Context<Self>) {
        self.split(Axis::Vertical, window, cx);
    }

    fn toggle_multiexec(&mut self, _: &ToggleMultiExec, _: &mut Window, cx: &mut Context<Self>) {
        self.services.sessions.borrow_mut().toggle_multiexec();
        self.services.notify_sessions(cx);
    }

    fn focus_pane(&mut self, direction: Direction, window: &mut Window, cx: &mut Context<Self>) {
        let moved = self
            .services
            .sessions
            .borrow_mut()
            .focus_towards(MAIN_WINDOW, direction);
        if let Some(id) = moved {
            self.panes.update(cx, |p, cx| p.focus_pane(id, window, cx));
            self.services.notify_sessions(cx);
        }
    }

    fn focus_left(&mut self, _: &FocusPaneLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_pane(Direction::Left, window, cx);
    }

    fn focus_right(&mut self, _: &FocusPaneRight, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_pane(Direction::Right, window, cx);
    }

    fn focus_up(&mut self, _: &FocusPaneUp, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_pane(Direction::Up, window, cx);
    }

    fn focus_down(&mut self, _: &FocusPaneDown, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_pane(Direction::Down, window, cx);
    }

    /// Moves tab `tab` into its own window (spec F4 "detach").
    fn detach_tab(&mut self, tab: TabId, window: &mut Window, cx: &mut Context<Self>) {
        super::detached::open(self.services.clone(), tab, cx);
        self.initial_focus(window, cx);
        cx.notify();
    }

    fn focus_quick_connect(
        &mut self,
        _: &FocusQuickConnect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.quick_connect.read(cx).focus(window);
    }

    fn new_session(&mut self, _: &NewSession, window: &mut Window, cx: &mut Context<Self>) {
        self.open_form(
            FormStart::New {
                folder: None,
                host: None,
                port: 22,
                user: None,
            },
            window,
            cx,
        );
    }

    /// The session form (new, edit, or prefilled from quick connect).
    fn open_form(&mut self, start: FormStart, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.is_some() {
            return;
        }
        if let Some(old) = self.connect_form.take() {
            old.update(cx, |f, cx| f.wipe(cx));
        }
        let services = self.services.clone();
        let form = cx.new(|cx| SessionForm::new(services, start, window, cx));
        self._overlay_subscription = Some(cx.subscribe_in(
            &form,
            window,
            |this, form, event: &SessionFormEvent, window, cx| {
                match event {
                    SessionFormEvent::Saved { id, connect } => {
                        this.save_offer = None;
                        if *connect {
                            this.services.open_saved(*id, cx);
                        }
                    }
                    SessionFormEvent::Cancel => {}
                }
                form.update(cx, |f, cx| f.wipe(cx));
                this.connect_form = None;
                this._overlay_subscription = None;
                this.initial_focus(window, cx);
                cx.notify();
            },
        ));
        self.connect_form = Some(form);
        cx.notify();
    }

    /// Enter in the quick connect box (spec F1).
    fn quick_connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let parsed = quick_connect::parse(self.quick_connect.read(cx).text());
        match parsed {
            Err(err) => {
                self.quick_error = Some(sentence(&err.to_string()).into());
                cx.notify();
            }
            Ok(target) => {
                self.quick_connect.update(cx, |f, cx| f.clear(cx));
                self.quick_error = None;
                match target.user {
                    // No user typed: ask for it in the session form.
                    None => self.open_form(
                        FormStart::New {
                            folder: None,
                            host: Some(target.host),
                            port: target.port,
                            user: None,
                        },
                        window,
                        cx,
                    ),
                    Some(user) => {
                        self.save_offer = Some((target.host.clone(), target.port, user.clone()));
                        self.services.connect(
                            Target::quick(target.host, target.port, user, AuthChoice::Auto),
                            cx,
                        );
                        self.focus_terminal(window, cx);
                    }
                }
                cx.notify();
            }
        }
    }

    /// Shows the first queued question of the active session, if any.
    fn sync_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.is_some() || self.connect_form.is_some() {
            return;
        }
        let active = self.services.sessions.borrow().active_id();
        let services = self.services.clone();
        if super::panes::sync_prompt(&services, active, &mut self.prompt, window, cx) {
            self.focus_terminal(window, cx);
        }
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (has_pane, multiexec, multiexec_count) = {
            let sessions = self.services.sessions.borrow();
            (
                sessions.active_id().is_some(),
                sessions.multiexec().is_on(),
                sessions.multiexec_count(),
            )
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .h(px(44.))
            .px(px(10.))
            .bg(theme::panel())
            .border_b_1()
            .border_color(theme::border())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        button(
                            "tb-new",
                            "New",
                            ButtonKind::Normal,
                            true,
                            cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.new_session(&NewSession, window, cx)
                            }),
                        )
                        .tooltip(tooltip("New SSH session (Ctrl+Shift+N)")),
                    )
                    .child(
                        button(
                            "tb-split",
                            "Split",
                            ButtonKind::Normal,
                            has_pane,
                            cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.split(Axis::Horizontal, window, cx)
                            }),
                        )
                        .tooltip(tooltip("Split right (Ctrl+Shift+D) or down (Ctrl+Shift+E)")),
                    )
                    .child(
                        button(
                            "tb-multiexec",
                            multiexec_label(multiexec, multiexec_count),
                            if multiexec {
                                ButtonKind::Primary
                            } else {
                                ButtonKind::Normal
                            },
                            true,
                            cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.toggle_multiexec(&ToggleMultiExec, window, cx)
                            }),
                        )
                        .tooltip(tooltip(
                            "Type into every highlighted pane at once (Ctrl+Shift+M)",
                        )),
                    )
                    .child(
                        button(
                            "tb-tunnels",
                            "Tunnels",
                            ButtonKind::Normal,
                            true,
                            cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.open_tunnels(window, cx)
                            }),
                        )
                        .tooltip(tooltip("Local, remote and SOCKS tunnels")),
                    )
                    .child(
                        button(
                            "tb-map",
                            if self.map.is_some() {
                                "Terminals"
                            } else {
                                "Map"
                            },
                            ButtonKind::Normal,
                            true,
                            cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.toggle_map(&ToggleMap, window, cx)
                            }),
                        )
                        .tooltip(tooltip("Machine map (Ctrl+Shift+G)")),
                    )
                    .child(div().w(px(10.)))
                    .child(
                        button(
                            "tb-lock",
                            "Lock",
                            ButtonKind::Normal,
                            true,
                            cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(LockRequested)),
                        )
                        .tooltip(tooltip("Lock now (Ctrl+Shift+L)")),
                    )
                    .child(button(
                        "tb-settings",
                        "Settings",
                        ButtonKind::Normal,
                        true,
                        cx.listener(Self::open_settings),
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .when_some(self.quick_error.clone(), |d, e| {
                        d.child(error_text(e).max_w(px(360.)))
                    })
                    .child(div().w(px(260.)).child(self.quick_connect.clone())),
            )
    }

    /// "Save as session…" after a quick connect (spec F1).
    fn render_save_offer(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let (host, port, user) = self.save_offer.clone()?;
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .px(px(12.))
                .py(px(6.))
                .bg(theme::surface())
                .text_size(px(13.))
                .text_color(theme::text_muted())
                .child("Keep this connection for next time?")
                .child(
                    div()
                        .flex()
                        .gap(px(12.))
                        .child(button(
                            "save-offer",
                            "Save as session\u{2026}",
                            ButtonKind::Link,
                            true,
                            cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.open_form(
                                    FormStart::New {
                                        folder: None,
                                        host: Some(host.clone()),
                                        port,
                                        user: Some(user.clone()),
                                    },
                                    window,
                                    cx,
                                );
                            }),
                        ))
                        .child(button(
                            "save-offer-dismiss",
                            "Dismiss",
                            ButtonKind::Link,
                            true,
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.save_offer = None;
                                cx.notify();
                            }),
                        )),
                )
                .into_any_element(),
        )
    }

    fn render_tab_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let sessions = self.services.sessions.borrow();
        let layout = sessions.layout();
        let active_tab = layout.active_tab(MAIN_WINDOW).map(|t| t.id);
        let mut bar = div()
            .id("tab-bar")
            .flex()
            .flex_none()
            .items_center()
            .h(px(34.))
            .px(px(6.))
            .gap(px(2.))
            .bg(theme::panel())
            .border_b_1()
            .border_color(theme::border())
            .overflow_x_scroll();
        for tab in layout.tabs_in(MAIN_WINDOW) {
            let tab_id = tab.id;
            let panes = tab.root.panes();
            // The tab title and status follow the focused pane.
            let Some(session) = sessions.get(tab.focused) else {
                continue;
            };
            let is_active = active_tab == Some(tab_id);
            let dot = state_dot(&session.state);
            let subtitle = session.remote_title.clone();
            let bell = panes
                .iter()
                .any(|&p| sessions.get(p).is_some_and(|s| s.bell));
            let asks = panes
                .iter()
                .any(|&p| sessions.get(p).is_some_and(|s| s.has_dialog()));
            let count = panes.len();
            // Spec F11: a coloured top border for tabs whose session or folder sets one.
            let tab_color = session
                .target
                .as_ref()
                .and_then(|t| t.look.tab_color)
                .map(theme::rgba);
            // The close and the detach button appear in the tab's top-right corner while
            // the pointer is over the tab (owner request, 28 Nov 2026).
            let group = SharedString::from(format!("tab-{tab_id}"));
            let corner = |id: &'static str, label: &'static str| {
                div()
                    .id((id, tab_id as usize))
                    .size(px(18.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .text_size(px(13.))
                    .text_color(theme::text_muted())
                    .hover(|s| s.bg(theme::button()).text_color(theme::text()))
                    .child(label)
            };
            let close = corner("tab-close", "\u{d7}")
                .tooltip(tooltip(if count > 1 {
                    "Close this tab and its panes"
                } else {
                    "Close this session (Ctrl+Shift+W)"
                }))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    // Close only: the click must not also select the tab underneath.
                    cx.stop_propagation();
                    this.services.sessions.borrow_mut().close_tab(tab_id);
                    this.services.notify_sessions(cx);
                    this.initial_focus(window, cx);
                }));
            let detach = corner("tab-detach", "\u{2197}")
                .tooltip(tooltip("Move this tab into its own window"))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    this.detach_tab(tab_id, window, cx);
                }));
            bar = bar.child(
                div()
                    .id(("tab", tab_id as usize))
                    .group(group.clone())
                    .relative()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .h(px(28.))
                    .px(px(10.))
                    .pr(px(48.))
                    .rounded_t(px(5.))
                    .text_size(px(13.))
                    .cursor_pointer()
                    .map(|t| {
                        if is_active {
                            t.bg(theme::bg()).text_color(theme::text())
                        } else if bell {
                            t.bg(theme::notice_bg()).text_color(theme::warning())
                        } else {
                            t.text_color(theme::text_muted())
                                .hover(|s| s.bg(theme::button()))
                        }
                    })
                    .when_some(tab_color, |t, c| t.border_t_2().border_color(c))
                    .child(div().size(px(8.)).rounded(px(4.)).bg(dot))
                    // A per-frame copy for drawing: `user@host` is machine data.
                    .child(SharedString::from(session.title.clone()))
                    .when(count > 1, |t| {
                        t.child(
                            div()
                                .text_size(px(11.))
                                .text_color(theme::text_muted())
                                .child(format!("{count} panes")),
                        )
                    })
                    .when_some(subtitle, |t, sub| {
                        t.child(
                            div()
                                .max_w(px(160.))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_size(px(11.))
                                .text_color(theme::text_muted())
                                .child(SharedString::from(sub)),
                        )
                    })
                    .when(asks, |t| {
                        t.child(div().text_color(theme::warning()).child("?"))
                    })
                    .child(
                        div()
                            .absolute()
                            .top(px(3.))
                            .right(px(4.))
                            .flex()
                            .gap(px(2.))
                            .invisible()
                            .group_hover(group, |s| s.visible())
                            .child(detach)
                            .child(close),
                    )
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.services.sessions.borrow_mut().activate_tab(tab_id);
                        this.focus_terminal(window, cx);
                        this.services.notify_sessions(cx);
                    })),
            );
        }
        bar.child(
            div()
                .id("tab-add")
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(26.))
                .rounded(px(5.))
                .text_size(px(16.))
                .text_color(theme::text_muted())
                .cursor_pointer()
                .hover(|s| s.bg(theme::button()))
                .child("+")
                .tooltip(tooltip("New SSH session (Ctrl+Shift+N)"))
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.new_session(&NewSession, window, cx)
                })),
        )
    }

    fn render_terminal_area(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let sessions = self.services.sessions.borrow();
        let area = div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .overflow_hidden()
            .bg(theme::bg());
        // The active tab's colour also frames the terminal (spec F11 "coloured tab border").
        let tab_color = sessions
            .active()
            .and_then(|s| s.target.as_ref())
            .and_then(|t| t.look.tab_color)
            .map(theme::rgba);
        let area = area.when_some(tab_color, |d, c| d.border_2().border_color(c));
        if sessions.active().is_none() {
            return area.child(self.home.clone());
        };
        drop(sessions);
        let save_offer = self.render_save_offer(cx);
        area.children(save_offer)
            .child(div().flex_1().min_h(px(0.)).child(self.panes.clone()))
            .when_some(self.prompt.clone(), |d, prompt| {
                d.child(
                    div()
                        .id("prompt-overlay")
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(theme::overlay_scrim())
                        .occlude()
                        .child(prompt),
                )
            })
    }

    /// The narrow bar on the far left: Sessions and SSH browser. Clicking the item shown
    /// folds the panel away; clicking the other switches to it.
    fn render_activity_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        use super::icon::{Icon, icon};
        let item = |id: &'static str, which: Icon, panel: LeftPanel, tip: &'static str| {
            let active = self.show_sidebar && self.left == panel;
            div()
                .id(id)
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .w_full()
                .h(px(42.))
                .cursor_pointer()
                .hover(|s| s.bg(theme::button_hover()))
                .when(active, |d| {
                    d.bg(theme::surface()).child(
                        div()
                            .absolute()
                            .left_0()
                            .top(px(8.))
                            .bottom(px(8.))
                            .w(px(3.))
                            .rounded(px(2.))
                            .bg(theme::accent()),
                    )
                })
                .child(icon(
                    which,
                    px(20.),
                    if active {
                        theme::accent()
                    } else {
                        theme::text_muted()
                    },
                ))
                .tooltip(tooltip(tip))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if this.show_sidebar && this.left == panel {
                        this.show_sidebar = false;
                    } else {
                        this.show_sidebar = true;
                        this.left = panel;
                    }
                    cx.notify();
                }))
        };
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(44.))
            .h_full()
            .bg(theme::panel())
            .border_r_1()
            .border_color(theme::border())
            .child(item(
                "activity-sessions",
                Icon::Server,
                LeftPanel::Sessions,
                "Sessions (Ctrl+Shift+S)",
            ))
            .child(item(
                "activity-browser",
                Icon::FolderTree,
                LeftPanel::Browser,
                "SSH browser (Ctrl+Shift+B)",
            ))
    }

    fn render_status_bar(&self) -> impl IntoElement {
        let minutes = self.services.settings.borrow().auto_lock_after().as_secs() / 60;
        let minutes = u32::try_from(minutes).unwrap_or(u32::MAX);
        let sessions = self.services.sessions.borrow();
        let left = match sessions.active() {
            Some(s) => {
                let size = s.terminal.size();
                let mut line = status_line(&s.title, &s.state, size.cols, size.rows);
                if let Some(saved) = s.saved_id() {
                    let state = self.services.status.state(saved);
                    if state != shellf_status::State::NotChecked {
                        line.push_str(" \u{b7} ");
                        line.push_str(&crate::status::describe(&state));
                    }
                }
                line
            }
            None => "Not connected".to_string(),
        };
        let summary = self.services.status.summary();
        let count = tab_count(sessions.layout().tabs_in(MAIN_WINDOW).count());
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .h(px(26.))
            .px(px(10.))
            .bg(theme::panel())
            .border_t_1()
            .border_color(theme::border())
            .text_size(px(12.))
            .text_color(theme::text_muted())
            .child(SharedString::from(left))
            .child(
                div()
                    .flex()
                    .gap(px(16.))
                    .child(count)
                    .when_some(summary, |d, text| d.child(SharedString::from(text)))
                    .child(auto_lock_status(minutes)),
            )
    }
}

impl Render for WorkspaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_prompt(window, cx);
        if self.notice.is_none() {
            self.notice = self.services.take_highlight_notice().map(Into::into);
        }
        let notice = self.notice.clone();
        let main = div()
            .flex()
            .flex_1()
            .min_h(px(0.))
            .child(self.render_activity_bar(cx))
            .when(self.show_sidebar, |d| match self.left {
                LeftPanel::Sessions => d.child(self.sidebar.clone()),
                LeftPanel::Browser => d.child(
                    div()
                        .flex_none()
                        .w(px(270.))
                        .h_full()
                        .bg(theme::panel())
                        .border_r_1()
                        .border_color(theme::border())
                        .child(self.file_panel.clone()),
                ),
            })
            .map(|d| match &self.map {
                Some((map, _)) => d.child(map.clone()),
                None => d.child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.))
                        .child(self.render_tab_bar(cx))
                        .child(self.render_terminal_area(cx)),
                ),
            });

        let overlay = |id: &'static str, child: gpui::AnyElement| {
            div()
                .id(id)
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(theme::overlay_scrim())
                .occlude()
                .child(child)
        };

        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .key_context("Workspace")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::toggle_sidebar))
            .on_action(cx.listener(Self::toggle_files))
            .on_action(cx.listener(Self::next_tab))
            .on_action(cx.listener(Self::prev_tab))
            .on_action(cx.listener(Self::close_tab))
            .on_action(cx.listener(Self::split_right))
            .on_action(cx.listener(Self::split_down))
            .on_action(cx.listener(Self::toggle_multiexec))
            .on_action(cx.listener(Self::focus_left))
            .on_action(cx.listener(Self::focus_right))
            .on_action(cx.listener(Self::focus_up))
            .on_action(cx.listener(Self::focus_down))
            .on_action(cx.listener(Self::focus_quick_connect))
            .on_action(cx.listener(Self::new_session))
            .on_action(cx.listener(Self::theme_picker_action))
            .on_action(cx.listener(Self::toggle_map))
            .on_drop(cx.listener(Self::drop_files))
            .bg(theme::bg())
            .text_color(theme::text())
            .child(self.render_toolbar(cx))
            .when_some(notice, |d, notice| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(12.))
                        .py(px(8.))
                        .bg(theme::notice_bg())
                        .text_size(px(13.))
                        .text_color(theme::warning())
                        .child(notice)
                        .child(button(
                            "notice-dismiss",
                            "Dismiss",
                            ButtonKind::Link,
                            true,
                            cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.notice = None;
                                cx.notify();
                            }),
                        )),
                )
            })
            .child(main)
            .child(self.render_status_bar())
            .when_some(self.connect_form.clone(), |d, form| {
                d.child(overlay("connect-overlay", form.into_any_element()))
            })
            .when_some(self.settings.clone(), |d, settings| {
                d.child(overlay("settings-overlay", settings.into_any_element()))
            })
            .when_some(self.tunnels.clone(), |d, tunnels| {
                d.child(overlay("tunnels-overlay", tunnels.into_any_element()))
            })
            .when_some(self.theme_picker.clone(), |d, picker| {
                // No scrim: the live preview must stay visible.
                d.child(div().absolute().top(px(48.)).right(px(16.)).child(picker))
            })
    }
}

// ----- Theme picker (spec F11) -----

impl WorkspaceView {
    fn theme_picker_action(
        &mut self,
        _: &OpenThemePicker,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match &self.theme_picker {
            // A second Ctrl+Shift+T closes it like Esc.
            Some(_) => self.close_theme_picker(true, window, cx),
            None => self.open_theme_picker(window, cx),
        }
    }

    fn open_theme_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(picker) = &self.theme_picker {
            picker.read(cx).focus(window);
            return;
        }
        let services = self.services.clone();
        let picker = cx.new(|cx| ThemePicker::new(services, cx));
        self._theme_picker_subscription = Some(cx.subscribe_in(
            &picker,
            window,
            |this, _, _: &ThemePickerClosed, window, cx| this.close_theme_picker(false, window, cx),
        ));
        picker.read(cx).focus(window);
        self.theme_picker = Some(picker);
        cx.notify();
    }

    /// `revert`: undo the preview (the picker already did when it closed itself).
    fn close_theme_picker(&mut self, revert: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.theme_picker = None;
        self._theme_picker_subscription = None;
        if revert {
            self.services.apply_appearance(cx);
        }
        self.initial_focus(window, cx);
        cx.notify();
    }

    /// Theme files dropped on the window are imported in the theme picker.
    fn drop_files(
        &mut self,
        paths: &gpui::ExternalPaths,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !has_theme_files(paths.paths()) {
            // Anything else dropped on the window uploads into the SSH browser's folder.
            let paths = paths.paths().to_vec();
            self.show_sidebar = true;
            self.left = LeftPanel::Browser;
            self.file_panel.update(cx, |p, cx| p.upload(paths, cx));
            return;
        }
        self.open_theme_picker(window, cx);
        let paths = paths.paths().to_vec();
        if let Some(picker) = &self.theme_picker {
            picker.update(cx, |p, cx| p.import(paths, cx));
        }
    }
}

// ----- Tunnel manager (spec F7) -----

impl WorkspaceView {
    fn open_tunnels(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tunnels.is_some() {
            return;
        }
        let services = self.services.clone();
        let manager = cx.new(|cx| super::tunnels::TunnelManager::new(services, window, cx));
        self._tunnels_subscription = Some(cx.subscribe_in(
            &manager,
            window,
            |this, _, _: &super::tunnels::TunnelsClosed, window, cx| {
                if let Some(t) = this.tunnels.take() {
                    t.update(cx, |t, cx| t.wipe(cx));
                }
                this._tunnels_subscription = None;
                this.initial_focus(window, cx);
                cx.notify();
            },
        ));
        manager.read(cx).focus(window);
        self.tunnels = Some(manager);
        cx.notify();
    }
}
