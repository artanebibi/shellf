//! The terminal area of one window (spec F4 split view, F5 MultiExec): the active tab's
//! panes, each with its own terminal view, the dividers between them (drag to resize),
//! a slim header per pane when there is more than one, and the MultiExec border.
//!
//! The pane layout itself lives in the session manager (`logic::panes`), so it survives a
//! lock; this view only draws it and keeps one terminal view per pane of its window.

use std::rc::Rc;

use gpui::{
    ClickEvent, Context, DragMoveEvent, Entity, Rgba, SharedString, Subscription, Window, div,
    prelude::*, relative,
};

use super::theme::px;

use super::prompt::PromptView;
use super::terminal_view::TerminalView;
use super::theme;
use super::widgets::{ButtonKind, button, tooltip};
use crate::logic::panes::{Axis, MAX_PANES, Node, Side, TabId, WindowKey};
use crate::logic::tabs::TabState;
use crate::services::Services;
use crate::sessions::SessionId;

/// What a divider drag carries: the tab and the split's key (`Node::split_key`).
#[derive(Clone, Copy)]
struct DividerDrag {
    tab: TabId,
    key: SessionId,
}

impl Render for DividerDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // Nothing follows the pointer: the divider itself moves.
        div()
    }
}

/// What dragging a tab carries (owner feedback item 6): dropped on another tab it
/// reorders, dropped on a pane's edge its panes join that pane's tab.
#[derive(Clone)]
pub struct DraggedTab {
    pub tab: TabId,
    /// How many panes the tab holds (a tab with four cannot join another).
    pub panes: usize,
    /// Drawn under the pointer while dragging (a per-frame copy of the tab's title).
    pub title: SharedString,
}

impl Render for DraggedTab {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(theme::space::LG))
            .py(px(theme::space::XS))
            .rounded(px(theme::radius::MD))
            .bg(theme::surface())
            .border_1()
            .border_color(theme::accent())
            .shadow_md()
            .text_size(px(theme::text::MD))
            .text_color(theme::text())
            .child(self.title.clone())
    }
}

/// The four edge zones a dragged tab can be dropped on, as (side, left, top, width,
/// height) fractions of the pane.
const DROP_ZONES: [(Side, f32, f32, f32, f32); 4] = [
    (Side::Left, 0., 0., 0.25, 1.),
    (Side::Right, 0.75, 0., 0.25, 1.),
    (Side::Top, 0.25, 0., 0.5, 0.3),
    (Side::Bottom, 0.25, 0.7, 0.5, 0.3),
];

/// What one pane shows besides its terminal, read once per frame.
struct PaneInfo {
    title: SharedString,
    dot: Rgba,
    asks: bool,
    banner: Option<SharedString>,
    notice: Option<SharedString>,
    multiexec: bool,
}

/// The status dot colour of a session state.
pub fn state_dot(state: &TabState) -> Rgba {
    match state {
        TabState::Connected => theme::success(),
        TabState::Connecting | TabState::Authenticating => theme::warning(),
        TabState::Disconnected { .. } => theme::error(),
    }
}

pub struct PaneArea {
    services: Rc<Services>,
    window_key: WindowKey,
    /// One terminal view per pane of this window's tabs (a handful, so a small list).
    views: Vec<(SessionId, Entity<TerminalView>)>,
    _subscriptions: Vec<Subscription>,
}

impl PaneArea {
    pub fn new(services: Rc<Services>, window_key: WindowKey, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![cx.observe(&services.sessions_changed, |_, _, cx| cx.notify())];
        Self {
            services,
            window_key,
            views: Vec::new(),
            _subscriptions: subscriptions,
        }
    }

