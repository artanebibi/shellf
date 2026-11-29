//! Right-click menus and small modal dialogs, built from GPUI 0.2.2's `deferred` (draws on
//! top of everything else) and `anchored` (placed at the pointer, kept inside the window).

use gpui::{
    AnyElement, App, ClickEvent, Div, MouseButton, Pixels, Point, SharedString, Window, anchored,
    deferred, div, point, prelude::*,
};

use super::theme::px;

use super::theme;
use super::widgets::tooltip;

type Handler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// One line of a menu.
pub struct MenuItem {
    label: SharedString,
    enabled: bool,
    /// Why a disabled item is disabled.
    note: Option<&'static str>,
    on_click: Option<Handler>,
    danger: bool,
    /// A colour square in front of the label (tab colours).
    swatch: Option<gpui::Rgba>,
}

impl MenuItem {
    pub fn new(
        label: impl Into<SharedString>,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            label: label.into(),
            enabled: true,
            note: None,
            on_click: Some(Box::new(on_click)),
            danger: false,
            swatch: None,
        }
    }

    /// An item that cannot be used yet, with the reason as its tooltip.
    #[allow(dead_code)] // For menu items whose feature comes in a later milestone.
    pub fn disabled(label: impl Into<SharedString>, note: &'static str) -> Self {
        Self {
            label: label.into(),
            enabled: false,
            note: Some(note),
            on_click: None,
            danger: false,
            swatch: None,
        }
    }

    /// A colour square in front of the label (`None`: an empty, outlined square).
    pub fn swatch(mut self, color: Option<gpui::Rgba>) -> Self {
        self.swatch = Some(color.unwrap_or(gpui::Rgba {
            r: 0.,
            g: 0.,
            b: 0.,
            a: 0.,
        }));
        self
    }

    /// Drawn in red (Delete).
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
}

/// A menu at `position` (window coordinates). A click outside calls `dismiss`.
pub fn context_menu(
    position: Point<Pixels>,
    items: Vec<MenuItem>,
    dismiss: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let mut list = div()
        .id("context-menu")
        .min_w(px(200.))
        .flex()
        .flex_col()
        .p(px(4.))
        .rounded(px(theme::radius::LG))
        .bg(theme::surface())
        .border_1()
        .border_color(theme::border())
        .shadow_md()
        .text_size(px(theme::text::MD))
        .occlude()
        .on_mouse_down_out(move |_, window, cx| dismiss(window, cx));
    for (i, item) in items.into_iter().enumerate() {
        let row = div()
            .id(("menu-item", i))
            .px(px(10.))
            .py(px(5.))
            .rounded(px(theme::radius::MD))
            .flex()
            .items_center()
            .gap(px(theme::space::MD))
            .when_some(item.swatch, |r, c| {
                r.child(
                    div()
                        .flex_none()
                        .size(px(12.))
                        .rounded(px(theme::radius::SM))
                        .bg(c)
                        .border_1()
                        .border_color(theme::border()),
                )
            })
            .child(item.label);
        let row = if item.enabled {
            let handler = item.on_click;
            row.cursor_pointer()
                .text_color(if item.danger {
                    theme::error()
                } else {
                    theme::text()
                })
                .hover(|s| s.bg(theme::hover()))
                .when_some(handler, |r, h| r.on_click(h))
        } else {
            row.text_color(theme::text_disabled())
                .when_some(item.note, |r, n| r.tooltip(tooltip(n)))
        };
        list = list.child(row);
    }
    deferred(anchored().position(position).snap_to_window().child(list))
        .with_priority(2)
        .into_any_element()
}

/// A modal card centred in the window over a dim backdrop. Clicks on the backdrop do
/// nothing (Esc or the card's buttons close it).
pub fn modal(window: &Window, card: Div) -> AnyElement {
    let size = window.viewport_size();
    deferred(
        anchored().position(point(px(0.), px(0.))).child(
            div()
                .id("modal-backdrop")
                .w(size.width)
                .h(size.height)
                .flex()
                .items_center()
                .justify_center()
                .bg(theme::overlay_scrim())
                .occlude()
                // Keep right-clicks from reaching the sidebar underneath.
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .child(
                    card.w(px(420.))
                        .max_w(gpui::relative(0.94))
                        .p(px(20.))
                        .rounded(px(theme::radius::LG))
                        .bg(theme::surface())
                        .border_1()
                        .border_color(theme::border())
                        .text_color(theme::text())
                        .flex()
                        .flex_col()
                        .gap(px(12.)),
                ),
        ),
    )
    .with_priority(3)
    .into_any_element()
}
