//! The unlocked main window (spec "UI layout"): toolbar with quick connect, sessions
//! sidebar, tab bar, terminal area, file panel and status bar, plus the settings panel,
//! the connect form and session prompts as overlays.
//!
//! This view exists only while the vault is unlocked; locking drops it with all its state.
//! The SSH sessions themselves live in `Services` and survive the lock (decision 044).

use std::rc::Rc;

use gpui::{
    ClickEvent, Context, DragMoveEvent, Entity, EventEmitter, FocusHandle, Focusable, SharedString,
    Subscription, Window, div, prelude::*,
};

use super::theme::px;
use shellf_core::quick_connect;
use shellf_core::settings::SIDEBAR_WIDTH_RANGE;
use shellf_vault::BackupPolicy;

use super::panes::{DraggedTab, PaneArea, state_dot};
use super::prompt::PromptView;
use super::session_form::{FormStart, SessionForm, SessionFormEvent};
use super::settings::{SettingsEvent, SettingsView};
use super::sidebar::{SidebarEvent, SidebarView};
use super::text_field::{TextField, TextFieldEvent};
use super::theme;
use super::theme_picker::{ThemePicker, ThemePickerClosed, has_theme_files};
use super::widgets::{ButtonKind, button, error_text, tooltip, truncated};
use crate::actions::{
    CloseTab, FocusPaneDown, FocusPaneLeft, FocusPaneRight, FocusPaneUp, FocusQuickConnect,
    NewSession, NextTab, OpenMacros, OpenNetwork, OpenThemePicker, PrevTab, SplitDown, SplitRight,
    ToggleFilePanel, ToggleMap, ToggleMultiExec, ToggleRecording, ToggleSidebar,
};
use crate::logic::format::auto_lock_status;
use crate::logic::multiexec::label as multiexec_label;
use crate::logic::panes::{Axis, Direction, MAIN_WINDOW, TabId};

/// A tab's right-click menu while open.
struct TabMenu {
    tab: TabId,
    position: gpui::Point<gpui::Pixels>,
    /// Showing the colour choices (after "Colour…").
    colours: bool,
}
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

/// Width of the activity bar on the far left (at 100 %).
const ACTIVITY_BAR_WIDTH: f32 = 44.;

/// What a drag on the left panel's edge carries (decision 153).
#[derive(Clone, Copy)]
struct PanelResize;

impl Render for PanelResize {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // Nothing follows the pointer: the edge itself moves.
        div()
    }
}

/// The invisible strip on the left panel's right edge that resizes it.
fn panel_resize_handle() -> impl IntoElement {
    div()
        .id("left-panel-resize")
        .absolute()
        .top_0()
        .bottom_0()
        .right(px(-3.))
        .w(px(6.))
        .cursor_col_resize()
        .hover(|s| s.bg(theme::accent_soft()))
        .on_drag(PanelResize, |drag, _, _, cx| cx.new(|_| *drag))
}