    /// The terminal view of pane `id`, made on first use.
    fn view_for(
        &mut self,
        id: SessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<TerminalView> {
        if let Some((_, view)) = self.views.iter().find(|(s, _)| *s == id) {
            return view.clone();
        }
        let services = self.services.clone();
        let view = cx.new(|cx| TerminalView::new(services, id, window, cx));
        self.views.push((id, view.clone()));
        view
    }

    /// Drops the views of panes that closed or left this window.
    fn prune(&mut self) {
        let sessions = self.services.sessions.borrow();
        let layout = sessions.layout();
        let key = self.window_key;
        self.views
            .retain(|(id, _)| layout.tab_of(*id).is_some_and(|t| t.window == key));
    }

    /// Keyboard focus to pane `id`.
    pub fn focus_pane(&mut self, id: SessionId, window: &mut Window, cx: &mut Context<Self>) {
        let view = self.view_for(id, window, cx);
        view.read(cx).focus(window);
    }

    /// Keyboard focus to the focused pane of this window's active tab. False if there is
    /// none.
    pub fn focus_current(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let focused = self.services.sessions.borrow().focused_in(self.window_key);
        match focused {
            Some(id) => {
                self.focus_pane(id, window, cx);
                true
            }
            None => false,
        }
    }

    fn pane_info(&self, id: SessionId) -> Option<PaneInfo> {
        let sessions = self.services.sessions.borrow();
        let s = sessions.get(id)?;
        let notice = match &s.state {
            TabState::Disconnected { reason } => Some(if let Some(secs) = s.retry_in() {
                crate::logic::reconnect::banner(secs)
            } else if s.target.is_some() {
                format!("{reason} Press R to reconnect.")
            } else {
                reason.clone()
            }),
            _ => None,
        };
        Some(PaneInfo {
            // A per-frame copy for drawing: `user@host` is machine data.
            title: SharedString::from(s.display_name()),
            dot: state_dot(&s.state),
            asks: s.has_dialog(),
            banner: s.banner.clone().map(SharedString::from),
            notice: notice.map(SharedString::from),
            multiexec: sessions.multiexec().is_target(id),
        })
    }

    fn render_node(
        &mut self,
        node: &Node<SessionId>,
        tab: TabId,
        focused: SessionId,
        framed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        match node {
            Node::Pane(id) => self.render_pane(*id, focused, framed, window, cx),
            Node::Split {
                axis,
                ratio,
                first,
                second,
            } => {
                let key = Node::split_key(second);
                let axis = *axis;
                let first = self.render_node(first, tab, focused, framed, window, cx);
                let second = self.render_node(second, tab, focused, framed, window, cx);
                let services = self.services.clone();
                let divider = div()
                    .id(("pane-divider", key as usize))
                    .flex_none()
                    .bg(theme::border())
                    .hover(|s| s.bg(theme::accent()))
                    .map(|d| match axis {
                        Axis::Horizontal => d.w(px(4.)).h_full().cursor_col_resize(),
                        Axis::Vertical => d.h(px(4.)).w_full().cursor_row_resize(),
                    })
                    .on_drag(DividerDrag { tab, key }, |drag, _, _, cx| cx.new(|_| *drag));
                div()
                    .id(("pane-split", key as usize))
                    .flex()
                    .size_full()
                    .min_w(px(0.))
                    .min_h(px(0.))
                    .map(|d| match axis {
                        Axis::Horizontal => d.flex_row(),
                        Axis::Vertical => d.flex_col(),
                    })
                    .on_drag_move(move |event: &DragMoveEvent<DividerDrag>, window, cx| {
                        let drag = *event.drag(cx);
                        if drag.tab != tab || drag.key != key {
                            return;
                        }
                        let b = event.bounds;
                        let p = event.event.position;
                        let ratio = match axis {
                            Axis::Horizontal => {
                                (f32::from(p.x - b.origin.x)) / f32::from(b.size.width).max(1.)
                            }
                            Axis::Vertical => {
                                (f32::from(p.y - b.origin.y)) / f32::from(b.size.height).max(1.)
                            }
                        };
                        if services.sessions.borrow_mut().set_ratio(tab, key, ratio) {
                            window.refresh();
                        }
                    })
                    .child(
                        div()
                            .flex_none()
                            .overflow_hidden()
                            .map(|d| match axis {
                                Axis::Horizontal => d.w(relative(*ratio)).h_full(),
                                Axis::Vertical => d.h(relative(*ratio)).w_full(),
                            })
                            .child(first),
                    )
                    .child(divider)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .min_h(px(0.))
                            .overflow_hidden()
                            .child(second),
                    )
                    .into_any_element()
            }
        }
    }

