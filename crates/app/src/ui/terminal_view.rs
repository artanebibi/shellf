//! The terminal view (spec F3): a custom GPUI element that paints the active session's
//! `Frame`, plus keyboard, mouse, focus, copy and paste handling.
//!
//! Built from GPUI's own APIs only (Zed's terminal crates are GPL-3.0 and are not used).
//! The parser runs on the session task; this view only copies one frame per draw.

use std::ops::Range;
use std::rc::Rc;

use gpui::{
    App, Bounds, ClickEvent, ClipboardItem, Context, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, FocusHandle, Focusable, Font, FontStyle, FontWeight, GlobalElementId, Hsla,
    KeyDownEvent, LayoutId, MouseButton as GpuiButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PaintQuad, Pixels, Point, ScrollWheelEvent, ShapedLine, SharedString,
    StrikethroughStyle, Style, Subscription, TextRun, UTF16Selection, UnderlineStyle, Window, div,
    fill, outline, point, prelude::*, px, relative, rgb, size,
};
use shellf_term::input::{
    self, BackspaceMode, Key, Modes, Mods, MouseAction, MouseButton, MouseEvent, MouseReporting,
};
use shellf_term::{
    CursorShape, Frame, GridPoint, Rgb, Run, SearchDirection, SelectionKind, TermSize, Terminal,
    Underline,
};
use zeroize::Zeroizing;

use super::terminal_font::FAMILY;
use super::text_field::{ShiftSubmitted, TextField, TextFieldEvent};
use super::theme;
use super::widgets::{ButtonKind, button, dialog_title, paragraph};
use crate::actions::{
    CloseOverlay, CopySelection, PasteClipboard, SearchScrollback, SendBackTab, SendTab,
    ToggleHighlight, ZoomIn, ZoomOut,
};
use crate::logic::command_line::KeyEffect;
use crate::logic::keymap::{KeyDecision, KeyMods, TermKey, decide};
use crate::logic::macro_keys::{Recorded, record_key};
use crate::logic::paste::{PendingPaste, drop_if_gone};
use crate::logic::tabs::TabState;
use crate::logic::term_geometry::{
    SelectionGrow, WheelAccumulator, cell_at, cell_height, grid_size, selection_grow,
};
use crate::services::Services;
use crate::sessions::SessionId;

/// Where the grid was drawn last, for mapping mouse positions to cells.
#[derive(Clone, Copy)]
struct GridLayout {
    session: SessionId,
    origin: Point<Pixels>,
    cell_w: Pixels,
    cell_h: Pixels,
    cols: u16,
    rows: u16,
    /// The cursor cell (column, row) when it is on screen.
    cursor: Option<(u16, u16)>,
}

/// What the mouse is doing locally.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Drag {
    None,
    Selecting,
    /// A button press was reported to the program; report motion and the release too.
    Reporting(MouseButton),
}

pub struct TerminalView {
    services: Rc<Services>,
    /// The session this pane shows (split view: one view per pane).
    session: SessionId,
    focus_handle: FocusHandle,
    layout: Option<GridLayout>,
    drag: Drag,
    wheel: WheelAccumulator,
    /// Multi-line text waiting for "Paste" in the confirmation dialog.
    pending_paste: Option<PendingPaste<Zeroizing<String>>>,
    /// The scrollback search bar (Ctrl+Shift+F), while open.
    search: Option<Entity<TextField>>,
    search_message: Option<SharedString>,
    _search_subscriptions: Vec<Subscription>,
    _subscriptions: Vec<Subscription>,
    /// Autocomplete (decision 161): the best suggestion, drawn dim after the cursor.
    /// Machine data (typed commands, history): wiped on drop, never logged.
    ghost: Option<Zeroizing<String>>,
    /// The Ctrl+Space suggestion list while open: suggestions and the selected row.
    suggestions: Option<(Vec<shellf_complete::Suggestion>, usize)>,
}

pub(crate) fn to_key(key: TermKey) -> Key {
    match key {
        TermKey::Char(c) => Key::Char(c),
        TermKey::Enter => Key::Enter,
        TermKey::Tab => Key::Tab,
        TermKey::Backspace => Key::Backspace,
        TermKey::Escape => Key::Escape,
        TermKey::Up => Key::Up,
        TermKey::Down => Key::Down,
        TermKey::Left => Key::Left,
        TermKey::Right => Key::Right,
        TermKey::Home => Key::Home,
        TermKey::End => Key::End,
        TermKey::PageUp => Key::PageUp,
        TermKey::PageDown => Key::PageDown,
        TermKey::Insert => Key::Insert,
        TermKey::Delete => Key::Delete,
        TermKey::F(n) => Key::F(n),
    }
}

pub(crate) fn to_mods(m: KeyMods) -> Mods {
    Mods {
        shift: m.shift,
        ctrl: m.ctrl,
        alt: m.alt,
    }
}

fn mods_of(m: &gpui::Modifiers) -> Mods {
    Mods {
        shift: m.shift,
        ctrl: m.control,
        alt: m.alt,
    }
}

fn colour(c: Rgb) -> Hsla {
    rgb((u32::from(c.r) << 16) | (u32::from(c.g) << 8) | u32::from(c.b)).into()
}

impl TerminalView {
    pub fn new(
        services: Rc<Services>,
        session: SessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let subscriptions = vec![
            cx.on_focus(&focus_handle, window, |this, _, cx| {
                this.focus_changed(true, cx)
            }),
            cx.on_blur(&focus_handle, window, |this, _, cx| {
                this.focus_changed(false, cx)
            }),
        ];
        Self {
            services,
            session,
            focus_handle,
            layout: None,
            drag: Drag::None,
            wheel: WheelAccumulator::default(),
            pending_paste: None,
            search: None,
            search_message: None,
            _search_subscriptions: Vec::new(),
            _subscriptions: subscriptions,
            ghost: None,
            suggestions: None,
        }
    }