/// One tab of the tab bar, for Ctrl+Tab.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TabSlot {
    Home,
    Network,
    Session(TabId),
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
    /// The connected session the SSH browser last opened for (feedback: connecting to
    /// a session, or moving the pointer over its pane, opens the browser on it).
    last_browser: Option<SessionId>,
    quick_connect: Entity<TextField>,
    quick_error: Option<SharedString>,
    connect_form: Option<Entity<SessionForm>>,
    sidebar: Entity<SidebarView>,
    /// The file panel on the right (spec F6), for the focused tab.
    file_panel: Entity<super::file_panel::FilePanel>,
    /// The tunnel manager dialog (spec F7), while open.
    tunnels: Option<Entity<super::tunnels::TunnelManager>>,
    _tunnels_subscription: Option<Subscription>,
    /// The macro editor (spec F8), while open.
    macros: Option<Entity<super::macro_editor::MacroEditor>>,
    _macros_subscription: Option<Subscription>,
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
    /// The Home tab is in the tab bar (feedback item 5; closed with its ×, opened
    /// again from the title bar).
    home_open: bool,
    /// The Network tab (decision 194), while open: TCP, UDP and quick checks.
    network: Option<Entity<super::network::NetworkView>>,
    /// The Network tab is the selected one.
    network_active: bool,
    /// The AI activity card's hide timer is set for this run (one timer per run).
    ai_activity_timer: std::cell::Cell<Option<std::time::Instant>>,
    /// The Home tab is the selected one.
    home_active: bool,
    /// A tab's right-click menu.
    tab_menu: Option<TabMenu>,
    /// The tab being renamed and its inline field (memory only).
    renaming: Option<(TabId, Entity<TextField>, Subscription)>,
    /// "Import sessions" (spec F10), while open.
    import: Option<(Entity<super::import::ImportView>, Subscription)>,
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
        let quick_connect = cx.new(|cx| {
            TextField::new(cx, "Quick connect  user@host:port", false, 1)
                .compact(Some(super::icon::Icon::Search))
        });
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
                        HomeAction::Import => this.open_import(window, cx),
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
            cx.observe(&services.ai.changed, |_, _, cx| cx.notify()),
            cx.observe_in(&services.sessions_changed, window, |this, _, window, cx| {
                this.follow_focus(window, cx);
                this.follow_browser();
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
            last_browser: None,
            quick_connect,
            quick_error: None,
            connect_form: None,
            sidebar,
            file_panel,
            home,
            tunnels: None,
            _tunnels_subscription: None,
            macros: None,
            _macros_subscription: None,
            save_offer: None,
            prompt: None,
            _subscriptions: subscriptions,
            map: None,
            _overlay_subscription: None,
            theme_picker: None,
            _theme_picker_subscription: None,
            home_open: true,
            network: None,
            network_active: false,
            ai_activity_timer: std::cell::Cell::new(None),
            home_active: true,
            tab_menu: None,
            renaming: None,
            import: None,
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
    /// Shows the SSH browser when its session changes to another connected one with the
    /// file panel on (a new connection, another focused tab, the pointer over a pane).
    fn follow_browser(&mut self) {
        let target = self.services.browser_session();
        let ready = target.is_some_and(|id| {
            let sessions = self.services.sessions.borrow();
            sessions.get(id).is_some_and(|s| {
                s.state == crate::logic::tabs::TabState::Connected
                    && s.target
                        .as_ref()
                        .is_some_and(|t| t.files.panel != shellf_core::FilePanel::Off)
            })
        });
        if ready && target != self.last_browser {
            self.last_browser = target;
            self.show_sidebar = true;
            self.left = LeftPanel::Browser;
        }
    }

    fn follow_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = self.services.sessions.borrow().active_id();
        if now == self.last_focused {
            return;
        }
        self.last_focused = now;
        // A session opened or another tab took over: leave the Home tab.
        if now.is_some() {
            self.home_active = false;
            self.network_active = false;
        }
        let overlay = self.settings.is_some()
            || self.connect_form.is_some()
            || self.prompt.is_some()
            || self.theme_picker.is_some()
            || self.tunnels.is_some()
            || self.macros.is_some()
            || self.import.is_some();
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
        if let Some(macros) = self.macros.take() {
            macros.update(cx, |m, cx| m.wipe(cx));
        }
        self._macros_subscription = None;
        self.save_offer = None;
        self._overlay_subscription = None;
        if self.theme_picker.take().is_some() {
            // Undo a preview that was never applied.
            self.services.apply_appearance(cx);
        }
        self._theme_picker_subscription = None;
    }

    fn open_settings(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        // The title bar item toggles the settings page.
        if self.settings.is_some() {
            self.close_settings(window, cx);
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
                SettingsEvent::Import => {
                    this.close_settings(window, cx);
                    this.open_import(window, cx);
                }
                SettingsEvent::Restore => cx.emit(RestoreRequested),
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
        self.cycle_tabs(true, window, cx);
    }

    fn prev_tab(&mut self, _: &PrevTab, window: &mut Window, cx: &mut Context<Self>) {
        self.cycle_tabs(false, window, cx);
    }

    /// AI access (decision 195): the oldest run waiting for Allow or Deny, over everything.
    fn render_ai_approval(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let (id, machine, command, line, left, allowed) = self.services.ai.first_approval()?;
        let add_services = self.services.clone();
        let more = self.services.ai.approvals_waiting().saturating_sub(1);
        let services = self.services.clone();
        let deny_services = self.services.clone();
        let label = |text: &'static str| {
            div()
                .text_size(px(theme::text::SM))
                .text_color(theme::text_muted())
                .child(text)
        };
        let card = div()
            .id("ai-approval")
            .w(px(520.))
            .max_w(gpui::relative(0.94))
            .flex()
            .flex_col()
            .gap(px(theme::space::MD))
            .p(px(20.))
            .rounded(px(theme::radius::LG))
            .bg(theme::surface())
            .border_1()
            .border_color(theme::accent())
            .shadow_md()
            .child(
                div()
                    .text_size(px(theme::text::LG))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(if allowed {
                        "The AI wants to run an allowed command"
                    } else {
                        "The AI wants to run a command that is not in your list"
                    }),
            )
            .child(label("Machine"))
            .child(
                div()
                    .min_w(px(0.))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child(SharedString::from(machine)),
            )
            .child(label(if allowed { "Command" } else { "Command line" }))
            .when(allowed, |d| {
                d.child(div().min_w(px(0.)).child(SharedString::from(command)))
            })
            .child(
                div()
                    .min_w(px(0.))
                    .p(px(theme::space::MD))
                    .rounded(px(theme::radius::MD))
                    .bg(theme::field_bg())
                    .border_1()
                    .border_color(theme::border())
                    .font_family(super::terminal_font::FAMILY)
                    .text_size(px(theme::text::SM))
                    .child(SharedString::from(line)),
            )
            .child(
                div()
                    .text_size(px(theme::text::SM))
                    .text_color(theme::text_muted())
                    .child(SharedString::from(format!(
                        "Denied by itself in about {left} s if nobody answers.{}",
                        if more > 0 {
                            format!(" {more} more waiting.")
                        } else {
                            String::new()
                        }
                    ))),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap(px(10.))
                    .child(button(
                        "ai-deny",
                        "Deny",
                        ButtonKind::Normal,
                        true,
                        move |_, _, cx| {
                            crate::ai_access::AiAccessService::decide(&deny_services, id, false, cx)
                        },
                    ))
                    .when(!allowed, |d| {
                        d.child(
                            button(
                                "ai-allow-add",
                                "Allow and add to my commands",
                                ButtonKind::Normal,
                                true,
                                move |_, _, cx| {
                                    crate::ai_access::AiAccessService::allow_and_add(
                                        &add_services,
                                        id,
                                        cx,
                                    )
                                },
                            )
                            .tooltip(tooltip("Next time this exact command runs without asking")),
                        )
                    })
                    .child(button(
                        "ai-allow",
                        "Allow once",
                        ButtonKind::Primary,
                        true,
                        move |_, _, cx| {
                            crate::ai_access::AiAccessService::decide(&services, id, true, cx)
                        },
                    )),
            );
        let _ = cx;
        Some(
            div()
                .id("ai-approval-scrim")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(theme::overlay_scrim())
                .occlude()
                .child(card)
                .into_any_element(),
        )
    }

    /// What the AI ran in the last few seconds, in full, at the bottom right (decision 195):
    /// commands that need no approval still show up where you are looking.
    fn render_ai_activity(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        const SHOW_FOR: std::time::Duration = std::time::Duration::from_secs(12);
        let recent: Vec<_> = self
            .services
            .ai
            .recent_runs()
            .into_iter()
            .filter(|r| r.0.elapsed() < SHOW_FOR)
            .collect();
        if recent.is_empty() {
            return None;
        }
        // Draw again when the newest one is due to go.
        let newest = recent.iter().map(|r| r.0).max()?;
        if self.ai_activity_timer.get() != Some(newest) {
            self.ai_activity_timer.set(Some(newest));
            let left =
                SHOW_FOR.saturating_sub(newest.elapsed()) + std::time::Duration::from_millis(50);
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(left).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
            .detach();
        }
        let mut card = div()
            .id("ai-activity")
            .absolute()
            .right(px(16.))
            .bottom(px(36.))
            .w(px(420.))
            .max_w(gpui::relative(0.9))
            .flex()
            .flex_col()
            .gap(px(theme::space::SM))
            .p(px(theme::space::LG))
            .rounded(px(theme::radius::LG))
            .bg(theme::surface())
            .border_1()
            .border_color(theme::accent())
            .shadow_md()
            .child(
                div()
                    .text_size(px(theme::text::SM))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme::accent())
                    .child("The AI ran"),
            );
        for (_, machine, line, outcome) in recent.into_iter().rev() {
            card = card.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(theme::text::SM))
                            .text_color(theme::text_muted())
                            .child(SharedString::from(format!("{machine} \u{b7} {outcome}"))),
                    )
                    .child(
                        div()
                            .min_w(px(0.))
                            .font_family(super::terminal_font::FAMILY)
                            .text_size(px(theme::text::SM))
                            .child(SharedString::from(line)),
                    ),
            );
        }
        Some(card.into_any_element())
    }

    /// The tabs of the tab bar in order: Home (when open), then every session tab.
    fn tab_slots(&self) -> Vec<TabSlot> {
        let sessions = self.services.sessions.borrow();
        let mut slots = Vec::new();
        if self.home_open || sessions.active().is_none() {
            slots.push(TabSlot::Home);
        }
        if self.network.is_some() {
            slots.push(TabSlot::Network);
        }
        slots.extend(
            sessions
                .layout()
                .tabs_in(MAIN_WINDOW)
                .map(|t| TabSlot::Session(t.id)),
        );
        slots
    }

    /// The selected tab of the tab bar.
    fn current_slot(&self) -> Option<TabSlot> {
        if self.network_shown() {
            return Some(TabSlot::Network);
        }
        if self.home_shown() {
            return Some(TabSlot::Home);
        }
        self.services
            .sessions
            .borrow()
            .layout()
            .active_tab(MAIN_WINDOW)
            .map(|t| TabSlot::Session(t.id))
    }

    /// Ctrl+Tab and Ctrl+Shift+Tab: the next or previous tab, wrapping around. Works from
    /// anywhere in the window (the root view passes the keys on when nothing has focus).
    pub fn cycle_tabs(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let slots = self.tab_slots();
        if slots.is_empty() {
            return;
        }
        let at = self
            .current_slot()
            .and_then(|c| slots.iter().position(|s| *s == c))
            .unwrap_or(0);
        let next = if forward {
            (at + 1) % slots.len()
        } else {
            (at + slots.len() - 1) % slots.len()
        };
        self.select_slot(slots[next], window, cx);
    }

    fn select_slot(&mut self, slot: TabSlot, window: &mut Window, cx: &mut Context<Self>) {
        self.renaming = None;
        match slot {
            TabSlot::Home => {
                self.home_open = true;
                self.home_active = true;
                self.network_active = false;
                window.focus(&self.focus_handle);
            }
            TabSlot::Network => {
                let network = match &self.network {
                    Some(n) => n.clone(),
                    None => {
                        let services = self.services.clone();
                        let view =
                            cx.new(|cx| super::network::NetworkView::new(services, window, cx));
                        self.network = Some(view.clone());
                        view
                    }
                };
                self.network_active = true;
                network.read(cx).focus(window, cx);
            }
            TabSlot::Session(tab) => {
                self.home_active = false;
                self.network_active = false;
                self.services.sessions.borrow_mut().activate_tab(tab);
                self.focus_terminal(window, cx);
                self.services.notify_sessions(cx);
            }
        }
        cx.notify();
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

    /// The title bar (decision 151): the actions on the left, quick connect in the middle,
    /// the panel toggles and the window buttons on the right. It replaces the toolbar.
    fn render_title_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        use super::icon::Icon;
        use super::title_bar::{bar_item, bar_separator, bar_toggle, title_bar};
        let (has_pane, multiexec, multiexec_count) = {
            let sessions = self.services.sessions.borrow();
            (
                sessions.active_id().is_some(),
                sessions.multiexec().is_on(),
                sessions.multiexec_count(),
            )
        };
        let left = vec![
            bar_item(
                "tb-new",
                "New",
                false,
                true,
                cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.new_session(&NewSession, window, cx)
                }),
            )
            .tooltip(tooltip("New SSH session (Ctrl+Shift+N)"))
            .into_any_element(),
            bar_item(
                "tb-split",
                "Split",
                false,
                has_pane,
                cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.split(Axis::Horizontal, window, cx)
                }),
            )
            .tooltip(tooltip("Split right (Ctrl+Shift+D) or down (Ctrl+Shift+E)"))
            .into_any_element(),
            bar_item(
                "tb-multiexec",
                multiexec_label(multiexec, multiexec_count),
                multiexec,
                true,
                cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.toggle_multiexec(&ToggleMultiExec, window, cx)
                }),
            )
            .tooltip(tooltip(
                "Type into every highlighted pane at once (Ctrl+Shift+M)",
            ))
            .into_any_element(),
            bar_item(
                "tb-tunnels",
                "Tunnels",
                self.tunnels.is_some(),
                true,
                cx.listener(|this, _: &ClickEvent, window, cx| this.open_tunnels(window, cx)),
            )
            .tooltip(tooltip("Local, remote and SOCKS tunnels"))
            .into_any_element(),
            self.render_macro_item(cx),
            bar_item(
                "tb-network",
                "Network",
                self.network_shown(),
                true,
                cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.open_network(&OpenNetwork, window, cx)
                }),
            )
            .tooltip(tooltip("TCP, UDP, port check, ping (Ctrl+Shift+P)"))
            .into_any_element(),
            bar_item(
                "tb-map",
                "Map",
                self.map.is_some(),
                true,
                cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.toggle_map(&ToggleMap, window, cx)
                }),
            )
            .tooltip(tooltip(if self.map.is_some() {
                "Back to the terminals (Ctrl+Shift+G)"
            } else {
                "Machine map (Ctrl+Shift+G)"
            }))
            .into_any_element(),
            bar_separator().into_any_element(),
            bar_item(
                "tb-lock",
                "Lock",
                false,
                true,
                cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(LockRequested)),
            )
            .tooltip(tooltip("Lock now (Ctrl+Shift+L)"))
            .into_any_element(),
            bar_item(
                "tb-settings",
                "Settings",
                self.settings.is_some(),
                true,
                cx.listener(Self::open_settings),
            )
            .into_any_element(),
        ];
        let center = div()
            .id("quick-connect-box")
            .relative()
            .w_full()
            .occlude()
            .child(self.quick_connect.clone())
            .when_some(self.quick_error.clone(), |d, e| {
                // Under the field, over the content, so the bar keeps its height.
                d.child(
                    div()
                        .absolute()
                        .top(gpui::relative(1.))
                        .left_0()
                        .right_0()
                        .mt(px(theme::space::XS))
                        .p(px(theme::space::SM))
                        .rounded(px(theme::radius::MD))
                        .bg(theme::surface())
                        .border_1()
                        .border_color(theme::error())
                        .child(error_text(e)),
                )
            })
            .into_any_element();
        let sessions_on = self.show_sidebar && self.left == LeftPanel::Sessions;
        let browser_on = self.show_sidebar && self.left == LeftPanel::Browser;
        let right = vec![
            bar_toggle(
                "tb-home",
                Icon::Home,
                self.home_shown(),
                "Home",
                cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.home_open = true;
                    this.home_active = true;
                    this.renaming = None;
                    window.focus(&this.focus_handle);
                    cx.notify();
                }),
            )
            .into_any_element(),
            bar_toggle(
                "tb-toggle-sidebar",
                Icon::PanelLeft,
                sessions_on,
                "Sessions panel (Ctrl+Shift+S)",
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    if this.show_sidebar && this.left == LeftPanel::Sessions {
                        this.show_sidebar = false;
                    } else {
                        this.show_sidebar = true;
                        this.left = LeftPanel::Sessions;
                    }
                    cx.notify();
                }),
            )
            .into_any_element(),
            bar_toggle(
                "tb-toggle-browser",
                Icon::FolderTree,
                browser_on,
                "SSH browser (Ctrl+Shift+B)",
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    if this.show_sidebar && this.left == LeftPanel::Browser {
                        this.show_sidebar = false;
                    } else {
                        this.show_sidebar = true;
                        this.left = LeftPanel::Browser;
                    }
                    cx.notify();
                }),
            )
            .into_any_element(),
        ];
        title_bar(window, left, Some(center), right)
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
                .text_size(px(theme::text::MD))
                .text_color(theme::text_muted())
                .child("Keep this connection for next time?")
                .child(
                    div()
                        .flex()
                        .flex_wrap()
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
        let home_shown = self.home_shown();
        let active_tab = if home_shown || self.network_shown() {
            None
        } else {
            layout.active_tab(MAIN_WINDOW).map(|t| t.id)
        };
        // Decision 151: flat tabs, full height, a hairline between them; the active tab
        // takes the terminal's background and an accent line on top.
        let mut bar = div()
            .id("tab-bar")
            .flex()
            .flex_none()
            .items_end()
            .h(px(theme::height::TAB_BAR))
            .bg(theme::panel())
            .border_b_1()
            .border_color(theme::border_subtle())
            .overflow_x_scroll();
        // The corner buttons (close, detach) appear in the tab's top-right corner while
        // the pointer is over the tab (requested 28 Nov 2026).
        let corner = |id: &'static str, index: usize, label: &'static str| {
            div()
                .id((id, index))
                .size(px(18.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(theme::radius::SM))
                .text_size(px(theme::text::MD))
                .text_color(theme::text_muted())
                .hover(|s| s.bg(theme::hover()).text_color(theme::text()))
                .child(label)
        };
        let tab_shell = |id: gpui::ElementId, group: SharedString, active: bool| {
            div()
                .id(id)
                .group(group)
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(theme::space::SM))
                .h_full()
                .max_w(px(280.))
                .pl(px(theme::space::LG))
                .border_r_1()
                .border_color(theme::border_subtle())
                .text_size(px(theme::text::MD))
                .cursor_pointer()
                .map(|t| {
                    if active {
                        // Feedback: the tab you are typing in is plain to see.
                        t.bg(theme::bg())
                            .text_color(theme::text())
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                    } else {
                        t.text_color(theme::text_muted())
                            .hover(|s| s.bg(theme::hover()).text_color(theme::text()))
                    }
                })
        };
        // Feedback item 5: the home screen is a tab too, the first one.
        if self.home_open || sessions.active().is_none() {
            let group = SharedString::from("tab-home");
            let close = corner("tab-home-close", 0, "\u{d7}")
                .tooltip(tooltip(
                    "Close the home tab (the house in the top bar opens it)",
                ))
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    this.home_open = false;
                    this.home_active = false;
                    this.initial_focus(window, cx);
                    cx.notify();
                }));
            bar = bar.child(
                tab_shell("tab-home".into(), group.clone(), home_shown)
                    .pr(px(28.))
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .right_0()
                            .h(px(2.))
                            .when(home_shown, |line| line.bg(theme::accent())),
                    )
                    .child(super::icon::icon(
                        super::icon::Icon::Home,
                        px(theme::height::ICON_SM),
                        if home_shown {
                            theme::accent()
                        } else {
                            theme::text_muted()
                        },
                    ))
                    .child("Home")
                    .when(self.home_open, |t| {
                        t.child(
                            div()
                                .absolute()
                                .top(px(8.))
                                .right(px(theme::space::SM))
                                .invisible()
                                .group_hover(group, |s| s.visible())
                                .child(close),
                        )
                    })
                    .on_mouse_down(
                        gpui::MouseButton::Middle,
                        cx.listener(|this, _: &gpui::MouseDownEvent, window, cx| {
                            if this.home_open {
                                cx.stop_propagation();
                                this.home_open = false;
                                this.home_active = false;
                                this.initial_focus(window, cx);
                                cx.notify();
                            }
                        }),
                    )
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.select_slot(TabSlot::Home, window, cx);
                    })),
            );
        }
        // The Network tab (decision 194), after Home.
        if self.network.is_some() {
            let shown = self.network_shown();
            let group = SharedString::from("tab-network");
            let close = corner("tab-network-close", 0, "\u{d7}")
                .tooltip(tooltip(
                    "Close the Network tab (stops every connection in it)",
                ))
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    this.close_network(window, cx);
                }));
            bar = bar.child(
                tab_shell("tab-network".into(), group.clone(), shown)
                    .pr(px(28.))
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .right_0()
                            .h(px(3.))
                            .when(shown, |line| line.bg(theme::accent())),
                    )
                    .when(shown, |t| {
                        t.child(
                            div()
                                .absolute()
                                .bottom_0()
                                .left_0()
                                .right_0()
                                .h(px(2.))
                                .bg(theme::accent()),
                        )
                    })
                    .child(super::icon::icon(
                        super::icon::Icon::Activity,
                        px(theme::height::ICON_SM),
                        if shown {
                            theme::accent()
                        } else {
                            theme::text_muted()
                        },
                    ))
                    .child("Network")
                    .child(
                        div()
                            .absolute()
                            .top(px(8.))
                            .right(px(theme::space::SM))
                            .invisible()
                            .group_hover(group, |s| s.visible())
                            .child(close),
                    )
                    .on_mouse_down(
                        gpui::MouseButton::Middle,
                        cx.listener(|this, _: &gpui::MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.close_network(window, cx);
                        }),
                    )
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.select_slot(TabSlot::Network, window, cx);
                    })),
            );
        }
        for tab in layout.tabs_in(MAIN_WINDOW) {
            let tab_id = tab.id;
            let panes = tab.root.panes();
            // The tab title and status follow the focused pane.
            let Some(session) = sessions.get(tab.focused) else {
                continue;
            };
            let is_active = active_tab == Some(tab_id);
            let dot = state_dot(&session.state);
            // A per-frame copy for drawing (machine data). Feedback item 6: never
            // the remote window title, which can hold the name of the user's own PC.
            let title =
                SharedString::from(session.tab_title(tab.name.as_ref().map(|n| n.0.as_str())));
            let bell = panes
                .iter()
                .any(|&p| sessions.get(p).is_some_and(|s| s.bell));
            let asks = panes
                .iter()
                .any(|&p| sessions.get(p).is_some_and(|s| s.has_dialog()));
            let count = panes.len();
            // The tab's own colour (right-click → Colour), else the one its session or
            // folder sets (spec F11).
            let tab_color = tab.color.and_then(theme::tab_color).or_else(|| {
                session
                    .target
                    .as_ref()
                    .and_then(|t| t.look.tab_color)
                    .map(theme::rgba)
            });
            let group = SharedString::from(format!("tab-{tab_id}"));
            let close = corner("tab-close", tab_id as usize, "\u{d7}")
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
            let detach = corner("tab-detach", tab_id as usize, "\u{2197}")
                .tooltip(tooltip("Move this tab into its own window"))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    this.detach_tab(tab_id, window, cx);
                }));
            let renaming = self
                .renaming
                .as_ref()
                .filter(|(t, _, _)| *t == tab_id)
                .map(|(_, field, _)| field.clone());
            let label = match renaming {
                Some(field) => div()
                    .w(px(160.))
                    .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, window, cx| {
                        if e.keystroke.key == "escape" {
                            cx.stop_propagation();
                            this.renaming = None;
                            this.focus_terminal(window, cx);
                            cx.notify();
                        }
                    }))
                    .child(field)
                    .into_any_element(),
                None => truncated(title.clone()).into_any_element(),
            };
            let drag = DraggedTab {
                tab: tab_id,
                panes: count,
                title,
            };
            bar = bar.child(
                tab_shell(("tab", tab_id as usize).into(), group.clone(), is_active)
                    .pr(px(48.))
                    .when(!is_active && bell, |t| {
                        t.bg(theme::notice_bg()).text_color(theme::warning())
                    })
                    // The top line: the tab's colour, else the accent on the active tab.
                    .child(div().absolute().top_0().left_0().right_0().map(|line| {
                        match (tab_color, is_active) {
                            (Some(c), true) => line.h(px(4.)).bg(c),
                            (Some(c), false) => line.h(px(2.)).bg(c).opacity(0.6),
                            (None, true) => line.h(px(3.)).bg(theme::accent()),
                            (None, false) => line,
                        }
                    }))
                    // The active tab also gets an accent line along its bottom edge.
                    .when(is_active, |t| {
                        t.child(
                            div()
                                .absolute()
                                .bottom_0()
                                .left_0()
                                .right_0()
                                .h(px(2.))
                                .bg(theme::accent()),
                        )
                    })
                    .child(div().flex_none().size(px(7.)).rounded_full().bg(dot))
                    .child(label)
                    .when(count > 1, |t| {
                        t.child(
                            div()
                                .flex_none()
                                .text_size(px(theme::text::XS))
                                .text_color(theme::text_muted())
                                .child(format!("{count} panes")),
                        )
                    })
                    .when(asks, |t| {
                        t.child(div().text_color(theme::warning()).child("?"))
                    })
                    .child(
                        div()
                            .absolute()
                            .top(px(8.))
                            .right(px(theme::space::SM))
                            .flex()
                            .gap(px(2.))
                            .invisible()
                            .group_hover(group, |s| s.visible())
                            .child(detach)
                            .child(close),
                    )
                    // Feedback item 6: drag to reorder, or onto a pane's edge to
                    // split there.
                    .on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone()))
                    .drag_over::<DraggedTab>(|s, _, _, _| s.bg(theme::accent_soft()))
                    .on_drop(cx.listener(move |this, d: &DraggedTab, _, cx| {
                        if this
                            .services
                            .sessions
                            .borrow_mut()
                            .reorder_tab(d.tab, tab_id)
                        {
                            this.services.notify_sessions(cx);
                        }
                    }))
                    // A middle click closes the tab, like in a browser.
                    .on_mouse_down(
                        gpui::MouseButton::Middle,
                        cx.listener(move |this, _: &gpui::MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.renaming = None;
                            this.services.sessions.borrow_mut().close_tab(tab_id);
                            this.services.notify_sessions(cx);
                            this.initial_focus(window, cx);
                        }),
                    )
                    .on_mouse_down(
                        gpui::MouseButton::Right,
                        cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.tab_menu = Some(TabMenu {
                                tab: tab_id,
                                position: e.position,
                                colours: false,
                            });
                            cx.notify();
                        }),
                    )
                    .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                        if this.renaming.as_ref().is_some_and(|(t, _, _)| *t == tab_id) {
                            return;
                        }
                        this.renaming = None;
                        this.home_active = false;
                        this.network_active = false;
                        this.services.sessions.borrow_mut().activate_tab(tab_id);
                        if e.click_count() >= 2 {
                            this.start_rename(tab_id, window, cx);
                        } else {
                            this.focus_terminal(window, cx);
                        }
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
                .size(px(theme::height::ICON_BUTTON))
                .m(px(theme::space::XS))
                .rounded(px(theme::radius::MD))
                .cursor_pointer()
                .hover(|s| s.bg(theme::hover()))
                .active(|s| s.bg(theme::active()))
                .child(super::icon::icon(
                    super::icon::Icon::Plus,
                    px(theme::height::ICON),
                    theme::text_muted(),
                ))
                .tooltip(tooltip("New SSH session (Ctrl+Shift+N)"))
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.new_session(&NewSession, window, cx)
                })),
        )
    }

    /// Opens "Import sessions" (spec F10) over the workspace.
    fn open_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.import.is_some() || !self.services.is_unlocked() {
            return;
        }
        let services = self.services.clone();
        let view = cx.new(|cx| super::import::ImportView::new(services, window, cx));
        let subscription = cx.subscribe_in(
            &view,
            window,
            |this, _, _: &super::import::ImportClosed, window, cx| {
                this.import = None;
                this.initial_focus(window, cx);
                cx.notify();
            },
        );
        view.read(cx).focus(window);
        self.import = Some((view, subscription));
        cx.notify();
    }

    /// The home screen is on screen: its tab is selected, or no session is open.
    fn home_shown(&self) -> bool {
        !self.network_shown()
            && ((self.home_open && self.home_active)
                || self.services.sessions.borrow().active().is_none())
    }

    /// The Network tab is open and selected.
    fn network_shown(&self) -> bool {
        self.network.is_some() && self.network_active
    }

    /// Closes the Network tab; every connection, server and check in it stops.
    fn close_network(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.network = None;
        self.network_active = false;
        self.initial_focus(window, cx);
        cx.notify();
    }

    fn open_network(&mut self, _: &OpenNetwork, window: &mut Window, cx: &mut Context<Self>) {
        if self.network_shown() {
            self.close_network(window, cx);
        } else {
            self.select_slot(TabSlot::Network, window, cx);
        }
    }

    /// Double-click or right-click → Rename: an inline field in the tab (memory only).
    fn start_rename(&mut self, tab: TabId, window: &mut Window, cx: &mut Context<Self>) {
        let current = {
            let sessions = self.services.sessions.borrow();
            sessions.layout().tab(tab).and_then(|t| {
                sessions
                    .get(t.focused)
                    .map(|s| s.tab_title(t.name.as_ref().map(|n| n.0.as_str())))
            })
        };
        let Some(current) = current else {
            return;
        };
        let field = cx.new(|cx| {
            let mut f = TextField::new(cx, "Tab name", false, 1).compact(None);
            f.set_text(&current, cx);
            f
        });
        let subscription = cx.subscribe_in(
            &field,
            window,
            move |this, field, event: &TextFieldEvent, window, cx| {
                if let TextFieldEvent::Submitted = event {
                    let name = field.read(cx).text().to_string();
                    this.services
                        .sessions
                        .borrow_mut()
                        .rename_tab(tab, Some(name));
                    this.renaming = None;
                    this.focus_terminal(window, cx);
                    this.services.notify_sessions(cx);
                }
            },
        );
        field.read(cx).focus(window);
        self.renaming = Some((tab, field, subscription));
        cx.notify();
    }

    /// The right-click menu of a tab: Rename, Colour, Detach, Close.
    fn render_tab_menu(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        use super::context_menu::{MenuItem, context_menu};
        let menu = self.tab_menu.as_ref()?;
        let tab = menu.tab;
        let dismiss = cx.listener(|this, _: &(), _, cx| {
            this.tab_menu = None;
            cx.notify();
        });
        let entity = cx.entity().downgrade();
        let with = move |f: fn(&mut Self, TabId, &mut Window, &mut Context<Self>)| {
            let entity = entity.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut gpui::App| {
                let _ = entity.update(cx, |this, cx| {
                    this.tab_menu = None;
                    f(this, tab, window, cx);
                    cx.notify();
                });
            }
        };
        let items = if menu.colours {
            let current = self
                .services
                .sessions
                .borrow()
                .layout()
                .tab(tab)
                .and_then(|t| t.color);
            let mut items = vec![
                MenuItem::new(
                    if current.is_none() {
                        "None  \u{2713}"
                    } else {
                        "None"
                    },
                    with(|this, tab, _, cx| {
                        this.services.sessions.borrow_mut().set_tab_color(tab, None);
                        this.services.notify_sessions(cx);
                    }),
                )
                .swatch(None),
            ];
            for (i, (name, _)) in theme::TAB_COLORS.iter().enumerate() {
                let entity = cx.entity().downgrade();
                let label = if current == Some(i) {
                    format!("{name}  \u{2713}")
                } else {
                    (*name).to_string()
                };
                items.push(
                    MenuItem::new(label, move |_, _, cx| {
                        let _ = entity.update(cx, |this, cx| {
                            this.tab_menu = None;
                            this.services
                                .sessions
                                .borrow_mut()
                                .set_tab_color(tab, Some(i));
                            this.services.notify_sessions(cx);
                        });
                    })
                    .swatch(theme::tab_color(i)),
                );
            }
            items
        } else {
            let entity = cx.entity().downgrade();
            vec![
                MenuItem::new("Rename\u{2026}", with(Self::start_rename)),
                MenuItem::new("Colour\u{2026}", move |_, _, cx| {
                    let _ = entity.update(cx, |this, cx| {
                        if let Some(menu) = &mut this.tab_menu {
                            menu.colours = true;
                        }
                        cx.notify();
                    });
                }),
                MenuItem::new("Move to its own window", with(Self::detach_tab)),
                MenuItem::new(
                    "Close tab",
                    with(|this, tab, window, cx| {
                        this.services.sessions.borrow_mut().close_tab(tab);
                        this.services.notify_sessions(cx);
                        this.initial_focus(window, cx);
                    }),
                )
                .danger(),
            ]
        };
        Some(context_menu(menu.position, items, move |window, cx| {
            dismiss(&(), window, cx)
        }))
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
        drop(sessions);
        if self.network_shown()
            && let Some(network) = &self.network
        {
            return area.border_0().child(network.clone());
        }
        if self.home_shown() {
            return area.child(self.home.clone());
        }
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
                .h(px(40.))
                .cursor_pointer()
                .hover(|s| s.bg(theme::hover()))
                .when(active, |d| {
                    d.child(
                        div()
                            .absolute()
                            .left_0()
                            .top(px(theme::space::MD))
                            .bottom(px(theme::space::MD))
                            .w(px(2.))
                            .bg(theme::accent()),
                    )
                })
                .child(icon(
                    which,
                    px(18.),
                    if active {
                        theme::text()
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
            .w(px(ACTIVITY_BAR_WIDTH))
            .h_full()
            .pt(px(theme::space::XS))
            .bg(theme::titlebar())
            .border_r_1()
            .border_color(theme::border_subtle())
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
            // Feedback: Settings at the bottom left, like VS Code's gear.
            .child(div().flex_1())
            .child({
                let open = self.settings.is_some();
                div()
                    .id("activity-settings")
                    .flex()
                    .items_center()
                    .justify_center()
                    .w_full()
                    .h(px(40.))
                    .mb(px(theme::space::XS))
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::hover()))
                    .child(icon(
                        Icon::Settings,
                        px(18.),
                        if open {
                            theme::text()
                        } else {
                            theme::text_muted()
                        },
                    ))
                    .tooltip(tooltip("Settings"))
                    .on_click(cx.listener(Self::open_settings))
            })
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
            .gap(px(theme::space::XL))
            .h(px(theme::height::STATUS_BAR))
            .px(px(theme::space::MD + 2.))
            .bg(theme::titlebar())
            .border_t_1()
            .border_color(theme::border_subtle())
            .text_size(px(theme::text::SM))
            .text_color(theme::text_muted())
            .child(truncated(SharedString::from(left)))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap(px(theme::space::XL))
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
        let left_width = self.services.settings.borrow().sidebar.width();
        let main = div()
            .id("workspace-main")
            .flex()
            .flex_1()
            .min_h(px(0.))
            .child(self.render_activity_bar(cx))
            .when(self.show_sidebar, |d| {
                let panel = match self.left {
                    LeftPanel::Sessions => self.sidebar.clone().into_any_element(),
                    LeftPanel::Browser => self.file_panel.clone().into_any_element(),
                };
                d.child(
                    div()
                        .relative()
                        .flex()
                        .flex_none()
                        .w(px(left_width))
                        .h_full()
                        .bg(theme::panel())
                        .border_r_1()
                        .border_color(theme::border_subtle())
                        .child(div().size_full().min_w(px(0.)).child(panel))
                        .child(panel_resize_handle()),
                )
            })
            // Decision 153: dragging the panel's edge sets its width (saved in settings).
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<PanelResize>, window, _cx| {
                    let scale = theme::scale();
                    let left = event.bounds.origin.x + px(ACTIVITY_BAR_WIDTH);
                    let width = f32::from(event.event.position.x - left) / scale;
                    let (min, max) = SIDEBAR_WIDTH_RANGE;
                    let width = width.clamp(min, max);
                    let mut settings = this.services.settings.borrow_mut();
                    if (settings.sidebar.width - width).abs() >= 0.5 {
                        settings.sidebar.width = width;
                        window.refresh();
                    }
                }),
            )
            .on_drop(cx.listener(|this, _: &PanelResize, _, cx| {
                this.services.save_settings(cx).detach();
            }))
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
            .on_action(cx.listener(Self::toggle_recording))
            .on_action(cx.listener(Self::open_macros_action))
            .on_action(cx.listener(Self::open_network))
            .on_drop(cx.listener(Self::drop_files))
            .bg(theme::bg())
            .text_color(theme::text())
            .child(self.render_title_bar(window, cx))
            // Decision 190: the focus target stops below the title bar, so the bar drags.
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.))
                    .track_focus(&self.focus_handle)
                    .when_some(notice, |d, notice| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .px(px(12.))
                                .py(px(8.))
                                .bg(theme::notice_bg())
                                .text_size(px(theme::text::MD))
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
                    .map(|d| match self.settings.clone() {
                        // Decision 154: Settings is a page in place of the panels and terminals.
                        Some(settings) => {
                            d.child(div().flex().flex_1().min_h(px(0.)).child(settings))
                        }
                        None => d.child(main),
                    })
                    .child(self.render_status_bar()),
            )
            .when_some(self.connect_form.clone(), |d, form| {
                d.child(overlay("connect-overlay", form.into_any_element()))
            })
            .when_some(self.tunnels.clone(), |d, tunnels| {
                d.child(overlay("tunnels-overlay", tunnels.into_any_element()))
            })
            .when_some(self.macros.clone(), |d, macros| {
                d.child(overlay("macros-overlay", macros.into_any_element()))
            })
            .when_some(self.import.as_ref().map(|(v, _)| v.clone()), |d, view| {
                d.child(overlay("import-overlay", view.into_any_element()))
            })
            .when_some(self.theme_picker.clone(), |d, picker| {
                // No scrim: the live preview must stay visible.
                d.child(div().absolute().top(px(48.)).right(px(16.)).child(picker))
            })
            .children(self.render_tab_menu(cx))
            .children(self.render_ai_approval(cx))
            .children(self.render_ai_activity(cx))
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