    fn render_pane(
        &mut self,
        id: SessionId,
        focused: SessionId,
        framed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let Some(info) = self.pane_info(id) else {
            return div().into_any_element();
        };
        let view = self.view_for(id, window, cx);
        let monitor_bar = {
            let (enabled, autocomplete) = {
                let settings = self.services.settings.borrow();
                (settings.remote_monitoring, settings.terminal.autocomplete)
            };
            let mut sessions = self.services.sessions.borrow_mut();
            crate::monitoring::sync(&mut sessions, id, enabled);
            crate::completion::sync(&mut sessions, id, autocomplete);
            sessions
                .get(id)
                .filter(|s| enabled && s.state == TabState::Connected)
                .and_then(|s| super::monitor_bar::render(&s.monitor))
        };
        let multiexec_on = self.services.sessions.borrow().multiexec().is_on();
        let is_focused = id == focused;
        // Owner feedback: with several panes, the one you type in has an accent frame and
        // the others are dimmed. MultiExec panes keep their accent frame.
        let border = if info.multiexec || (framed && is_focused) {
            Some(theme::accent())
        } else if framed {
            Some(theme::border_subtle())
        } else {
            None
        };
        let dim = framed && !is_focused && !info.multiexec;
        let header = framed.then(|| {
            let check = multiexec_on.then(|| {
                let label = if info.multiexec {
                    "\u{2611} MultiExec"
                } else {
                    "\u{2610} MultiExec"
                };
                div()
                    .id(("pane-multiexec", id as usize))
                    .px(px(6.))
                    .rounded(px(theme::radius::MD))
                    .cursor_pointer()
                    .text_color(if info.multiexec {
                        theme::accent()
                    } else {
                        theme::text_muted()
                    })
                    .hover(|s| s.bg(theme::hover()))
                    .child(label)
                    .tooltip(tooltip(
                        "Send typed input to this pane while MultiExec is on",
                    ))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.services
                            .sessions
                            .borrow_mut()
                            .toggle_multiexec_pane(id);
                        this.services.notify_sessions(cx);
                    }))
            });
            div()
                .id(("pane-header", id as usize))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .h(px(22.))
                .px(px(6.))
                .text_size(px(theme::text::SM))
                .bg(if is_focused {
                    theme::surface()
                } else {
                    theme::panel()
                })
                .text_color(if is_focused {
                    theme::accent()
                } else {
                    theme::text_muted()
                })
                .when(is_focused, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
                .child(
                    div()
                        .size(px(7.))
                        .rounded(px(theme::radius::MD))
                        .bg(info.dot),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .child(info.title.clone()),
                )
                .when(info.asks, |d| {
                    d.child(div().text_color(theme::warning()).child("?"))
                })
                .children(check)
                .child(
                    div()
                        .id(("pane-close", id as usize))
                        .px(px(4.))
                        .rounded(px(theme::radius::MD))
                        .cursor_pointer()
                        .hover(|s| s.bg(theme::hover()).text_color(theme::text()))
                        .child("\u{d7}")
                        .tooltip(tooltip("Close this pane (Ctrl+Shift+W)"))
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            cx.stop_propagation();
                            this.services.sessions.borrow_mut().close_pane(id);
                            this.services.notify_sessions(cx);
                            this.focus_current(window, cx);
                        })),
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.focus_pane(id, window, cx);
                }))
        });
        let banner = info.banner.clone().map(|banner| {
            div()
                .flex()
                .flex_none()
                .items_start()
                .justify_between()
                .gap(px(12.))
                .px(px(12.))
                .py(px(8.))
                .bg(theme::surface())
                .text_size(px(theme::text::MD))
                .text_color(theme::text_muted())
                .child(
                    div()
                        .font_family(super::terminal_font::FAMILY)
                        .child(banner),
                )
                .child(button(
                    ("banner-dismiss", id as usize),
                    "Dismiss",
                    ButtonKind::Link,
                    true,
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.services.sessions.borrow_mut().dismiss_banner(id);
                        cx.notify();
                    }),
                ))
        });
        let notice = info.notice.clone().map(|text| {
            div()
                .flex_none()
                .px(px(12.))
                .py(px(6.))
                .bg(theme::notice_bg())
                .text_size(px(theme::text::MD))
                .text_color(theme::warning())
                .child(text)
        });
        let zones = if cx.has_active_drag() {
            self.drop_zones(id, cx)
        } else {
            Vec::new()
        };
        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .min_w(px(0.))
            .min_h(px(0.))
            .overflow_hidden()
            .when_some(border, |d, c| d.border_2().border_color(c))
            // Owner feedback: the SSH browser follows the connected pane under the pointer.
            .when(self.window_key == crate::logic::panes::MAIN_WINDOW, |d| {
                d.on_mouse_move(cx.listener(move |this, _: &gpui::MouseMoveEvent, _, cx| {
                    let services = &this.services;
                    let (connected, active) = {
                        let sessions = services.sessions.borrow();
                        let connected = sessions
                            .get(id)
                            .is_some_and(|s| s.state == TabState::Connected);
                        (connected, sessions.active_id())
                    };
                    if connected && services.browser_hover.get() != Some((id, active)) {
                        services.browser_hover.set(Some((id, active)));
                        services.notify_sessions(cx);
                    }
                }))
            })
            .children(header)
            .children(banner)
            .children(notice)
            .child(div().flex_1().min_h(px(0.)).child(view))
            .children(monitor_bar)
            .when(dim, |d| {
                // No listeners: clicks go through to the terminal under it.
                d.child(div().absolute().inset_0().bg(gpui::hsla(0., 0., 0., 0.22)))
            })
            .children(zones)
            .into_any_element()
    }

    /// While a tab is dragged: the pane's four edges, each lighting up under the pointer
    /// when the tab can join this pane's tab there.
    fn drop_zones(&self, id: SessionId, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let Some((this_tab, count)) = self
            .services
            .sessions
            .borrow()
            .layout()
            .tab_of(id)
            .map(|t| (t.id, t.root.count()))
        else {
            return Vec::new();
        };
        DROP_ZONES
            .iter()
            .enumerate()
            .map(|(i, &(side, x, y, w, h))| {
                div()
                    .id(("pane-drop", id as usize * 4 + i))
                    .absolute()
                    .left(relative(x))
                    .top(relative(y))
                    .w(relative(w))
                    .h(relative(h))
                    .can_drop(move |value, _, _| {
                        value
                            .downcast_ref::<DraggedTab>()
                            .is_some_and(|d| d.tab != this_tab && d.panes + count <= MAX_PANES)
                    })
                    .drag_over::<DraggedTab>(|s, _, _, _| {
                        s.bg(theme::accent_soft())
                            .border_2()
                            .border_color(theme::accent())
                    })
                    .on_drop(cx.listener(move |this, d: &DraggedTab, window, cx| {
                        let merged = this
                            .services
                            .sessions
                            .borrow_mut()
                            .merge_tab(d.tab, id, side);
                        if merged.is_ok() {
                            this.services.notify_sessions(cx);
                            this.focus_current(window, cx);
                        }
                    }))
                    .into_any_element()
            })
            .collect()
    }
}

