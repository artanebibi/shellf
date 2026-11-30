//! The flat controls of the design system (decision 151): buttons, icon buttons, chips, a
//! checkbox, a switch, cards, labels, tooltips and headings. Every size comes from the
//! tokens in [`super::theme`]; small corners, hairline borders, no pills and no heavy fills.

use gpui::{
    AnyView, App, ClickEvent, Div, ElementId, FontWeight, SharedString, Stateful, Window, div,
    prelude::*,
};

use super::icon::{Icon, icon};
use super::theme::{self, height, px, radius, space, text};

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
    /// The main action of a screen: the accent colour.
    Primary,
    /// Everything else: a quiet surface with a hairline border.
    Normal,
    /// No fill and no border until hovered; for bars and dense rows.
    Ghost,
    /// A destructive action (delete, forget): red text on a quiet surface.
    Danger,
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
        .whitespace_nowrap()
        .child(label.into());
    let styled = match kind {
        ButtonKind::Link => base
            .text_size(px(text::MD))
            .text_color(if enabled {
                theme::accent()
            } else {
                theme::text_disabled()
            })
            .when(enabled, |b| b.hover(|s| s.underline())),
        _ => {
            let control = base
                .h(px(height::CONTROL))
                .px(px(space::LG))
                .rounded(px(radius::MD))
                .text_size(px(text::MD))
                .font_weight(FontWeight::MEDIUM);
            if !enabled {
                control
                    .when(kind != ButtonKind::Ghost, |b| {
                        b.border_color(theme::border_subtle())
                    })
                    .text_color(theme::text_disabled())
            } else {
                match kind {
                    ButtonKind::Primary => control
                        .bg(theme::accent())
                        .border_color(theme::accent())
                        .text_color(theme::accent_text())
                        .hover(|s| {
                            s.bg(theme::accent_hover())
                                .border_color(theme::accent_hover())
                        })
                        .active(|s| s.opacity(0.85)),
                    ButtonKind::Ghost => control
                        .text_color(theme::text())
                        .hover(|s| s.bg(theme::hover()))
                        .active(|s| s.bg(theme::active())),
                    ButtonKind::Danger => control
                        .bg(theme::button())
                        .border_color(theme::border())
                        .text_color(theme::error())
                        .hover(|s| s.bg(theme::button_hover()).border_color(theme::error()))
                        .active(|s| s.bg(theme::active())),
                    _ => control
                        .bg(theme::button())
                        .border_color(theme::border())
                        .text_color(theme::text())
                        .hover(|s| s.bg(theme::button_hover()))
                        .active(|s| s.bg(theme::active())),
                }
            }
        }
    };
    if enabled {
        keyboard_focusable(styled.cursor_pointer().on_click(on_click))
    } else {
        styled.cursor_default()
    }
}

/// A square ghost button with an icon, for bars and list rows. `active` marks a toggle
/// that is on (accent icon on a soft wash).
pub fn icon_button(
    id: impl Into<ElementId>,
    which: Icon,
    active: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(height::ICON_BUTTON))
        .rounded(px(radius::MD))
        .border_1()
        .border_color(gpui::transparent_black())
        .cursor_pointer()
        .when(active, |b| b.bg(theme::accent_soft()))
        .hover(|s| s.bg(theme::hover()))
        .active(|s| s.bg(theme::active()))
        .child(icon(
            which,
            px(height::ICON),
            if active {
                theme::accent()
            } else {
                theme::text_muted()
            },
        ))
        .on_click(on_click)
        .map(keyboard_focusable)
}

