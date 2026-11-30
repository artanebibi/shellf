//! A one-line, IME-aware text field, built after GPUI 0.2.2's `examples/input.rs`, with a
//! multi-line mode for the macro editor ([`TextField::multiline`]).
//!
//! The content sits in a zeroizing [`TextBuffer`]. Masked fields draw bullets and show the
//! platform IME only bullets, and hand their content out only as a [`SecretString`] that
//! clears the field ([`TextField::take_secret`]). No field offers copy or cut in M0: every
//! field holds a password or recovery-key words, which must not reach the clipboard
//! (decision 027).

use std::ops::Range;

use gpui::{
    App, Bounds, Context, CursorStyle, ElementId, ElementInputHandler, Entity, EntityInputHandler,
    EventEmitter, FocusHandle, Focusable, GlobalElementId, KeyBinding, LayoutId, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point, ShapedLine,
    SharedString, Style, TextRun, UTF16Selection, UnderlineStyle, Window, actions, div, fill,
    point, prelude::*, relative, size,
};

use super::theme::px;
use shellf_core::SecretString;
use zeroize::Zeroizing;

use super::theme;
use crate::logic::text_buffer::{BULLET, TextBuffer};

actions!(
    text_field,
    [
        Backspace,
        Delete,
        Left,
        Right,
        SelectLeft,
        SelectRight,
        SelectAll,
        Home,
        End,
        SelectHome,
        SelectEnd,
        Paste,
        Submit,
        SubmitBack,
        Up,
        Down,
    ]
);

const KEY_CONTEXT: &str = "TextField";
/// Longest text any field accepts.
const MAX_CHARS: usize = 512;
/// Longest text a multi-line field accepts.
const MAX_MULTILINE_CHARS: usize = 20_000;

/// Key bindings of every text field. Plain Ctrl keys are fine here: they only act while a
/// field has focus.
pub fn bind_keys(cx: &mut App) {
    let ctx = Some(KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, ctx),
        KeyBinding::new("delete", Delete, ctx),
        KeyBinding::new("left", Left, ctx),
        KeyBinding::new("right", Right, ctx),
        KeyBinding::new("shift-left", SelectLeft, ctx),
        KeyBinding::new("shift-right", SelectRight, ctx),
        KeyBinding::new("ctrl-a", SelectAll, ctx),
        KeyBinding::new("home", Home, ctx),
        KeyBinding::new("end", End, ctx),
        KeyBinding::new("shift-home", SelectHome, ctx),
        KeyBinding::new("shift-end", SelectEnd, ctx),
        KeyBinding::new("ctrl-v", Paste, ctx),
        KeyBinding::new("shift-insert", Paste, ctx),
        KeyBinding::new("enter", Submit, ctx),
        KeyBinding::new("shift-enter", SubmitBack, ctx),
        KeyBinding::new("up", Up, ctx),
        KeyBinding::new("down", Down, ctx),
    ]);
}

/// What a field tells its owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextFieldEvent {
    /// The text changed.
    Changed,
    /// Enter was pressed.
    Submitted,
}

/// One text field. Create with [`TextField::new`] inside `cx.new`.
pub struct TextField {
    focus_handle: FocusHandle,
    buffer: TextBuffer,
    placeholder: SharedString,
    invalid: bool,
    enabled: bool,
    last_layout: Option<ShapedLine>,
    last_bounds: Option<Bounds<Pixels>>,
    /// Multi-line mode: the lines drawn last (byte start, shaped line) and the line height.
    last_lines: Vec<(usize, ShapedLine)>,
    last_line_height: Pixels,
    /// Multi-line mode with at least this many visible lines.
    rows: Option<usize>,
    is_selecting: bool,
    /// Drawn small, with an optional icon in front (the title bar's quick connect).
    compact: Option<Option<super::icon::Icon>>,
}

impl EventEmitter<TextFieldEvent> for TextField {}

/// Shift+Enter was pressed (the scrollback search uses it for "previous").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShiftSubmitted;

impl EventEmitter<ShiftSubmitted> for TextField {}