/// Settings asked to restore from a backup: the root view locks, then shows the restore
/// screen (spec F9).
pub struct RestoreRequested;

impl EventEmitter<RestoreRequested> for WorkspaceView {}

// ----- Macros (spec F8) -----

impl WorkspaceView {
    /// The title bar's macro item: "Macros", or a red "Recording… Stop" while recording, or
    /// "Macro running… Stop" during a replay.
    fn render_macro_item(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        use super::title_bar::bar_item;
        if self.services.recording_pane().is_some() {
            return bar_item(
                "tb-recording",
                "\u{25cf} Recording\u{2026} Stop",
                true,
                true,
                cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.toggle_recording(&ToggleRecording, window, cx)
                }),
            )
            .bg(theme::error())
            .text_color(theme::accent_text())
            .hover(|s| s.bg(theme::error()).text_color(theme::accent_text()))
            .tooltip(tooltip(
                "Recording every key typed in this pane, passwords too. Click or press \
                 Ctrl+Shift+R to stop and name the macro.",
            ))
            .into_any_element();
        }
        if self.services.macro_running() {
            return bar_item(
                "tb-macro-running",
                "Macro running\u{2026} Stop",
                true,
                true,
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.services.stop_macro(cx);
                    cx.notify();
                }),
            )
            .tooltip(tooltip("Stop the macro (Esc in the terminal)"))
            .into_any_element();
        }
        bar_item(
            "tb-macros",
            "Macros",
            self.macros.is_some(),
            true,
            cx.listener(|this, _: &ClickEvent, window, cx| this.open_macros(None, window, cx)),
        )
        .tooltip(tooltip(
            "Macros: edit and run (Ctrl+Shift+O), record in this pane (Ctrl+Shift+R)",
        ))
        .into_any_element()
    }

    fn open_macros_action(&mut self, _: &OpenMacros, window: &mut Window, cx: &mut Context<Self>) {
        self.open_macros(None, window, cx);
    }

    fn open_macros(
        &mut self,
        select: Option<shellf_core::MacroId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.services.is_unlocked() {
            return;
        }
        if let Some(editor) = &self.macros {
            if let Some(id) = select {
                editor.update(cx, |e, cx| e.select(id, window, cx));
            }
            return;
        }
        let services = self.services.clone();
        let editor =
            cx.new(|cx| super::macro_editor::MacroEditor::new(services, select, window, cx));
        self._macros_subscription = Some(cx.subscribe_in(
            &editor,
            window,
            |this, _, _: &super::macro_editor::MacrosClosed, window, cx| {
                if let Some(m) = this.macros.take() {
                    m.update(cx, |m, cx| m.wipe(cx));
                }
                this._macros_subscription = None;
                this.initial_focus(window, cx);
                cx.notify();
            },
        ));
        editor.read(cx).focus(window);
        self.macros = Some(editor);
        cx.notify();
    }

    /// Ctrl+Shift+R: starts recording in the focused pane, or stops, saves the recording
    /// and opens it in the macro editor to be named.
    fn toggle_recording(
        &mut self,
        _: &ToggleRecording,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.services.recording_pane().is_some() {
            let name = format!(
                "Recorded {}",
                crate::logic::time::stamp_minutes(std::time::SystemTime::now())
            );
            let task = self.services.stop_recording(name, cx);
            cx.spawn_in(window, async move |this, cx| {
                let result = task.await;
                let _ = this.update_in(cx, |this, window, cx| {
                    match result {
                        Ok(Some(id)) => this.open_macros(Some(id), window, cx),
                        Ok(None) => {
                            this.notice = Some("Nothing was typed, so no macro was saved.".into())
                        }
                        Err(e) => {
                            this.notice = Some(format!("The macro was not saved: {e}").into())
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
            return;
        }
        let Some(pane) = self.services.sessions.borrow().active_id() else {
            self.notice =
                Some("Open a session first: a macro records what you type in a terminal.".into());
            cx.notify();
            return;
        };
        if self.services.start_recording(pane, cx) {
            let seen = self.services.settings.borrow().macro_record_notice_seen;
            if !seen {
                self.notice = Some(
                    "Recording a macro: everything you type in this pane is recorded, \
                     passwords included, and kept encrypted in the vault. Press Ctrl+Shift+R \
                     again to stop."
                        .into(),
                );
                self.services.settings.borrow_mut().macro_record_notice_seen = true;
                self.services.save_settings(cx).detach();
            }
            self.initial_focus(window, cx);
        }
        cx.notify();
    }
}