/// A selectable chip, for example one auto-lock time: a small flat segment, the selected
/// one on a soft accent wash with an accent hairline.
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
        .min_w(px(36.))
        .h(px(height::CONTROL_SM))
        .px(px(space::MD + 2.))
        .rounded(px(radius::MD))
        .border_1()
        .text_size(px(text::MD))
        .whitespace_nowrap()
        .cursor_pointer()
        .map(|c| {
            if selected {
                c.bg(theme::accent_soft())
                    .border_color(theme::accent())
                    .text_color(theme::text())
            } else {
                c.border_color(theme::border())
                    .text_color(theme::text_muted())
                    .hover(|s| s.bg(theme::hover()).text_color(theme::text()))
                    .active(|s| s.bg(theme::active()))
            }
        })
        .child(label.into())
        .on_click(on_click)
        .tab_index(CONTROL_TAB_INDEX)
        .focus(|s| s.border_color(theme::border_focus()))
}

/// What clicking a choice does.
type OptionHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// One choice in a [`dropdown`].
pub struct DropdownOption {
    pub label: SharedString,
    pub selected: bool,
    pub on_click: OptionHandler,
}

impl DropdownOption {
    pub fn new(
        label: impl Into<SharedString>,
        selected: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            label: label.into(),
            selected,
            on_click: Box::new(on_click),
        }
    }
}

/// A drop-down list (owner feedback): a field showing the current choice and a chevron;
/// while `open`, the choices float under it (drawn over everything, kept in the window).
/// The caller keeps the open state: `on_toggle` on the field, `on_dismiss` on a click
/// outside the list.
pub fn dropdown(
    id: &'static str,
    current: impl Into<SharedString>,
    open: bool,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    options: Vec<DropdownOption>,
    on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
) -> Div {
    let field = div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(space::MD))
        .w_full()
        .h(px(height::CONTROL))
        .px(px(space::MD + 2.))
        .rounded(px(radius::MD))
        .border_1()
        .border_color(if open {
            theme::border_focus()
        } else {
            theme::border()
        })
        .bg(theme::field_bg())
        .text_size(px(text::MD))
        .text_color(theme::text())
        .cursor_pointer()
        .hover(|s| s.bg(theme::hover()))
        .child(truncated(current).flex_1())
        .child(icon(
            if open {
                Icon::ChevronUp
            } else {
                Icon::ChevronDown
            },
            px(height::ICON),
            theme::text_muted(),
        ))
        .on_click(on_toggle)
        .map(keyboard_focusable);
    let list = open.then(|| {
        let mut list = div()
            .id((id, 1usize))
            .w(px(320.))
            .max_h(px(320.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .mt(px(space::XXS))
            .p(px(space::XS))
            .rounded(px(radius::LG))
            .bg(theme::surface())
            .border_1()
            .border_color(theme::border())
            .shadow_md()
            .text_size(px(text::MD))
            .occlude()
            .on_mouse_down_out(move |_, window, cx| on_dismiss(window, cx));
        for (i, option) in options.into_iter().enumerate() {
            let selected = option.selected;
            list = list.child(
                div()
                    .id((id, i + 2))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(space::MD))
                    .h(px(height::ROW))
                    .px(px(space::MD))
                    .rounded(px(radius::MD))
                    .cursor_pointer()
                    .text_color(theme::text())
                    .when(selected, |r| r.bg(theme::accent_soft()))
                    .hover(|s| s.bg(theme::hover()))
                    .child(
                        div()
                            .flex_none()
                            .w(px(14.))
                            .text_color(theme::accent())
                            .when(selected, |d| d.child("\u{2713}")),
                    )
                    .child(truncated(option.label).flex_1())
                    .on_click(option.on_click),
            );
        }
        gpui::deferred(gpui::anchored().snap_to_window().child(list)).with_priority(2)
    });
    div()
        .flex()
        .flex_col()
        .w_full()
        .max_w(px(360.))
        .child(field)
        .children(list)
}

/// A checkbox with its label; the whole row is clickable. Long labels wrap.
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
        .gap(px(space::MD))
        .px(px(space::XS))
        .py(px(space::XXS))
        .rounded(px(radius::MD))
        .border_1()
        .border_color(gpui::transparent_black())
        .text_size(px(text::MD))
        .cursor_pointer()
        .child(
            div()
                .flex_none()
                .size(px(16.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(radius::SM))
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
                .text_size(px(text::SM))
                .when(checked, |b| b.child("\u{2713}")),
        )
        .child(div().flex_1().min_w(px(0.)).child(label.into()))
        .on_click(on_click)
        .map(keyboard_focusable)
}

