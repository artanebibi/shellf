//! Small building blocks: buttons, chips, a checkbox, tooltips and headings.

use gpui::{
    AnyView, App, ClickEvent, Div, ElementId, FontWeight, SharedString, Stateful, Window, div,
    prelude::*, px,
};

use super::theme;

/// Tab index of buttons, checkboxes and chips: after the text fields of a screen (which
/// use small numbers), in the order they are drawn.
pub const CONTROL_TAB_INDEX: isize = 100;

/// Makes an enabled control reachable with Tab, activated with Enter or Space (GPUI fires
/// `on_click` for a focused element on those keys), with a visible focus ring.
fn keyboard_focusable(control: Stateful<Div>) -> Stateful<Div> {
    control
        .tab_index(CONTROL_TAB_INDEX)
        .focus(|s| s.border_color(theme::border_focus()))
}

/// How a button looks.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    /// The main action of a screen.
    Primary,
    /// Everything else.
    Normal,
    /// Looks like a link.
    Link,
}

/// A button. `on_click` is attached only when `enabled`; a disabled button looks dimmed
/// and does nothing.
pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    kind: ButtonKind,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let base = div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .border_1()
        .border_color(gpui::transparent_black())
        .child(label.into());
    let styled = match kind {
        ButtonKind::Link => base
            .text_color(if enabled {
                theme::border_focus()
            } else {
                theme::text_disabled()
            })
            .when(enabled, |b| b.hover(|s| s.underline())),
        ButtonKind::Primary | ButtonKind::Normal => {
            let (bg, hover, fg) = match (kind, enabled) {
                (_, false) => (theme::button(), theme::button(), theme::text_disabled()),
                (ButtonKind::Primary, true) => {
                    (theme::accent(), theme::accent_hover(), theme::accent_text())
                }
                _ => (theme::button(), theme::button_hover(), theme::text()),
            };
            base.h(px(32.))
                .px(px(14.))
                .rounded(px(6.))
                .bg(bg)
                .text_color(fg)
                .text_size(px(14.))
                .when(enabled, |b| b.hover(move |s| s.bg(hover)))
        }
    };
    if enabled {
        keyboard_focusable(styled.cursor_pointer().on_click(on_click))
    } else {
        styled.cursor_default()
    }
}

/// A selectable chip, for example one auto-lock time.
pub fn chip(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .min_w(px(40.))
        .h(px(30.))
        .px(px(10.))
        .rounded(px(15.))
        .border_1()
        .text_size(px(14.))
        .cursor_pointer()
        .map(|c| {
            if selected {
                c.bg(theme::accent())
                    .border_color(theme::accent())
                    .text_color(theme::accent_text())
            } else {
                c.bg(theme::button())
                    .border_color(theme::border())
                    .text_color(theme::text())
                    .hover(|s| s.bg(theme::button_hover()))
            }
        })
        .child(label.into())
        .on_click(on_click)
        .tab_index(CONTROL_TAB_INDEX)
        .focus(|s| s.border_color(theme::border_focus()))
}

/// A checkbox with its label; the whole row is clickable.
pub fn checkbox(
    id: impl Into<ElementId>,
    checked: bool,
    label: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(4.))
        .py(px(2.))
        .rounded(px(4.))
        .border_1()
        .border_color(gpui::transparent_black())
        .cursor_pointer()
        .child(
            div()
                .size(px(18.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .border_1()
                .border_color(if checked {
                    theme::accent()
                } else {
                    theme::border()
                })
                .bg(if checked {
                    theme::accent()
                } else {
                    theme::field_bg()
                })
                .text_color(theme::accent_text())
                .text_size(px(13.))
                .when(checked, |b| b.child("\u{2713}")),
        )
        .child(label.into())
        .on_click(on_click)
        .map(keyboard_focusable)
}

/// A screen title.
pub fn heading(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(24.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme::text())
        .child(text.into())
}

/// A section title inside a screen.
pub fn subheading(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(16.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme::text())
        .child(text.into())
}

/// A paragraph of plain text.
pub fn paragraph(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(14.))
        .line_height(px(21.))
        .text_color(theme::text_muted())
        .child(text.into())
}

/// A red message under a field.
pub fn error_text(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(13.))
        .text_color(theme::error())
        .child(text.into())
}

/// The view a tooltip shows.
pub struct TooltipView {
    text: SharedString,
}

impl Render for TooltipView {
    fn render(&mut self, _window: &mut Window, _cx: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
            .px(px(8.))
            .py(px(4.))
            .rounded(px(4.))
            .bg(theme::surface())
            .border_1()
            .border_color(theme::border())
            .text_size(px(12.))
            .text_color(theme::text())
            .child(self.text.clone())
    }
}

/// A tooltip builder for `.tooltip(..)`.
pub fn tooltip(
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_window, cx| {
        let text = text.clone();
        cx.new(|_| TooltipView { text }).into()
    }
}

/// A box that looks like a text field but cannot be used yet ("Coming in a later version").
pub fn disabled_field(
    id: impl Into<ElementId>,
    placeholder: impl Into<SharedString>,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .h(px(28.))
        .px(px(8.))
        .rounded(px(5.))
        .border_1()
        .border_color(theme::border())
        .bg(theme::field_bg())
        .text_size(px(13.))
        .text_color(theme::text_disabled())
        .child(placeholder.into())
}