impl TextField {
    /// A field; `masked` for passwords. `tab_index` orders Tab and Shift+Tab on a screen.
    pub fn new(
        cx: &mut Context<Self>,
        placeholder: impl Into<SharedString>,
        masked: bool,
        tab_index: isize,
    ) -> Self {
        Self {
            focus_handle: cx.focus_handle().tab_index(tab_index).tab_stop(true),
            buffer: TextBuffer::new(masked, MAX_CHARS),
            placeholder: placeholder.into(),
            invalid: false,
            enabled: true,
            last_layout: None,
            last_bounds: None,
            last_lines: Vec::new(),
            last_line_height: px(18.),
            rows: None,
            is_selecting: false,
            compact: None,
        }
    }

    /// A multi-line field with at least `rows` visible lines: Enter starts a new line, Up
    /// and Down move between lines. Never masked.
    pub fn multiline(mut self, rows: usize) -> Self {
        self.buffer = TextBuffer::new_multiline(MAX_MULTILINE_CHARS);
        self.rows = Some(rows.max(1));
        self
    }

    /// The multi-line layout's line holding byte `offset`: (index, start).
    fn line_of(&self, offset: usize) -> Option<(usize, usize)> {
        let index = self
            .last_lines
            .iter()
            .rposition(|(start, _)| *start <= offset)?;
        Some((index, self.last_lines[index].0))
    }

    /// Up and Down in a multi-line field: the same x on the line above or below.
    fn vertical(&mut self, delta: isize, cx: &mut Context<Self>) {
        let cursor = self.buffer.cursor();
        let Some((index, start)) = self.line_of(cursor) else {
            return;
        };
        let x = self.last_lines[index].1.x_for_index(cursor - start);
        let target = index as isize + delta;
        let to = if target < 0 {
            0
        } else if let Some((start, line)) = self.last_lines.get(target as usize) {
            start + line.closest_index_for_x(x)
        } else {
            self.buffer.text().len()
        };
        self.buffer.move_to(to);
        cx.notify();
    }

    fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        if self.rows.is_some() {
            self.vertical(-1, cx);
        } else {
            cx.propagate();
        }
    }

    fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        if self.rows.is_some() {
            self.vertical(1, cx);
        } else {
            cx.propagate();
        }
    }

    /// Draws the field small, like a search box, with `icon` in front (decision 151).
    pub fn compact(mut self, icon: Option<super::icon::Icon>) -> Self {
        self.compact = Some(icon);
        self
    }

    /// The content. Keep the borrow short; never log it or store it in a `SharedString`.
    pub fn text(&self) -> &str {
        self.buffer.text()
    }

    pub fn is_empty(&self) -> bool {
        self.buffer.is_empty()
    }

    /// Hands the content out as a secret and clears the field.
    /// A copy of the content as a secret; the field keeps it.
    pub fn copy_secret(&self) -> SecretString {
        SecretString::new(self.buffer.text().to_owned())
    }

    pub fn take_secret(&mut self, cx: &mut Context<Self>) -> SecretString {
        let taken: Zeroizing<String> = self.buffer.take();
        self.forget_layout();
        cx.notify();
        // Moving the String out of the zeroizing wrapper keeps the same heap buffer, which
        // `SecretString` wipes on drop; the emptied wrapper has nothing left to wipe.
        let mut taken = taken;
        SecretString::new(std::mem::take(&mut *taken))
    }

    /// Replaces the content (for example a host typed in quick connect), caret at the end.
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.buffer.clear();
        self.buffer.replace(0..0, text);
        self.forget_layout();
        cx.notify();
    }

    /// Wipes the content.
    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.buffer.clear();
        self.forget_layout();
        cx.notify();
    }

    pub fn set_masked(&mut self, masked: bool, cx: &mut Context<Self>) {
        self.buffer.set_masked(masked);
        self.forget_layout();
        cx.notify();
    }

    /// Draws a red border, for example after a wrong answer.
    pub fn set_invalid(&mut self, invalid: bool, cx: &mut Context<Self>) {
        if self.invalid != invalid {
            self.invalid = invalid;
            cx.notify();
        }
    }

    /// A disabled field ignores typing and clicks.
    pub fn set_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.enabled != enabled {
            self.enabled = enabled;
            cx.notify();
        }
    }

    /// Focuses this field.
    pub fn focus(&self, window: &mut Window) {
        window.focus(&self.focus_handle);
    }

    fn forget_layout(&mut self) {
        // The shaped line holds a copy of what was drawn; drop it with the content.
        self.last_layout = None;
        self.is_selecting = false;
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(TextFieldEvent::Changed);
        cx.notify();
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        let b = &mut self.buffer;
        let range = b.selected_range();
        if range.is_empty() {
            b.move_to(b.previous_boundary(b.cursor()));
        } else {
            b.move_to(range.start);
        }
        cx.notify();
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        let b = &mut self.buffer;
        let range = b.selected_range();
        if range.is_empty() {
            b.move_to(b.next_boundary(range.end));
        } else {
            b.move_to(range.end);
        }
        cx.notify();
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        let b = &mut self.buffer;
        b.select_to(b.previous_boundary(b.cursor()));
        cx.notify();
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        let b = &mut self.buffer;
        b.select_to(b.next_boundary(b.cursor()));
        cx.notify();
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.select_all();
        cx.notify();
    }

    /// Home and End: the line's ends in a multi-line field, the text's otherwise.
    fn home_offset(&self) -> usize {
        if self.buffer.is_multiline() {
            self.buffer.line_start(self.buffer.cursor())
        } else {
            0
        }
    }

    fn end_offset(&self) -> usize {
        if self.buffer.is_multiline() {
            self.buffer.line_end(self.buffer.cursor())
        } else {
            self.buffer.text().len()
        }
    }

    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.move_to(self.home_offset());
        cx.notify();
    }

    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.move_to(self.end_offset());
        cx.notify();
    }

    fn select_home(&mut self, _: &SelectHome, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.select_to(self.home_offset());
        cx.notify();
    }

    fn select_end(&mut self, _: &SelectEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.buffer.select_to(self.end_offset());
        cx.notify();
    }

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        if !self.enabled {
            return;
        }
        let b = &mut self.buffer;
        if b.selected_range().is_empty() {
            b.select_to(b.previous_boundary(b.cursor()));
        }
        b.replace(b.selected_range(), "");
        self.changed(cx);
    }

    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        if !self.enabled {
            return;
        }
        let b = &mut self.buffer;
        if b.selected_range().is_empty() {
            b.select_to(b.next_boundary(b.cursor()));
        }
        b.replace(b.selected_range(), "");
        self.changed(cx);
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if !self.enabled {
            return;
        }
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let text = Zeroizing::new(text);
            self.buffer.replace(self.buffer.selected_range(), &text);
            self.changed(cx);
        }
    }

    fn submit(&mut self, _: &Submit, _: &mut Window, cx: &mut Context<Self>) {
        if self.rows.is_some() {
            if self.enabled {
                self.buffer.replace(self.buffer.selected_range(), "\n");
                self.changed(cx);
            }
            return;
        }
        cx.emit(TextFieldEvent::Submitted);
    }

    fn submit_back(&mut self, _: &SubmitBack, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(ShiftSubmitted);
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.enabled {
            return;
        }
        window.focus(&self.focus_handle);
        self.is_selecting = true;
        let offset = self.index_for_mouse_position(event.position);
        if event.modifiers.shift {
            self.buffer.select_to(offset);
        } else {
            self.buffer.move_to(offset);
        }
        cx.notify();
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_selecting {
            let offset = self.index_for_mouse_position(event.position);
            self.buffer.select_to(offset);
            cx.notify();
        }
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        if self.buffer.is_empty() {
            return 0;
        }
        if self.rows.is_some() {
            let Some(bounds) = self.last_bounds.as_ref() else {
                return 0;
            };
            if position.y < bounds.top() {
                return 0;
            }
            let row = ((position.y - bounds.top()) / self.last_line_height).floor() as usize;
            return match self.last_lines.get(row) {
                Some((start, line)) => start + line.closest_index_for_x(position.x - bounds.left()),
                None => self.buffer.text().len(),
            };
        }
        let (Some(bounds), Some(line)) = (self.last_bounds.as_ref(), self.last_layout.as_ref())
        else {
            return 0;
        };
        if position.y < bounds.top() {
            return 0;
        }
        if position.y > bounds.bottom() {
            return self.buffer.text().len();
        }
        self.buffer
            .byte_from_display(line.closest_index_for_x(position.x - bounds.left()))
    }

    /// The text to draw: bullets for masked fields.
    fn display_text(&self) -> SharedString {
        if self.buffer.is_masked() {
            std::iter::repeat_n(BULLET, self.buffer.char_count())
                .collect::<String>()
                .into()
        } else {
            self.buffer.text().to_string().into()
        }
    }
}