    // ----- Command autocomplete (decision 161) -----

    /// Autocomplete follows this tab's input: switched on, and not on the alternate screen
    /// (a full-screen program such as vim owns the keys there).
    fn follows_input(&self, terminal: &Terminal) -> bool {
        self.services.settings.borrow().terminal.autocomplete && !terminal.modes().alt_screen
    }

    /// Follows sent input in the typed-line trackers, records a line that ran, and works
    /// out the ghost text again.
    fn track(
        &mut self,
        id: SessionId,
        terminal: &Terminal,
        cx: &mut Context<Self>,
        track: impl FnMut(&mut crate::logic::command_line::LineTracker) -> KeyEffect,
    ) {
        let follow = self.follows_input(terminal);
        let ran = self
            .services
            .sessions
            .borrow_mut()
            .track_input(id, follow, track);
        if let Some(line) = ran {
            let saved = self
                .services
                .sessions
                .borrow()
                .get(id)
                .and_then(|s| s.saved_id());
            // Quick connect tabs keep their lines in memory only.
            if let Some(saved) = saved {
                self.services.record_command(saved, line, cx);
            }
        }
        self.refresh_suggestions();
    }

    /// The ghost text (and the open list) for the line typed so far. Nothing under
    /// MultiExec, on the alternate screen or with autocomplete off.
    fn refresh_suggestions(&mut self) {
        self.ghost = None;
        let sessions = self.services.sessions.borrow();
        let Some(s) = sessions.get(self.session) else {
            self.suggestions = None;
            return;
        };
        if !self.follows_input(&s.terminal) || sessions.multiexec().is_on() {
            self.suggestions = None;
            return;
        }
        if self.suggestions.is_some() {
            let list = s.complete.complete(crate::completion::LIST_LEN).suggestions;
            self.suggestions = (!list.is_empty()).then_some((list, 0));
        }
        self.ghost = s.complete.complete(1).ghost.map(Zeroizing::new);
    }

    /// Sends a suggestion's remaining characters as if typed.
    fn accept_suggestion(
        &mut self,
        id: SessionId,
        terminal: &Terminal,
        append: &str,
        cx: &mut Context<Self>,
    ) {
        if append.is_empty() {
            return;
        }
        if self.send_typed(id, |_| Some(append.as_bytes().to_vec())) {
            self.services.record_text(id, append);
        }
        self.track(id, terminal, cx, |t| {
            t.accept(append);
            KeyEffect::None
        });
    }

    /// Keys for autocomplete, before the shell sees them: the open list's ↑/↓/Enter/Esc,
    /// Ctrl+Space, and → or End to take the ghost text. True if the key was used.
    fn autocomplete_key(
        &mut self,
        ks: &gpui::Keystroke,
        id: SessionId,
        terminal: &Terminal,
        cx: &mut Context<Self>,
    ) -> bool {
        let m = &ks.modifiers;
        let plain = !(m.control || m.alt || m.shift || m.platform || m.function);
        if let Some((list, selected)) = &mut self.suggestions {
            match ks.key.as_str() {
                "up" if plain => {
                    *selected = selected.checked_sub(1).unwrap_or(list.len() - 1);
                    return true;
                }
                "down" if plain => {
                    *selected = (*selected + 1) % list.len();
                    return true;
                }
                "enter" if plain => {
                    let append = Zeroizing::new(list[*selected].append.clone());
                    self.suggestions = None;
                    self.accept_suggestion(id, terminal, &append, cx);
                    return true;
                }
                "escape" if plain => {
                    self.suggestions = None;
                    return true;
                }
                _ => self.suggestions = None,
            }
        }
        if ks.key == "space" && m.control && !(m.alt || m.shift || m.platform) {
            let multiexec = self.services.sessions.borrow().multiexec().is_on();
            if !self.follows_input(terminal) || multiexec {
                return false;
            }
            let list = self
                .services
                .sessions
                .borrow()
                .get(id)
                .map(|s| s.complete.complete(crate::completion::LIST_LEN).suggestions)
                .unwrap_or_default();
            self.suggestions = (!list.is_empty()).then_some((list, 0));
            return true;
        }
        if plain && (ks.key == "right" || ks.key == "end") {
            self.refresh_suggestions();
            if let Some(ghost) = self.ghost.take() {
                self.accept_suggestion(id, terminal, &ghost, cx);
                return true;
            }
        }
        false
    }