/// A small on/off switch (no label): a flat track with a square-ish knob.
pub fn switch(
    id: impl Into<ElementId>,
    on: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .w(px(30.))
        .h(px(18.))
        .p(px(2.))
        .rounded(px(radius::LG))
        .border_1()
        .cursor_pointer()
        .map(|d| {
            if on {
                d.justify_end()
                    .bg(theme::accent())
                    .border_color(theme::accent())
            } else {
                d.justify_start()
                    .bg(theme::field_bg())
                    .border_color(theme::border())
            }
        })
        .child(div().size(px(12.)).rounded(px(radius::MD)).bg(if on {
            theme::accent_text()
        } else {
            theme::text_muted()
        }))
        .on_click(on_click)
        .map(keyboard_focusable)
}

/// A raised card: surface colour, hairline border, medium corners.
pub fn card() -> Div {
    div()
        .rounded(px(radius::LG))
        .bg(theme::surface())
        .border_1()
        .border_color(theme::border())
}

/// A small uppercase label above a group ("MENU", "WINDOW THEME").
pub fn section_label(label: impl Into<SharedString>) -> Div {
    let label: SharedString = label.into();
    div()
        .text_size(px(text::XS))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme::text_muted())
        .child(SharedString::from(label.to_uppercase()))
}

/// A hairline that separates groups.
pub fn divider() -> Div {
    div()
        .h(px(1.))
        .w_full()
        .flex_none()
        .bg(theme::border_subtle())
}

/// A keyboard shortcut hint, like "Ctrl+Shift+N".
pub fn kbd(keys: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .px(px(space::XS))
        .rounded(px(radius::SM))
        .border_1()
        .border_color(theme::border())
        .text_size(px(text::XS))
        .text_color(theme::text_muted())
        .child(keys.into())
}

/// A screen title.
pub fn heading(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(text::TITLE))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme::text())
        .child(text.into())
}

/// The title of a dialog or a prompt.
pub fn dialog_title(text: impl Into<SharedString>) -> Div {
    heading(text).text_size(px(text::XL))
}

/// A settings row: a label with a wrapping description on the left, a switch on the right.
pub fn switch_row(
    id: impl Into<ElementId>,
    on: bool,
    label: impl Into<SharedString>,
    description: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(space::XL))
        .py(px(space::SM))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.))
                .gap(px(space::XXS))
                .child(
                    div()
                        .text_size(px(text::MD))
                        .text_color(theme::text())
                        .child(label.into()),
                )
                .child(paragraph(description).text_size(px(text::SM))),
        )
        .child(switch(id, on, on_click))
}

/// A section title inside a screen.
pub fn subheading(text: impl Into<SharedString>) -> Div {
    div()
        .text_size(px(text::LG))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme::text())
        .child(text.into())
}

/// A paragraph of plain text. It wraps to its container.
pub fn paragraph(text: impl Into<SharedString>) -> Div {
    div()
        .min_w(px(0.))
        .text_size(px(text::MD))
        .line_height(px(text::MD * text::LINE))
        .text_color(theme::text_muted())
        .child(text.into())
}

/// One line that never runs out of its box: it ends with an ellipsis instead.
pub fn truncated(text: impl Into<SharedString>) -> Div {
    div()
        .min_w(px(0.))
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .child(text.into())
}

/// A red message under a field.
pub fn error_text(text: impl Into<SharedString>) -> Div {
    div()
        .min_w(px(0.))
        .text_size(px(text::SM))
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
            .font_family(theme::UI_FONT)
            .max_w(px(360.))
            .px(px(space::MD))
            .py(px(space::XS))
            .rounded(px(radius::SM))
            .bg(theme::surface())
            .border_1()
            .border_color(theme::border())
            .text_size(px(text::SM))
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