impl EntityInputHandler for TextField {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.buffer.range_from_ime(&range_utf16);
        actual_range.replace(self.buffer.range_to_ime(&range));
        Some(self.buffer.ime_text(&range_utf16))
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.buffer.range_to_ime(&self.buffer.selected_range()),
            reversed: self.buffer.selection_reversed(),
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.buffer
            .marked_range()
            .map(|range| self.buffer.range_to_ime(&range))
    }

    fn unmark_text(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        self.buffer.unmark();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.enabled {
            return;
        }
        let range = range_utf16
            .as_ref()
            .map(|r| self.buffer.range_from_ime(r))
            .or(self.buffer.marked_range())
            .unwrap_or(self.buffer.selected_range());
        self.buffer.replace(range, new_text);
        self.changed(cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.enabled {
            return;
        }
        let range = range_utf16
            .as_ref()
            .map(|r| self.buffer.range_from_ime(r))
            .or(self.buffer.marked_range())
            .unwrap_or(self.buffer.selected_range());
        // The new selection is given in UTF-16 units of `new_text` itself.
        let selection = new_selected_range_utf16.map(|r| {
            let to_bytes = |units: usize| {
                let mut count = 0;
                for (i, c) in new_text.char_indices() {
                    if count >= units {
                        return i;
                    }
                    count += c.len_utf16();
                }
                new_text.len()
            };
            to_bytes(r.start)..to_bytes(r.end)
        });
        self.buffer.replace_and_mark(range, new_text, selection);
        self.changed(cx);
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.buffer.range_from_ime(&range_utf16);
        if self.rows.is_some() {
            let (index, start) = self.line_of(range.start)?;
            let line = &self.last_lines[index].1;
            let top = bounds.top() + self.last_line_height * index as f32;
            let end = (range.end - start).min(line.len());
            return Some(Bounds::from_corners(
                point(bounds.left() + line.x_for_index(range.start - start), top),
                point(
                    bounds.left() + line.x_for_index(end),
                    top + self.last_line_height,
                ),
            ));
        }
        let layout = self.last_layout.as_ref()?;
        let start = self.buffer.to_display(range.start);
        let end = self.buffer.to_display(range.end);
        Some(Bounds::from_corners(
            point(bounds.left() + layout.x_for_index(start), bounds.top()),
            point(bounds.left() + layout.x_for_index(end), bounds.bottom()),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let line_point = self.last_bounds?.localize(&point)?;
        if self.rows.is_some() {
            let row = (line_point.y / self.last_line_height).floor() as usize;
            let (start, line) = self.last_lines.get(row)?;
            let index = start + line.index_for_x(line_point.x)?;
            return Some(self.buffer.to_ime(index));
        }
        let layout = self.last_layout.as_ref()?;
        // `line_point` is already relative to the field's bounds.
        let display_index = layout.index_for_x(line_point.x)?;
        Some(
            self.buffer
                .to_ime(self.buffer.byte_from_display(display_index)),
        )
    }
}

impl Focusable for TextField {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for TextField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus_handle.is_focused(window);
        let border = if self.invalid {
            theme::error()
        } else if focused {
            theme::border_focus()
        } else {
            theme::border()
        };
        div()
            .flex()
            .w_full()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .cursor(if self.enabled {
                CursorStyle::IBeam
            } else {
                CursorStyle::Arrow
            })
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::select_home))
            .on_action(cx.listener(Self::select_end))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::submit))
            .on_action(cx.listener(Self::submit_back))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .map(|d| {
                use super::theme::{height, radius, space, text};
                let compact = self.compact.is_some();
                let (size, line, h, pad_x) = if compact {
                    (text::SM, 16., height::CONTROL_SM, space::SM)
                } else {
                    (text::MD + 0.5, 18., height::CONTROL + 2., space::MD)
                };
                let leading = self.compact.flatten().map(|which| {
                    super::icon::icon(which, px(height::ICON_SM), theme::text_muted())
                });
                d.text_size(px(size)).line_height(px(line)).child(
                    div()
                        .w_full()
                        .map(|d| match self.rows {
                            Some(_) => d.min_h(px(h)).py(px(space::SM)).items_start(),
                            None => d.h(px(h)).items_center(),
                        })
                        .flex()
                        .gap(px(space::SM))
                        .px(px(pad_x))
                        .rounded(px(radius::MD))
                        .border_1()
                        .border_color(if compact && !focused && !self.invalid {
                            theme::border_subtle()
                        } else {
                            border
                        })
                        .bg(if compact {
                            theme::bg()
                        } else {
                            theme::field_bg()
                        })
                        .when(compact, |d| d.hover(|s| s.border_color(theme::border())))
                        .text_color(if self.enabled {
                            theme::text()
                        } else {
                            theme::text_disabled()
                        })
                        .overflow_hidden()
                        .children(leading)
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .overflow_hidden()
                                .child(TextElement { field: cx.entity() }),
                        ),
                )
            })
    }
}