    /// The Ctrl+Space list, under the cursor.
    fn render_suggestions(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let (list, selected) = self.suggestions.as_ref()?;
        let layout = self.layout?;
        let (col, row) = layout.cursor?;
        let at = point(
            layout.origin.x + layout.cell_w * f32::from(col),
            layout.origin.y + layout.cell_h * f32::from(row + 1),
        );
        let mut card = div()
            .id("suggestions")
            .min_w(theme::px(220.))
            .max_w(theme::px(480.))
            .p(theme::px(theme::space::XS))
            .rounded(theme::px(theme::radius::LG))
            .bg(theme::surface())
            .border_1()
            .border_color(theme::border())
            .shadow_md()
            .flex()
            .flex_col()
            .text_size(theme::px(theme::text::MD));
        for (i, s) in list.iter().enumerate() {
            let chosen = i == *selected;
            card = card.child(
                div()
                    .id(("suggestion", i))
                    .flex()
                    .items_center()
                    .gap(theme::px(theme::space::LG))
                    .px(theme::px(theme::space::MD))
                    .h(theme::px(theme::height::ROW))
                    .rounded(theme::px(theme::radius::MD))
                    .when(chosen, |d| d.bg(theme::accent_soft()))
                    .cursor_pointer()
                    .hover(|d| d.bg(theme::hover()))
                    // A per-frame copy for drawing (machine data).
                    .child(
                        div()
                            .flex_1()
                            .min_w(theme::px(0.))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .font_family(FAMILY)
                            .text_color(theme::text())
                            .child(SharedString::from(s.text.clone())),
                    )
                    .when_some(s.description, |d, text| {
                        d.child(
                            div()
                                .flex_none()
                                .max_w(theme::px(220.))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_size(theme::px(theme::text::SM))
                                .text_color(theme::text_muted())
                                .child(text),
                        )
                    })
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        let Some((list, _)) = this.suggestions.take() else {
                            return;
                        };
                        let Some((id, terminal, _)) = this.active() else {
                            return;
                        };
                        if let Some(s) = list.get(i) {
                            let append = Zeroizing::new(s.append.clone());
                            this.accept_suggestion(id, &terminal, &append, cx);
                        }
                        this.focus(window);
                        cx.notify();
                    })),
            );
        }
        Some(
            gpui::deferred(gpui::anchored().position(at).snap_to_window().child(card))
                .with_priority(1)
                .into_any_element(),
        )
    }

    pub fn focus(&self, window: &mut Window) {
        window.focus(&self.focus_handle);
    }

    /// This pane's session: id, terminal and state (`None` once it closed).
    fn active(&self) -> Option<(SessionId, Terminal, TabState)> {
        let sessions = self.services.sessions.borrow();
        let s = sessions.get(self.session)?;
        Some((s.id, s.terminal.clone(), s.state.clone()))
    }

    fn send(&self, id: SessionId, bytes: Vec<u8>) {
        self.services.sessions.borrow().send_input(id, bytes);
    }

    fn focus_changed(&mut self, focused: bool, cx: &mut Context<Self>) {
        if let Some((id, terminal, _)) = self.active()
            && let Some(bytes) = input::encode_focus(focused, &terminal.modes())
        {
            self.send(id, bytes);
        }
        if focused {
            // The tab title and status bar follow the focused pane.
            let changed = {
                let mut sessions = self.services.sessions.borrow_mut();
                let tab = sessions.layout().tab_of(self.session);
                let already = tab.is_some_and(|t| t.focused == self.session)
                    && sessions.layout().is_visible(self.session);
                if !already {
                    sessions.set_active(self.session);
                }
                !already
            };
            if changed {
                self.services.notify_sessions(cx);
            }
        }
        cx.notify();
    }

    /// The active session's own key options (spec F2 "Keys"), if it is a saved session.
    fn session_keys(&self) -> shellf_core::KeyOptions {
        let sessions = self.services.sessions.borrow();
        sessions
            .get(self.session)
            .and_then(|s| s.target.as_ref())
            .map(|t| t.keys)
            .unwrap_or_default()
    }

    fn backspace_mode(&self) -> BackspaceMode {
        let ctrl_h = self.session_keys().backspace_ctrl_h.unwrap_or_else(|| {
            self.services
                .settings
                .borrow()
                .terminal
                .backspace_sends_ctrl_h
        });
        if ctrl_h {
            BackspaceMode::CtrlH
        } else {
            BackspaceMode::Delete
        }
    }

    /// Sends typed input or a paste, encoded for each receiving terminal: this pane, or
    /// with MultiExec every pane that takes part (spec F5). Each goes back to live output
    /// and loses its selection (spec F3). True if anything was sent.
    fn send_typed(&self, id: SessionId, encode: impl FnMut(&Terminal) -> Option<Vec<u8>>) -> bool {
        self.services.sessions.borrow().send_each(id, encode)
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Keys typed into the search box or a dialog inside this view are not for the shell.
        if !self.focus_handle.is_focused(window) {
            return;
        }
        let ks = &event.keystroke;
        let m = &ks.modifiers;
        if self.paste_shown() {
            // The paste confirmation owns the keyboard: Enter pastes, Esc cancels, and
            // nothing reaches the shell meanwhile.
            cx.stop_propagation();
            match ks.key.as_str() {
                "enter" => {
                    self.confirm_pending_paste(cx);
                    cx.notify();
                }
                "escape" => {
                    self.pending_paste = None;
                    cx.notify();
                }
                _ => {}
            }
            return;
        }
        let Some((id, terminal, state)) = self.active() else {
            return;
        };
        let plain = !(m.control || m.alt || m.shift || m.platform || m.function);
        if plain && ks.key == "escape" && self.services.macro_running() {
            // Esc stops a running macro (spec F8) and is not sent.
            cx.stop_propagation();
            self.services.stop_macro(cx);
            return;
        }
        if !state.can_reconnect() && self.autocomplete_key(ks, id, &terminal, cx) {
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if state.can_reconnect() {
            // "Press R to reconnect" (spec F4); Esc stops a waiting auto-reconnect.
            if plain && ks.key == "r" {
                cx.stop_propagation();
                self.services.reconnect(id, cx);
            } else if plain
                && ks.key == "escape"
                && self.services.sessions.borrow_mut().stop_retry(id)
            {
                cx.stop_propagation();
                self.services.notify_sessions(cx);
            }
            return;
        }
        match decide(
            &ks.key,
            ks.key_char.as_deref(),
            m.shift,
            m.control,
            m.alt,
            m.platform,
        ) {
            KeyDecision::Encode(term_key, term_mods) => {
                let (key, mods, backspace) =
                    (to_key(term_key), to_mods(term_mods), self.backspace_mode());
                // Decide on this pane's own modes whether the key is for the shell at all.
                if input::encode_key(key, mods, &terminal.modes(), backspace).is_some() {
                    cx.stop_propagation();
                    if self.send_typed(id, |t| input::encode_key(key, mods, &t.modes(), backspace))
                        && let Some(recorded) = record_key(term_key, term_mods)
                    {
                        self.services.record_input(id, recorded);
                    }
                    self.track(id, &terminal, cx, |t| t.key(term_key, term_mods));
                    cx.notify();
                }
            }
            KeyDecision::TextInput | KeyDecision::Ignore => {}
        }
    }

    fn send_key(&mut self, key: Key, mods: Mods, cx: &mut Context<Self>) {
        if let Some((id, terminal, state)) = self.active()
            && !state.can_reconnect()
        {
            let backspace = self.backspace_mode();
            if self.send_typed(id, |t| input::encode_key(key, mods, &t.modes(), backspace))
                && key == Key::Tab
                && !mods.shift
            {
                self.services
                    .record_input(id, Recorded::Key(shellf_core::macros::MacroKey::Tab));
            }
            // Tab is the shell's own completion: the line can no longer be followed.
            self.suggestions = None;
            self.track(id, &terminal, cx, |t| {
                t.lose_track();
                KeyEffect::None
            });
        }
    }

    fn send_tab(&mut self, _: &SendTab, _: &mut Window, cx: &mut Context<Self>) {
        self.send_key(Key::Tab, Mods::default(), cx);
    }

    fn send_back_tab(&mut self, _: &SendBackTab, _: &mut Window, cx: &mut Context<Self>) {
        self.send_key(
            Key::Tab,
            Mods {
                shift: true,
                ..Mods::default()
            },
            cx,
        );
    }

    fn copy(&mut self, _: &CopySelection, _: &mut Window, cx: &mut Context<Self>) {
        self.copy_selection(cx);
    }

    /// Copies the selection; true if there was one.
    fn copy_selection(&self, cx: &mut Context<Self>) -> bool {
        let Some((_, terminal, _)) = self.active() else {
            return false;
        };
        match terminal.selected_text().filter(|t| !t.is_empty()) {
            Some(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                true
            }
            None => false,
        }
    }

    fn paste_action(&mut self, _: &PasteClipboard, _: &mut Window, cx: &mut Context<Self>) {
        self.paste(cx);
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        let text = Zeroizing::new(text);
        if text.is_empty() {
            return;
        }
        if self
            .services
            .settings
            .borrow()
            .terminal
            .confirm_multiline_paste
            && input::is_multiline(&text)
        {
            // Tied to this tab: switching tabs before confirming never pastes elsewhere.
            if let Some((id, _, _)) = self.active() {
                self.pending_paste = Some(PendingPaste::new(id, text));
                cx.notify();
            }
            return;
        }
        if let Some((id, _, _)) = self.active() {
            self.paste_into(id, &text, cx);
        }
    }

    /// Pastes into session `id` (and with MultiExec every pane that takes part), if it
    /// still exists and is connected.
    fn paste_into(&mut self, id: SessionId, text: &str, cx: &mut Context<Self>) {
        if self.send_typed(id, |t| Some(input::encode_paste(text, &t.modes()))) {
            self.services.record_text(id, text);
        }
        if let Some((_, terminal, _)) = self.active() {
            self.track(id, &terminal, cx, |t| {
                t.text(text);
                KeyEffect::None
            });
        }
    }

    /// Drops a pending paste whose tab was closed.
    fn drop_stale_paste(&mut self) {
        let services = self.services.clone();
        drop_if_gone(&mut self.pending_paste, |id| {
            services.sessions.borrow().get(id).is_some()
        });
    }

    /// The confirmation shows only on the tab the text was pasted into.
    fn paste_shown(&mut self) -> bool {
        self.drop_stale_paste();
        self.pending_paste
            .as_ref()
            .is_some_and(|p| p.shown_on(Some(self.session)))
    }

    fn confirm_pending_paste(&mut self, cx: &mut Context<Self>) {
        if let Some(pending) = self.pending_paste.take() {
            let (id, text) = pending.confirm();
            self.paste_into(id, &text, cx);
        }
    }

    fn confirm_paste(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_pending_paste(cx);
        self.focus(window);
        cx.notify();
    }

    fn cancel_paste(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.pending_paste = None;
        self.focus(window);
        cx.notify();
    }

    /// Ctrl+= / Ctrl+-: this pane alone if its session has its own font size (P-009),
    /// else the Settings font size.
    fn change_zoom(&mut self, step: f32, cx: &mut Context<Self>) {
        self.services.zoom_pane(self.session, step, cx);
        cx.notify();
    }

    fn zoom_in(&mut self, _: &ZoomIn, _: &mut Window, cx: &mut Context<Self>) {
        self.change_zoom(1.0, cx);
    }

    fn zoom_out(&mut self, _: &ZoomOut, _: &mut Window, cx: &mut Context<Self>) {
        self.change_zoom(-1.0, cx);
    }

    // ----- Search in scrollback (Ctrl+Shift+F) -----

    /// Ctrl+Shift+H: pause or resume keyword highlighting in this tab.
    fn toggle_highlight(&mut self, _: &ToggleHighlight, _: &mut Window, cx: &mut Context<Self>) {
        if let Some((id, _, _)) = self.active() {
            self.services.toggle_highlight(id);
            cx.notify();
        }
    }

    fn open_search(&mut self, _: &SearchScrollback, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(field) = &self.search {
            field.read(cx).focus(window);
            return;
        }
        let field = cx.new(|cx| {
            TextField::new(cx, "Search", false, 1).compact(Some(super::icon::Icon::Search))
        });
        self._search_subscriptions = vec![
            cx.subscribe_in(&field, window, |this, _, event: &TextFieldEvent, _, cx| {
                match event {
                    // Enter: the next match going back into older output.
                    TextFieldEvent::Submitted => this.run_search(SearchDirection::Backward, cx),
                    TextFieldEvent::Changed => {
                        this.search_message = None;
                        cx.notify();
                    }
                }
            }),
            cx.subscribe_in(&field, window, |this, _, _: &ShiftSubmitted, _, cx| {
                // Shift+Enter: the previous match, towards newer output.
                this.run_search(SearchDirection::Forward, cx)
            }),
        ];
        field.read(cx).focus(window);
        self.search = Some(field);
        cx.notify();
    }

    fn run_search(&mut self, direction: SearchDirection, cx: &mut Context<Self>) {
        let Some(field) = &self.search else {
            return;
        };
        let pattern = field.read(cx).text().to_string();
        let Some((_, terminal, _)) = self.active() else {
            return;
        };
        if pattern.is_empty() {
            terminal.clear_search();
            self.search_message = None;
        } else {
            self.search_message = match terminal.search(&pattern, direction) {
                Ok(true) => None,
                Ok(false) => Some("No more matches.".into()),
                Err(err) => Some(SharedString::from(err.to_string())),
            };
        }
        cx.notify();
    }

    fn close_search(&mut self, _: &CloseOverlay, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(field) = self.search.take() {
            field.update(cx, |f, cx| f.clear(cx));
        }
        self._search_subscriptions.clear();
        self.search_message = None;
        if let Some((_, terminal, _)) = self.active() {
            terminal.clear_search();
        }
        self.focus(window);
        cx.notify();
    }

    fn render_search(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let field = self.search.clone()?;
        Some(
            div()
                .id("search-bar")
                .key_context("Overlay")
                .on_action(cx.listener(Self::close_search))
                .absolute()
                .top(theme::px(theme::space::SM))
                .right(theme::px(theme::space::XL))
                .w(theme::px(320.))
                .p(theme::px(theme::space::MD))
                .rounded(theme::px(theme::radius::LG))
                .bg(theme::surface())
                .border_1()
                .border_color(theme::border())
                .occlude()
                .flex()
                .flex_col()
                .gap(theme::px(theme::space::XS))
                .child(field)
                .child(
                    div()
                        .text_size(theme::px(theme::text::SM))
                        .text_color(theme::text_muted())
                        .child("Enter: older match \u{b7} Shift+Enter: newer \u{b7} Esc: close"),
                )
                .when_some(self.search_message.clone(), |d, m| {
                    d.child(
                        div()
                            .text_size(theme::px(theme::text::SM))
                            .text_color(theme::warning())
                            .child(m),
                    )
                })
                .into_any_element(),
        )
    }

    // ----- Mouse -----

    fn grid_point(&self, position: Point<Pixels>) -> Option<(SessionId, GridPoint)> {
        let layout = self.layout?;
        let (col, row) = cell_at(
            f32::from(position.x - layout.origin.x),
            f32::from(position.y - layout.origin.y),
            f32::from(layout.cell_w),
            f32::from(layout.cell_h),
            layout.cols,
            layout.rows,
        );
        Some((layout.session, GridPoint { col, row }))
    }

    /// The program asked for the mouse, and Shift is not forcing local selection.
    fn reports_mouse(modes: &Modes, shift: bool) -> bool {
        modes.mouse != MouseReporting::Off && !shift
    }

    fn report(&self, id: SessionId, terminal: &Terminal, event: MouseEvent) {
        if let Some(bytes) = input::encode_mouse(&event, &terminal.modes()) {
            self.send(id, bytes);
        }
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus(window);
        let Some((id, point)) = self.grid_point(event.position) else {
            return;
        };
        let Some((active, terminal, _)) = self.active() else {
            return;
        };
        if active != id {
            return;
        }
        let button = match event.button {
            GpuiButton::Left => MouseButton::Left,
            GpuiButton::Middle => MouseButton::Middle,
            GpuiButton::Right => MouseButton::Right,
            _ => return,
        };
        let modes = terminal.modes();
        if Self::reports_mouse(&modes, event.modifiers.shift) {
            self.report(
                id,
                &terminal,
                MouseEvent {
                    button: Some(button),
                    action: MouseAction::Press,
                    point,
                    mods: mods_of(&event.modifiers),
                },
            );
            self.drag = Drag::Reporting(button);
            return;
        }
        match button {
            MouseButton::Left => {
                if event.modifiers.control
                    && let Some(url) = terminal.url_at(point)
                {
                    // Opening a link the user Ctrl+clicked is user-initiated (hard rule 4).
                    cx.open_url(&url);
                    return;
                }
                let kind = match selection_grow(event.click_count, event.modifiers.alt) {
                    SelectionGrow::Simple => SelectionKind::Simple,
                    SelectionGrow::Word => SelectionKind::Word,
                    SelectionGrow::Line => SelectionKind::Line,
                    SelectionGrow::Block => SelectionKind::Block,
                };
                terminal.start_selection(point, kind);
                self.drag = Drag::Selecting;
                cx.notify();
            }
            MouseButton::Right => {
                let paste = self
                    .session_keys()
                    .right_click_paste
                    .unwrap_or_else(|| self.services.settings.borrow().terminal.right_click_paste);
                if paste {
                    if self.copy_selection(cx) {
                        terminal.clear_selection();
                    } else {
                        self.paste(cx);
                    }
                    cx.notify();
                }
            }
            MouseButton::Middle | MouseButton::WheelUp | MouseButton::WheelDown => {}
        }
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some((id, point)) = self.grid_point(event.position) else {
            return;
        };
        let Some((active, terminal, _)) = self.active() else {
            return;
        };
        if active != id {
            return;
        }
        match self.drag {
            Drag::Selecting => {
                terminal.extend_selection(point);
                cx.notify();
            }
            Drag::Reporting(button) => self.report(
                id,
                &terminal,
                MouseEvent {
                    button: Some(button),
                    action: MouseAction::Motion,
                    point,
                    mods: mods_of(&event.modifiers),
                },
            ),
            Drag::None => {
                if terminal.modes().mouse == MouseReporting::Motion && !event.modifiers.shift {
                    self.report(
                        id,
                        &terminal,
                        MouseEvent {
                            button: None,
                            action: MouseAction::Motion,
                            point,
                            mods: mods_of(&event.modifiers),
                        },
                    );
                }
            }
        }
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let drag = std::mem::replace(&mut self.drag, Drag::None);
        let Some((active, terminal, _)) = self.active() else {
            return;
        };
        match drag {
            Drag::Reporting(button) => {
                if let Some((id, point)) = self.grid_point(event.position)
                    && id == active
                {
                    self.report(
                        id,
                        &terminal,
                        MouseEvent {
                            button: Some(button),
                            action: MouseAction::Release,
                            point,
                            mods: mods_of(&event.modifiers),
                        },
                    );
                }
            }
            Drag::Selecting => {
                if self.services.settings.borrow().terminal.copy_on_select {
                    self.copy_selection(cx);
                }
            }
            Drag::None => {}
        }
    }

    fn scroll(&mut self, event: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(layout) = self.layout else {
            return;
        };
        if event.modifiers.control {
            // Ctrl+scroll zooms (spec F3).
            let lines = self.wheel.lines(
                f32::from(event.delta.pixel_delta(layout.cell_h).y),
                f32::from(layout.cell_h),
            );
            if lines != 0 {
                self.change_zoom(lines.signum() as f32, cx);
            }
            return;
        }
        let lines = self.wheel.lines(
            f32::from(event.delta.pixel_delta(layout.cell_h).y),
            f32::from(layout.cell_h),
        );
        if lines == 0 {
            return;
        }
        let Some((id, terminal, _)) = self.active() else {
            return;
        };
        let modes = terminal.modes();
        let steps = lines.unsigned_abs().min(10);
        if Self::reports_mouse(&modes, event.modifiers.shift) {
            if let Some((_, point)) = self.grid_point(event.position) {
                let button = if lines > 0 {
                    MouseButton::WheelUp
                } else {
                    MouseButton::WheelDown
                };
                for _ in 0..steps {
                    self.report(
                        id,
                        &terminal,
                        MouseEvent {
                            button: Some(button),
                            action: MouseAction::Press,
                            point,
                            mods: mods_of(&event.modifiers),
                        },
                    );
                }
            }
        } else if modes.alt_screen && modes.alternate_scroll {
            let key = if lines > 0 { Key::Up } else { Key::Down };
            for _ in 0..steps {
                if let Some(bytes) =
                    input::encode_key(key, Mods::default(), &modes, self.backspace_mode())
                {
                    self.send(id, bytes);
                }
            }
        } else {
            terminal.scroll_lines(lines);
            cx.notify();
        }
    }

    fn render_paste_confirm(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        if !self.paste_shown() {
            return None;
        }
        let text = self.pending_paste.as_ref()?.text();
        let lines = text.lines().count().max(2);
        Some(
            div()
                .id("paste-confirm")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(theme::overlay_scrim())
                .occlude()
                .child(
                    div()
                        .w(theme::px(420.))
                        .p(theme::px(theme::space::XL))
                        .rounded(theme::px(theme::radius::LG))
                        .bg(theme::surface())
                        .border_1()
                        .border_color(theme::border())
                        .flex()
                        .flex_col()
                        .gap(theme::px(theme::space::LG))
                        .child(dialog_title("Paste several lines?"))
                        .child(paragraph(format!(
                            "The text has {lines} lines. Each line break works like pressing \
                             Enter, so the shell may run every line as a command."
                        )))
                        .child(paragraph("Enter pastes, Esc cancels."))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .justify_end()
                                .gap(theme::px(theme::space::MD))
                                .child(button(
                                    "paste-cancel",
                                    "Cancel",
                                    ButtonKind::Normal,
                                    true,
                                    cx.listener(Self::cancel_paste),
                                ))
                                .child(button(
                                    "paste-confirm",
                                    "Paste",
                                    ButtonKind::Primary,
                                    true,
                                    cx.listener(Self::confirm_paste),
                                )),
                        ),
                )
                .into_any_element(),
        )
    }
}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// Typed text (and IME results) arrive here from the platform.
impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        _range: Range<usize>,
        _actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: 0..0,
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        None
    }

    fn unmark_text(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {}

    fn replace_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if text.is_empty() || self.paste_shown() {
            return;
        }
        if let Some((id, terminal, state)) = self.active()
            && !state.can_reconnect()
        {
            if self.send_typed(id, |_| Some(text.as_bytes().to_vec())) {
                self.services.record_text(id, text);
            }
            self.track(id, &terminal, cx, |t| {
                t.text(text);
                KeyEffect::None
            });
            cx.notify();
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        _new_text: &str,
        _new_selected_range: Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        // Composition text is shown by the IME's own window; only the result is sent.
    }

    fn bounds_for_range(
        &mut self,
        _range: Range<usize>,
        _bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        // Place the IME window at the cursor.
        let layout = self.layout?;
        let (_, terminal, _) = self.active()?;
        let cursor = terminal.frame(true).cursor?;
        Some(Bounds::new(
            point(
                layout.origin.x + layout.cell_w * f32::from(cursor.col),
                layout.origin.y + layout.cell_h * f32::from(cursor.row),
            ),
            size(layout.cell_w, layout.cell_h),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl Render for TerminalView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .relative()
            .size_full()
            .key_context("Terminal")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::key_down))
            .on_action(cx.listener(Self::send_tab))
            .on_action(cx.listener(Self::send_back_tab))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::paste_action))
            .on_action(cx.listener(Self::zoom_in))
            .on_action(cx.listener(Self::zoom_out))
            .on_action(cx.listener(Self::open_search))
            .on_action(cx.listener(Self::toggle_highlight))
            .on_mouse_down(GpuiButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_down(GpuiButton::Right, cx.listener(Self::mouse_down))
            .on_mouse_down(GpuiButton::Middle, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(GpuiButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up(GpuiButton::Middle, cx.listener(Self::mouse_up))
            .on_mouse_up(GpuiButton::Right, cx.listener(Self::mouse_up))
            .on_mouse_up_out(GpuiButton::Left, cx.listener(Self::mouse_up))
            .on_scroll_wheel(cx.listener(Self::scroll))
            .cursor_text()
            .child(TerminalElement { view: cx.entity() })
            .children(self.render_search(cx))
            .children(self.render_paste_confirm(cx))
            .children(self.render_suggestions(cx))
    }
}

/// Paints one frame of the active session.
struct TerminalElement {
    view: Entity<TerminalView>,
}

struct Painted {
    layout: GridLayout,
    background: Hsla,
    quads: Vec<PaintQuad>,
    lines: Vec<(Point<Pixels>, ShapedLine)>,
    cursor_under: Option<PaintQuad>,
    cursor_over: Option<PaintQuad>,
}

impl IntoElement for TerminalElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

fn run_font(base: &Font, run: &Run) -> Font {
    let mut f = base.clone();
    if run.bold {
        f.weight = FontWeight::BOLD;
    }
    if run.italic {
        f.style = FontStyle::Italic;
    }
    f
}

fn text_run(base: &Font, run: &Run) -> TextRun {
    let fg = colour(run.fg);
    TextRun {
        len: run.text.len(),
        font: run_font(base, run),
        color: fg,
        background_color: None,
        underline: (run.underline != Underline::None).then_some(UnderlineStyle {
            thickness: px(1.),
            color: Some(fg),
            wavy: run.underline == Underline::Curly,
        }),
        strikethrough: run.strikethrough.then_some(StrikethroughStyle {
            thickness: px(1.),
            color: Some(fg),
        }),
    }
}

#[derive(Clone, Copy)]
struct Segment {
    start_col: u16,
    y: Pixels,
    origin_x: Pixels,
    cell_w: Pixels,
    font_size: Pixels,
}

/// Shapes one stretch of narrow runs on the cell grid.
fn flush(
    out: &mut Vec<(Point<Pixels>, ShapedLine)>,
    text: &mut String,
    runs: &mut Vec<TextRun>,
    seg: Segment,
    window: &mut Window,
) {
    if runs.is_empty() {
        return;
    }
    let shaped = window.text_system().shape_line(
        SharedString::from(std::mem::take(text)),
        seg.font_size,
        runs,
        Some(seg.cell_w),
    );
    runs.clear();
    out.push((
        point(seg.origin_x + seg.cell_w * f32::from(seg.start_col), seg.y),
        shaped,
    ));
}

/// Shapes the text of a frame: runs with one character per cell are joined into one line
/// per stretch and laid on the cell grid (`force_width`); wide or combined runs are shaped
/// alone at their own column, so a wide character always takes exactly two cells.
fn shape_frame(
    frame: &Frame,
    base: &Font,
    font_size: Pixels,
    origin: Point<Pixels>,
    cell_w: Pixels,
    cell_h: Pixels,
    window: &mut Window,
) -> Vec<(Point<Pixels>, ShapedLine)> {
    let mut out = Vec::new();
    for (row, line) in frame.lines.iter().enumerate() {
        let y = origin.y + cell_h * row as f32;
        let mut text = String::new();
        let mut runs: Vec<TextRun> = Vec::new();
        let mut start_col = 0u16;
        for run in &line.runs {
            let blank = run.text.chars().all(|c| c == ' ')
                && run.underline == Underline::None
                && !run.strikethrough;
            let narrow = run.text.chars().count() == usize::from(run.width);
            if blank || !narrow {
                flush(
                    &mut out,
                    &mut text,
                    &mut runs,
                    Segment {
                        start_col,
                        y,
                        origin_x: origin.x,
                        cell_w,
                        font_size,
                    },
                    window,
                );
                if !blank && !run.text.is_empty() {
                    let shaped = window.text_system().shape_line(
                        SharedString::from(run.text.clone()),
                        font_size,
                        &[text_run(base, run)],
                        None,
                    );
                    out.push((
                        point(origin.x + cell_w * f32::from(run.start_col), y),
                        shaped,
                    ));
                }
                continue;
            }
            if runs.is_empty() {
                start_col = run.start_col;
            }
            text.push_str(&run.text);
            runs.push(text_run(base, run));
        }
        flush(
            &mut out,
            &mut text,
            &mut runs,
            Segment {
                start_col,
                y,
                origin_x: origin.x,
                cell_w,
                font_size,
            },
            window,
        );
    }
    out
}

impl Element for TerminalElement {
    type RequestLayoutState = ();
    type PrepaintState = Option<Painted>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let view = self.view.read(cx);
        let services = view.services.clone();
        let focused = view.focus_handle.is_focused(window);
        let session = view.session;
        let ghost = view.ghost.clone();
        let font_size = px(services.font_size_of(session));

        let mut base = gpui::font(FAMILY);
        base.features = gpui::FontFeatures::disable_ligatures();
        let font_id = window.text_system().resolve_font(&base);
        let cell_w = window
            .text_system()
            .advance(font_id, font_size, 'm')
            .map(|s| s.width)
            .unwrap_or(font_size * 0.6);
        let cell_h = px(cell_height(f32::from(font_size)));

        let pad = px(4.);
        let origin = point(bounds.origin.x + pad, bounds.origin.y + pad);
        let (cols, rows) = grid_size(
            f32::from(bounds.size.width - pad * 2.),
            f32::from(bounds.size.height - pad * 2.),
            f32::from(cell_w),
            f32::from(cell_h),
        );
        let (id, terminal) = {
            let sessions = services.sessions.borrow();
            let s = sessions.get(session)?;
            (s.id, s.terminal.clone())
        };
        let scale = window.scale_factor();
        let device = |p: Pixels| (f32::from(p) * scale).round().clamp(1.0, 1000.0) as u16;
        services.sessions.borrow().resize(
            id,
            TermSize {
                cols,
                rows,
                cell_width: device(cell_w),
                cell_height: device(cell_h),
            },
        );

        let mut frame = terminal.frame(focused);
        // Keyword highlighting (spec F12): visible rows only, cached per row.
        services.highlight_frame(id, &mut frame, cx);
        let background = colour(frame.default_bg);
        let mut quads = Vec::new();
        for (row, line) in frame.lines.iter().enumerate() {
            for run in &line.runs {
                if run.bg != frame.default_bg {
                    quads.push(fill(
                        Bounds::new(
                            point(
                                origin.x + cell_w * f32::from(run.start_col),
                                origin.y + cell_h * row as f32,
                            ),
                            size(cell_w * f32::from(run.width), cell_h),
                        ),
                        colour(run.bg),
                    ));
                }
            }
        }
        let (cursor_under, cursor_over) = match frame.cursor {
            Some(c) => {
                let width = cell_w * if c.wide { 2. } else { 1. };
                let at = point(
                    origin.x + cell_w * f32::from(c.col),
                    origin.y + cell_h * f32::from(c.row),
                );
                let colour = colour(c.color);
                match c.shape {
                    CursorShape::Block => (
                        Some(fill(
                            Bounds::new(at, size(width, cell_h)),
                            colour.opacity(0.7),
                        )),
                        None,
                    ),
                    CursorShape::Underline => (
                        None,
                        Some(fill(
                            Bounds::new(point(at.x, at.y + cell_h - px(2.)), size(width, px(2.))),
                            colour,
                        )),
                    ),
                    CursorShape::Beam => (
                        None,
                        Some(fill(Bounds::new(at, size(px(2.), cell_h)), colour)),
                    ),
                    CursorShape::HollowBlock => (
                        None,
                        Some(outline(
                            Bounds::new(at, size(width, cell_h)),
                            colour,
                            gpui::BorderStyle::Solid,
                        )),
                    ),
                }
            }
            None => (None, None),
        };
        let mut lines = shape_frame(&frame, &base, font_size, origin, cell_w, cell_h, window);
        // Autocomplete's ghost text (decision 161): dim, from the cursor to the line's end.
        let cursor_cell = frame.cursor.as_ref().map(|c| (c.col, c.row));
        if let (Some(ghost), Some((col, row))) = (ghost.as_ref(), cursor_cell)
            && !frame.alt_screen
            && frame.display_offset == 0
        {
            let room = usize::from(frame.cols.saturating_sub(col));
            let text: String = ghost.chars().take(room).collect();
            if !text.is_empty() {
                let run = TextRun {
                    len: text.len(),
                    font: base.clone(),
                    color: colour(frame.default_fg).opacity(0.45),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let shaped = window.text_system().shape_line(
                    SharedString::from(text),
                    font_size,
                    &[run],
                    Some(cell_w),
                );
                lines.push((
                    point(
                        origin.x + cell_w * f32::from(col),
                        origin.y + cell_h * f32::from(row),
                    ),
                    shaped,
                ));
            }
        }
        Some(Painted {
            layout: GridLayout {
                session: id,
                origin,
                cell_w,
                cell_h,
                cols: frame.cols,
                rows: frame.rows,
                cursor: cursor_cell,
            },
            background,
            quads,
            lines,
            cursor_under,
            cursor_over,
        })
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.view.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.view.clone()),
            cx,
        );
        let Some(painted) = prepaint.take() else {
            window.paint_quad(fill(bounds, theme::bg()));
            self.view.update(cx, |view, _| view.layout = None);
            return;
        };
        window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
            window.paint_quad(fill(bounds, painted.background));
            for quad in painted.quads {
                window.paint_quad(quad);
            }
            if let Some(cursor) = painted.cursor_under {
                window.paint_quad(cursor);
            }
            for (origin, line) in &painted.lines {
                if let Err(err) = line.paint(*origin, painted.layout.cell_h, window, cx) {
                    log::warn!("could not draw terminal text: {err}");
                    break;
                }
            }
            if let Some(cursor) = painted.cursor_over {
                window.paint_quad(cursor);
            }
        });
        let layout = painted.layout;
        self.view.update(cx, |view, _| view.layout = Some(layout));
    }
}
