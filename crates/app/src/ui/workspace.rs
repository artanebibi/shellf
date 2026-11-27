//! The unlocked main window: the six empty regions of spec "UI layout", the settings
//! overlay and, with `--stress-tabs N`, placeholder terminal tabs for GPU measurements.
//!
//! This view exists only while the vault is unlocked; locking drops it with all its state.

use std::ops::Range;
use std::rc::Rc;

use gpui::{
    ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, HighlightStyle,
    SharedString, StyledText, Subscription, Window, div, prelude::*, px,
};
use shellf_vault::BackupPolicy;

use super::settings::{SettingsEvent, SettingsView};
use super::theme;
use super::widgets::{ButtonKind, button, disabled_field, tooltip};
use crate::actions::{NextTab, PrevTab, ToggleFilePanel, ToggleSidebar};
use crate::logic::format::auto_lock_status;
use crate::logic::slot::Generation;
use crate::logic::stress::{GRID_COLS, GRID_ROWS, cycle_index, generate_grid};
use crate::services::Services;

const LATER: &str = "Coming in a later version";

/// The workspace asks the root view to lock.
pub struct LockRequested;

/// One row of placeholder text with its coloured spans.
type StressRow = (SharedString, Vec<(Range<usize>, HighlightStyle)>);

/// One placeholder tab of the GPU stress mode.
struct StressTab {
    title: SharedString,
    rows: Vec<StressRow>,
}

impl StressTab {
    fn new(number: usize) -> Self {
        let rows = generate_grid(number as u64, GRID_ROWS, GRID_COLS)
            .into_iter()
            .map(|row| {
                let spans = row
                    .spans
                    .into_iter()
                    .map(|(range, colour)| {
                        (
                            range,
                            HighlightStyle {
                                color: Some(theme::terminal_palette(colour).into()),
                                ..Default::default()
                            },
                        )
                    })
                    .collect();
                (SharedString::from(row.text), spans)
            })
            .collect();
        Self {
            title: format!("Test tab {number}").into(),
            rows,
        }
    }
}