/// Draws the text, caret and selection, and registers the field with the IME.
struct TextElement {
    field: Entity<TextField>,
}

struct PrepaintState {
    line: Option<ShapedLine>,
    cursor: Option<PaintQuad>,
    selection: Option<PaintQuad>,
    /// Multi-line mode: every line (byte start, shaped) and the selection's quads.
    lines: Vec<(usize, ShapedLine)>,
    selections: Vec<PaintQuad>,
}

impl IntoElement for TextElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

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
        let field = self.field.read(cx);
        let lines = match field.rows {
            Some(rows) => rows.max(field.buffer.text().split('\n').count()),
            None => 1,
        };
        style.size.height = (window.line_height() * lines as f32).into();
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
        let field = self.field.read(cx);
        let buffer = &field.buffer;
        let style = window.text_style();
        if field.rows.is_some() {
            return prepaint_lines(field, bounds, window);
        }

        let (display_text, color) = if buffer.is_empty() {
            (field.placeholder.clone(), theme::placeholder().into())
        } else {
            (field.display_text(), style.color)
        };
        let run = TextRun {
            len: display_text.len(),
            font: style.font(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = match buffer.marked_range().filter(|_| !buffer.is_empty()) {
            Some(marked) => {
                let start = buffer.to_display(marked.start);
                let end = buffer.to_display(marked.end);
                vec![
                    TextRun {
                        len: start,
                        ..run.clone()
                    },
                    TextRun {
                        len: end - start,
                        underline: Some(UnderlineStyle {
                            color: Some(run.color),
                            thickness: px(1.0),
                            wavy: false,
                        }),
                        ..run.clone()
                    },
                    TextRun {
                        len: display_text.len() - end,
                        ..run
                    },
                ]
                .into_iter()
                .filter(|run| run.len > 0)
                .collect()
            }
            None => vec![run],
        };

        let font_size = style.font_size.to_pixels(window.rem_size());
        let line = window
            .text_system()
            .shape_line(display_text, font_size, &runs, None);

        let selected = buffer.selected_range();
        let (selection, cursor) = if selected.is_empty() {
            let x = if buffer.is_empty() {
                px(0.)
            } else {
                line.x_for_index(buffer.to_display(buffer.cursor()))
            };
            (
                None,
                Some(fill(
                    Bounds::new(
                        point(bounds.left() + x, bounds.top()),
                        size(px(2.), bounds.bottom() - bounds.top()),
                    ),
                    theme::caret(),
                )),
            )
        } else {
            let start = line.x_for_index(buffer.to_display(selected.start));
            let end = line.x_for_index(buffer.to_display(selected.end));
            (
                Some(fill(
                    Bounds::from_corners(
                        point(bounds.left() + start, bounds.top()),
                        point(bounds.left() + end, bounds.bottom()),
                    ),
                    theme::selection(),
                )),
                None,
            )
        };
        PrepaintState {
            line: Some(line),
            cursor,
            selection,
            lines: Vec::new(),
            selections: Vec::new(),
        }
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
        let (focus_handle, enabled, empty) = {
            let field = self.field.read(cx);
            (
                field.focus_handle.clone(),
                field.enabled,
                field.buffer.is_empty(),
            )
        };
        if enabled {
            window.handle_input(
                &focus_handle,
                ElementInputHandler::new(bounds, self.field.clone()),
                cx,
            );
        }
        if let Some(selection) = prepaint.selection.take() {
            window.paint_quad(selection);
        }
        if !prepaint.lines.is_empty() {
            let line_height = window.line_height();
            for quad in prepaint.selections.drain(..) {
                window.paint_quad(quad);
            }
            for (i, (_, line)) in prepaint.lines.iter().enumerate() {
                let origin = point(bounds.left(), bounds.top() + line_height * i as f32);
                if let Err(err) = line.paint(origin, line_height, window, cx) {
                    log::warn!("could not draw a text field: {err}");
                }
            }
            if enabled
                && focus_handle.is_focused(window)
                && let Some(cursor) = prepaint.cursor.take()
            {
                window.paint_quad(cursor);
            }
            let lines = std::mem::take(&mut prepaint.lines);
            self.field.update(cx, |field, _| {
                field.last_lines = if empty { Vec::new() } else { lines };
                field.last_line_height = line_height;
                field.last_bounds = Some(bounds);
            });
            return;
        }
        let Some(line) = prepaint.line.take() else {
            return;
        };
        if let Err(err) = line.paint(bounds.origin, window.line_height(), window, cx) {
            log::warn!("could not draw a text field: {err}");
        }
        if enabled
            && focus_handle.is_focused(window)
            && let Some(cursor) = prepaint.cursor.take()
        {
            window.paint_quad(cursor);
        }
        self.field.update(cx, |field, _| {
            // Keep the layout only while there is text, for mouse hits and IME bounds.
            field.last_layout = (!empty).then_some(line);
            field.last_bounds = Some(bounds);
        });
    }
}

