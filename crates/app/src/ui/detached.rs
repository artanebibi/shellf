//! A tab in its own window (spec F4 "detach a tab into its own window"). The window shows
//! the tab's panes, their prompts and a status line, and a button that moves the tab back.
//!
//! Hard rule 6: these windows exist only while unlocked. Locking closes every one of them
//! at once (`Services::on_lock`) and their tabs go back to the main window, which then
//! shows only the unlock screen; the view also draws nothing if it ever renders locked.
//! Closing a detached window moves its tab back too: it never closes sessions.

use std::rc::Rc;

use gpui::{
    App, Bounds, ClickEvent, Context, Entity, FocusHandle, Focusable, SharedString, Subscription,
    TitlebarOptions, Window, WindowBounds, WindowOptions, div, prelude::*, size,
};

use super::theme::px;
use shellf_core::APP_NAME;

use super::panes::{PaneArea, state_dot, sync_prompt};
use super::prompt::PromptView;
use super::theme;
use super::widgets::tooltip;
use crate::actions::{
    CloseTab, FocusPaneDown, FocusPaneLeft, FocusPaneRight, FocusPaneUp, LockNow, NextTab, PrevTab,
    SplitDown, SplitRight, ToggleMultiExec,
};
use crate::logic::multiexec::label as multiexec_label;
use crate::logic::panes::{Axis, Direction, MAIN_WINDOW, TabId, WindowKey};
use crate::logic::tabs::status_line;
use crate::services::Services;
use crate::sessions::SessionId;

/// Moves tab `tab` into a new window. Does nothing while locked.
pub fn open(services: Rc<Services>, tab: TabId, cx: &mut App) {
    if !services.is_unlocked() {
        return;
    }
    let key = services.new_window_key();
    if !services.sessions.borrow_mut().move_tab(tab, key) {
        return;
    }
    let bounds = Bounds::centered(None, size(px(900.), px(600.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            // No machine data in the title: the taskbar shows it.
            title: Some(APP_NAME.into()),
            // Decision 151: the view draws its own title bar.
            appears_transparent: true,
            ..Default::default()
        }),
        window_min_size: Some(size(px(420.), px(280.))),
        ..Default::default()
    };
    let view_services = services.clone();
    let opened = cx.open_window(options, move |window, cx| {
        let close_services = view_services.clone();
        window.on_window_should_close(cx, move |_, cx| {
            // The close button brings the tab back to the main window.
            close_services.forget_window(key);
            close_services.notify_sessions(cx);
            true
        });
        cx.new(|cx| DetachedView::new(view_services, key, window, cx))
    });
    match opened {
        Ok(handle) => {
            services.windows.borrow_mut().push((key, handle.into()));
            log::info!("tab detached into window w{key}");
        }
        Err(err) => {
            log::warn!("could not open a window for a detached tab: {err}");
            services.sessions.borrow_mut().return_to_main(key);
        }
    }
    services.notify_sessions(cx);
}

pub struct DetachedView {
    services: Rc<Services>,
    key: WindowKey,
    focus_handle: FocusHandle,
    panes: Entity<PaneArea>,
    prompt: Option<Entity<PromptView>>,
    last_focused: Option<SessionId>,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for DetachedView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl DetachedView {
    fn new(
        services: Rc<Services>,
        key: WindowKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let panes = {
            let services = services.clone();
            cx.new(|cx| PaneArea::new(services, key, cx))
        };
        let subscriptions = vec![cx.observe_in(
            &services.sessions_changed,
            window,
            |this: &mut Self, _, window, cx| this.sessions_changed(window, cx),
        )];
        let this = Self {
            services,
            key,
            focus_handle: cx.focus_handle(),
            panes,
            prompt: None,
            last_focused: None,
            _subscriptions: subscriptions,
        };
        window.focus(&this.focus_handle);
        this
    }

    fn sessions_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.services.sessions.borrow().focused_in(self.key);
        if focused.is_none() {
            // Its last pane closed (or it was moved back): the window goes.
            self.services.forget_window(self.key);
            window.remove_window();
            return;
        }
        if focused != self.last_focused {
            self.last_focused = focused;
            if self.prompt.is_none() {
                self.focus_terminal(window, cx);
            }
        }
        cx.notify();
    }

    fn focus_terminal(&self, window: &mut Window, cx: &mut App) {
        self.panes.update(cx, |p, cx| p.focus_current(window, cx));
    }

    fn back_to_main(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tab = self
            .services
            .sessions
            .borrow()
            .layout()
            .active_tab(self.key)
            .map(|t| t.id);
        if let Some(tab) = tab {
            self.services
                .sessions
                .borrow_mut()
                .move_tab(tab, MAIN_WINDOW);
        }
        self.services.forget_window(self.key);
        self.services.notify_sessions(cx);
        window.remove_window();
    }

    fn split(&mut self, axis: Axis, window: &mut Window, cx: &mut Context<Self>) {
        self.services.split_focused(self.key, axis, cx);
        self.focus_terminal(window, cx);
    }

    fn focus_towards(&mut self, direction: Direction, window: &mut Window, cx: &mut Context<Self>) {
        let moved = self
            .services
            .sessions
            .borrow_mut()
            .focus_towards(self.key, direction);
        if let Some(id) = moved {
            self.panes.update(cx, |p, cx| p.focus_pane(id, window, cx));
            self.services.notify_sessions(cx);
        }
    }