impl Render for PaneArea {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.prune();
        let active = {
            let sessions = self.services.sessions.borrow();
            let multiexec = sessions.multiexec().is_on();
            sessions
                .layout()
                .active_tab(self.window_key)
                .map(|t| (t.id, t.root.clone(), t.focused, multiexec))
        };
        let Some((tab, root, focused, multiexec)) = active else {
            return div().size_full().into_any_element();
        };
        let framed = multiexec || root.count() > 1;
        div()
            .size_full()
            .child(self.render_node(&root, tab, focused, framed, window, cx))
            .into_any_element()
    }
}

/// Shows the first queued question of `session` (host key, password...) in `prompt`, or
/// wipes and drops a prompt that is answered. Returns true when a prompt just closed, so
/// the caller can give the terminal focus back.
pub fn sync_prompt<V: 'static>(
    services: &Rc<Services>,
    session: Option<SessionId>,
    prompt: &mut Option<Entity<PromptView>>,
    window: &mut Window,
    cx: &mut Context<V>,
) -> bool {
    let front = {
        let sessions = services.sessions.borrow();
        session
            .and_then(|id| sessions.get(id))
            .and_then(|s| s.front_dialog().map(|(d, info)| (s.id, d, info)))
    };
    match front {
        Some((session, dialog, info)) => {
            let current = prompt
                .as_ref()
                .is_some_and(|p| p.read(cx).shows(session, dialog));
            if !current {
                let services = services.clone();
                *prompt =
                    Some(cx.new(|cx| PromptView::new(services, session, dialog, info, window, cx)));
            }
            false
        }
        None => match prompt.take() {
            Some(old) => {
                old.update(cx, |p, cx| p.wipe(cx));
                true
            }
            None => false,
        },
    }
}