/// Multi-line mode: shapes each line and places the caret and selection (never masked, so
/// drawn offsets are content offsets).
fn prepaint_lines(field: &TextField, bounds: Bounds<Pixels>, window: &mut Window) -> PrepaintState {
    let buffer = &field.buffer;
    let style = window.text_style();
    let font_size = style.font_size.to_pixels(window.rem_size());
    let line_height = window.line_height();
    let shape = |text: SharedString, color: gpui::Hsla, window: &mut Window| {
        let run = TextRun {
            len: text.len(),
            font: style.font(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        window
            .text_system()
            .shape_line(text, font_size, &[run], None)
    };
    let mut lines = Vec::new();
    if buffer.is_empty() {
        lines.push((
            0,
            shape(
                field.placeholder.clone(),
                theme::placeholder().into(),
                window,
            ),
        ));
    } else {
        let mut start = 0;
        for piece in buffer.text().split('\n') {
            let text = SharedString::from(piece.to_string());
            lines.push((start, shape(text, style.color, window)));
            start += piece.len() + 1;
        }
    }
    let row_of = |offset: usize| {
        lines
            .iter()
            .rposition(|(start, _)| *start <= offset)
            .unwrap_or(0)
    };
    let top = |row: usize| bounds.top() + line_height * row as f32;
    let selected = buffer.selected_range();
    let mut selections = Vec::new();
    let mut cursor = None;
    if selected.is_empty() {
        let row = row_of(buffer.cursor());
        let x = if buffer.is_empty() {
            px(0.)
        } else {
            let (start, line) = &lines[row];
            line.x_for_index(buffer.cursor() - start)
        };
        cursor = Some(fill(
            Bounds::new(
                point(bounds.left() + x, top(row)),
                size(px(2.), line_height),
            ),
            theme::caret(),
        ));
    } else {
        let (first, last) = (row_of(selected.start), row_of(selected.end));
        for (row, (start, line)) in lines.iter().enumerate().take(last + 1).skip(first) {
            let from = if row == first {
                line.x_for_index(selected.start - start)
            } else {
                px(0.)
            };
            let to = if row == last {
                line.x_for_index(selected.end - start)
            } else {
                // The line break itself shows as a little room after the text.
                line.width + px(6.)
            };
            selections.push(fill(
                Bounds::from_corners(
                    point(bounds.left() + from, top(row)),
                    point(bounds.left() + to, top(row) + line_height),
                ),
                theme::selection(),
            ));
        }
    }
    PrepaintState {
        line: None,
        cursor,
        selection: None,
        lines,
        selections,
    }
}