pub struct WorkspaceView {
    services: Rc<Services>,
    generation: Generation,
    focus_handle: FocusHandle,
    notice: Option<SharedString>,
    settings: Option<Entity<SettingsView>>,
    show_sidebar: bool,
    show_files: bool,
    tabs: Vec<StressTab>,
    active_tab: usize,
    _subscriptions: Vec<Subscription>,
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
        cx: &mut Context<Self>,
    ) -> Self {
        let tabs = services
            .stress_tabs
            .map(|n| (1..=n).map(StressTab::new).collect())
            .unwrap_or_default();
        if let Some(n) = services.stress_tabs {
            log::info!("GPU stress mode: {n} placeholder tabs");
        }
        let mut this = Self {
            services,
            generation,
            focus_handle: cx.focus_handle(),
            notice: None,
            settings: None,
            show_sidebar: true,
            show_files: true,
            tabs,
            active_tab: 0,
            _subscriptions: Vec::new(),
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

    /// Wipes secrets held by child views (the settings panel) before the workspace goes.
    pub fn wipe(&mut self, cx: &mut Context<Self>) {
        if let Some(settings) = self.settings.take() {
            settings.update(cx, |s, cx| s.wipe(cx));
        }
        self._subscriptions.clear();
    }

    fn open_settings(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.is_some() {
            return;
        }
        let services = self.services.clone();
        let generation = self.generation;
        let settings = cx.new(|cx| SettingsView::new(services, generation, window, cx));
        self._subscriptions.push(cx.subscribe_in(
            &settings,
            window,
            |this, _, event: &SettingsEvent, window, cx| match event {
                SettingsEvent::Close => this.close_settings(window, cx),
                SettingsEvent::Changed => cx.notify(),
            },
        ));
        settings.read(cx).focus(window);
        self.settings = Some(settings);
        cx.notify();
    }

    fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.wipe(cx);
        window.focus(&self.focus_handle);
        cx.notify();
    }

    fn toggle_sidebar(&mut self, _: &ToggleSidebar, _: &mut Window, cx: &mut Context<Self>) {
        self.show_sidebar = !self.show_sidebar;
        cx.notify();
    }

    fn toggle_files(&mut self, _: &ToggleFilePanel, _: &mut Window, cx: &mut Context<Self>) {
        self.show_files = !self.show_files;
        cx.notify();
    }

    fn next_tab(&mut self, _: &NextTab, _: &mut Window, cx: &mut Context<Self>) {
        self.active_tab = cycle_index(self.active_tab, self.tabs.len(), true);
        cx.notify();
    }

    fn prev_tab(&mut self, _: &PrevTab, _: &mut Window, cx: &mut Context<Self>) {
        self.active_tab = cycle_index(self.active_tab, self.tabs.len(), false);
        cx.notify();
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let later = |id: &'static str, label: &'static str| {
            button(id, label, ButtonKind::Normal, false, |_, _, _| {}).tooltip(tooltip(LATER))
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
                    .child(later("tb-new", "New"))
                    .child(later("tb-split", "Split"))
                    .child(later("tb-multiexec", "MultiExec"))
                    .child(later("tb-map", "Map"))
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
                disabled_field("quick-connect", "user@host:port")
                    .w(px(240.))
                    .tooltip(tooltip(LATER)),
            )
    }

    fn render_sidebar(&self) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(200.))
            .h_full()
            .gap(px(10.))
            .p(px(10.))
            .bg(theme::panel())
            .border_r_1()
            .border_color(theme::border())
            .child(disabled_field("session-search", "Search sessions").tooltip(tooltip(LATER)))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .text_size(px(13.))
                    .text_color(theme::text_muted())
                    .child("No sessions yet"),
            )
    }

    fn render_tab_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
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
        for (i, tab) in self.tabs.iter().enumerate() {
            let active = i == self.active_tab;
            bar = bar.child(
                div()
                    .id(("tab", i))
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(px(28.))
                    .px(px(12.))
                    .rounded_t(px(5.))
                    .text_size(px(13.))
                    .cursor_pointer()
                    .map(|t| {
                        if active {
                            t.bg(theme::bg()).text_color(theme::text())
                        } else {
                            t.text_color(theme::text_muted())
                                .hover(|s| s.bg(theme::button()))
                        }
                    })
                    .child(tab.title.clone())
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.active_tab = i;
                        cx.notify();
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
                .text_color(theme::text_disabled())
                .child("+")
                .tooltip(tooltip(LATER)),
        )
    }

    fn render_terminal_area(&self) -> impl IntoElement {
        let area = div()
            .flex()
            .flex_col()
            .flex_1()
            .overflow_hidden()
            .bg(theme::bg());
        match self.tabs.get(self.active_tab) {
            Some(tab) => area
                .p(px(6.))
                .font_family(theme::MONO_FONT)
                .text_size(px(13.))
                .line_height(px(16.))
                .text_color(theme::terminal_palette(7))
                .children(tab.rows.iter().map(|(text, spans)| {
                    div()
                        .flex_none()
                        .whitespace_nowrap()
                        .child(StyledText::new(text.clone()).with_highlights(spans.clone()))
                })),
            None => area.items_center().justify_center().child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::text())
                            .child("Your vault is unlocked."),
                    )
                    .child(
                        div()
                            .text_size(px(14.))
                            .text_color(theme::text_muted())
                            .child("SSH sessions arrive in the next version."),
                    ),
            ),
        }
    }

    fn render_file_panel(&self) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(180.))
            .h_full()
            .gap(px(10.))
            .p(px(10.))
            .bg(theme::panel())
            .border_l_1()
            .border_color(theme::border())
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::text())
                    .child("Files"),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(theme::text_muted())
                    .child("Open a session to browse its files."),
            )
    }

    fn render_status_bar(&self) -> impl IntoElement {
        let minutes = self.services.settings.borrow().auto_lock_after().as_secs() / 60;
        let minutes = u32::try_from(minutes).unwrap_or(u32::MAX);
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
            .child("Not connected")
            .child(
                div()
                    .flex()
                    .gap(px(16.))
                    .child("0 online \u{b7} 0 offline")
                    .child(auto_lock_status(minutes)),
            )
    }
}

impl Render for WorkspaceView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let notice = self.notice.clone();
        let main = div()
            .flex()
            .flex_1()
            .min_h(px(0.))
            .when(self.show_sidebar, |d| d.child(self.render_sidebar()))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.))
                    .child(self.render_tab_bar(cx))
                    .child(self.render_terminal_area()),
            )
            .when(self.show_files, |d| d.child(self.render_file_panel()));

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
            .when_some(self.settings.clone(), |d, settings| {
                d.child(
                    div()
                        .id("settings-overlay")
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(theme::overlay_scrim())
                        .occlude()
                        .child(settings),
                )
            })
    }
}