    /// The window's title bar (decision 151): the tab's state and title, MultiExec and
    /// "Back to main window", then the window buttons.
    fn render_header(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        use super::title_bar::{bar_item, title_bar};
        use super::widgets::truncated;
        let sessions = self.services.sessions.borrow();
        let focused = sessions
            .focused_in(self.key)
            .and_then(|id| sessions.get(id));
        let own = sessions
            .layout()
            .active_tab(self.key)
            .and_then(|t| t.name.as_ref())
            .map(|n| n.0.clone());
        let (title, dot) = match focused {
            // A per-frame copy for drawing (machine data).
            Some(s) => (
                SharedString::from(s.tab_title(own.as_deref())),
                state_dot(&s.state),
            ),
            None => (SharedString::default(), theme::text_muted()),
        };
        let multiexec = sessions.multiexec().is_on();
        let count = sessions.multiexec_count();
        drop(sessions);
        let left = vec![
            div()
                .flex()
                .items_center()
                .min_w(px(0.))
                .gap(px(theme::space::SM))
                .px(px(theme::space::XS))
                .text_size(px(theme::text::MD))
                .text_color(theme::text())
                .child(div().flex_none().size(px(7.)).rounded_full().bg(dot))
                .child(truncated(title))
                .into_any_element(),
        ];
        let right = vec![
            bar_item(
                "dt-multiexec",
                multiexec_label(multiexec, count),
                multiexec,
                true,
                cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.services.sessions.borrow_mut().toggle_multiexec();
                    this.services.notify_sessions(cx);
                }),
            )
            .tooltip(tooltip(
                "Type into every highlighted pane at once (Ctrl+Shift+M)",
            ))
            .into_any_element(),
            bar_item(
                "dt-back",
                "Back to main window",
                false,
                true,
                cx.listener(|this, _: &ClickEvent, window, cx| this.back_to_main(window, cx)),
            )
            .tooltip(tooltip("Move this tab back into the main window"))
            .into_any_element(),
        ];
        title_bar(window, left, None, right)
    }

    fn render_status(&self) -> impl IntoElement {
        let sessions = self.services.sessions.borrow();
        let text = sessions
            .focused_in(self.key)
            .and_then(|id| sessions.get(id))
            .map(|s| {
                let size = s.terminal.size();
                status_line(&s.title, &s.state, size.cols, size.rows)
            })
            .unwrap_or_default();
        div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(theme::height::STATUS_BAR))
            .px(px(theme::space::MD + 2.))
            .bg(theme::titlebar())
            .border_t_1()
            .border_color(theme::border_subtle())
            .text_size(px(theme::text::SM))
            .text_color(theme::text_muted())
            .child(super::widgets::truncated(SharedString::from(text)))
    }
}

impl Render for DetachedView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.services.is_unlocked() {
            // Hard rule 6: never show a session while locked (the lock closes this window
            // before it could render; this is a second line of defence).
            return div()
                .size_full()
                .bg(theme::bg())
                .child(super::title_bar::simple_title_bar(window, APP_NAME))
                .into_any_element();
        }
        let focused = self.services.sessions.borrow().focused_in(self.key);
        let services = self.services.clone();
        if sync_prompt(&services, focused, &mut self.prompt, window, cx) {
            self.focus_terminal(window, cx);
        }
        window.set_rem_size(theme::rem_size());
        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .font_family(theme::UI_FONT)
            .text_size(px(theme::text::MD))
            .key_context("Workspace")
            .bg(theme::bg())
            .text_color(theme::text())
            .on_action(cx.listener(|this, _: &LockNow, _, cx| {
                this.services.lock_request.update(cx, |_, cx| cx.notify());
            }))
            .on_action(cx.listener(|this, _: &NextTab, window, cx| {
                this.services.sessions.borrow_mut().cycle(this.key, true);
                this.focus_terminal(window, cx);
                this.services.notify_sessions(cx);
            }))
            .on_action(cx.listener(|this, _: &PrevTab, window, cx| {
                this.services.sessions.borrow_mut().cycle(this.key, false);
                this.focus_terminal(window, cx);
                this.services.notify_sessions(cx);
            }))
            .on_action(cx.listener(|this, _: &CloseTab, _, cx| {
                let focused = this.services.sessions.borrow().focused_in(this.key);
                if let Some(id) = focused {
                    this.services.sessions.borrow_mut().close_pane(id);
                    this.services.notify_sessions(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &SplitRight, window, cx| {
                this.split(Axis::Horizontal, window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &SplitDown, window, cx| {
                    this.split(Axis::Vertical, window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &ToggleMultiExec, _, cx| {
                this.services.sessions.borrow_mut().toggle_multiexec();
                this.services.notify_sessions(cx);
            }))
            .on_action(cx.listener(|this, _: &FocusPaneLeft, window, cx| {
                this.focus_towards(Direction::Left, window, cx)
            }))
            .on_action(cx.listener(|this, _: &FocusPaneRight, window, cx| {
                this.focus_towards(Direction::Right, window, cx)
            }))
            .on_action(cx.listener(|this, _: &FocusPaneUp, window, cx| {
                this.focus_towards(Direction::Up, window, cx)
            }))
            .on_action(cx.listener(|this, _: &FocusPaneDown, window, cx| {
                this.focus_towards(Direction::Down, window, cx)
            }))
            .child(self.render_header(window, cx))
            // Decision 190: the focus target stops below the title bar, so the bar drags.
            .child(
                div()
                    .relative()
                    .track_focus(&self.focus_handle)
                    .flex_1()
                    .min_h(px(0.))
                    .child(self.panes.clone())
                    .when_some(self.prompt.clone(), |d, prompt| {
                        d.child(
                            div()
                                .id("dt-prompt-overlay")
                                .absolute()
                                .inset_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(theme::overlay_scrim())
                                .occlude()
                                .child(prompt),
                        )
                    }),
            )
            .child(self.render_status())
            .into_any_element()
    }
}
