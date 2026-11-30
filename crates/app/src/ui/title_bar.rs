//! The custom title bar (decision 151), drawn by shellf instead of Windows: no accent
//! colour, the app's actions in it, like VS Code's.
//!
//! The windows open with `TitlebarOptions { appears_transparent: true }`, so Windows draws
//! no caption. The bar marks itself `WindowControlArea::Drag` (Windows treats it as the
//! caption: drag, double-click to maximise, snap, the system menu on right-click) and the
//! minimise, maximise and close buttons as `Min`, `Max` and `Close`, so Windows runs them
//! (and shows the snap layouts over maximise on Windows 11). Every clickable item in the
//! bar occludes the drag area under it, otherwise Windows would take the click.

use gpui::{
    AnyElement, App, ClickEvent, Div, ElementId, FontWeight, Hsla, SharedString, Stateful, Window,
    WindowControlArea, div, prelude::*,
};
use shellf_core::APP_NAME;

use super::icon::{Icon, app_mark, icon};
use super::theme::{self, height, px, radius, space, text};
use super::widgets::{CONTROL_TAB_INDEX, tooltip};

/// Width of the minimise, maximise and close buttons (at 100 %).
const CAPTION_WIDTH: f32 = 46.;
/// The close button's hover colour (the Windows convention, same in light and dark).
const CLOSE_HOVER: u32 = 0xc42b1c;
/// The strip along the top edge left to Windows for resizing (not scaled: a frame size).
const RESIZE_STRIP: f32 = 4.;

/// A title bar: the app mark, then `left` (actions), `center` (quick connect) in the middle
/// and `right` (layout toggles) before the caption buttons.
pub fn title_bar(
    window: &Window,
    left: Vec<AnyElement>,
    center: Option<AnyElement>,
    right: Vec<AnyElement>,
) -> Stateful<Div> {
    let maximized = window.is_maximized();
    div()
        .id("title-bar")
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .w_full()
        .h(px(height::TITLE_BAR))
        .bg(theme::titlebar())
        .border_b_1()
        .border_color(theme::border_subtle())
        .text_color(theme::text_muted())
        .window_control_area(WindowControlArea::Drag)
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .h_full()
                .pl(px(space::MD + 2.))
                .pr(px(space::XS))
                .child(app_mark(px(18.))),
        )
        // The actions keep their full width; the quick connect box gives way first.
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .h_full()
                .gap(px(space::XXS))
                .children(left),
        )
        .child(div().flex_1())
        .child(
            div()
                .flex()
                .flex_1()
                .min_w(px(0.))
                .max_w(px(520.))
                .justify_center()
                .px(px(space::MD))
                .children(center),
        )
        .child(div().flex_1())
        .child(
            div()
                .flex()
                .flex_none()
                .h_full()
                .items_center()
                .justify_end()
                .gap(px(space::XXS))
                .pr(px(space::SM))
                .children(right),
        )
        .child(caption_buttons(maximized))
        .when(!maximized, |bar| {
            // Windows answers "top edge" (resize) only where no control area is hit.
            bar.child(
                div()
                    .id("title-bar-resize-edge")
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(gpui::px(RESIZE_STRIP))
                    .occlude(),
            )
        })
}

/// The bar for screens without actions (lock, setup, detached windows): the app mark and
/// a title on the left.
pub fn simple_title_bar(window: &Window, title: impl Into<SharedString>) -> Stateful<Div> {
    title_bar(
        window,
        vec![bar_title(title).into_any_element()],
        None,
        Vec::new(),
    )
}

/// Plain text in the bar, for example the app name.
pub fn bar_title(title: impl Into<SharedString>) -> Div {
    div()
        .px(px(space::XS))
        .text_size(px(text::SM))
        .text_color(theme::text_muted())
        .whitespace_nowrap()
        .child(title.into())
}

/// The app name, as shown next to the mark on screens without actions.
pub fn app_title() -> Div {
    bar_title(APP_NAME).font_weight(FontWeight::MEDIUM)
}

/// A flat text action in the bar ("New", "Tunnels"). `active` marks a mode that is on
/// (MultiExec, the map). A disabled item is dimmed and does nothing.
pub fn bar_item(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let item = div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .h(px(height::CONTROL_SM))
        .px(px(space::MD))
        .rounded(px(radius::MD))
        .border_1()
        .border_color(gpui::transparent_black())
        .text_size(px(text::MD))
        .whitespace_nowrap()
        .occlude()
        .child(label.into());
    if !enabled {
        return item.text_color(theme::text_disabled());
    }
    item.cursor_pointer()
        .map(|d| {
            if active {
                d.bg(theme::accent_soft()).text_color(theme::accent())
            } else {
                d.text_color(theme::text_muted())
            }
        })
        .hover(|s| s.bg(theme::hover()).text_color(theme::text()))
        .active(|s| s.bg(theme::active()))
        .on_click(on_click)
        .tab_index(CONTROL_TAB_INDEX)
        .focus(|s| s.border_color(theme::border_focus()))
}

/// A small icon toggle in the bar (show or hide the sidebar, the browser).
pub fn bar_toggle(
    id: impl Into<ElementId>,
    which: Icon,
    on: bool,
    tip: &'static str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(height::CONTROL_SM + 2.))
        .rounded(px(radius::MD))
        .cursor_pointer()
        .occlude()
        .hover(|s| s.bg(theme::hover()))
        .active(|s| s.bg(theme::active()))
        .child(icon(
            which,
            px(height::ICON),
            if on {
                theme::text()
            } else {
                theme::text_muted()
            },
        ))
        .tooltip(tooltip(tip))
        .on_click(on_click)
}

/// A vertical hairline between groups of bar items.
pub fn bar_separator() -> Div {
    div()
        .flex_none()
        .w(px(1.))
        .h(px(16.))
        .mx(px(space::XS))
        .bg(theme::border())
}

/// Minimise, maximise or restore, and close. Windows handles the clicks (and the snap
/// layouts flyout); the hover colours are drawn here.
fn caption_buttons(maximized: bool) -> Div {
    let button = |id: &'static str, which: Icon, area: WindowControlArea, close: bool| {
        let red: Hsla = gpui::rgb(CLOSE_HOVER).into();
        div()
            .id(id)
            .group(id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .w(px(CAPTION_WIDTH))
            .h_full()
            .occlude()
            .window_control_area(area)
            .map(|d| {
                if close {
                    d.hover(move |s| s.bg(red))
                } else {
                    d.hover(|s| s.bg(theme::hover()))
                        .active(|s| s.bg(theme::active()))
                }
            })
            .child(icon(which, px(14.), theme::text_muted()).when(close, |i| {
                i.group_hover(id, |s| s.text_color(gpui::white()))
            }))
    };
    div()
        .flex()
        .flex_none()
        .h_full()
        .child(button(
            "caption-min",
            Icon::Minus,
            WindowControlArea::Min,
            false,
        ))
        .child(button(
            "caption-max",
            if maximized {
                Icon::WindowRestore
            } else {
                Icon::Square
            },
            WindowControlArea::Max,
            false,
        ))
        .child(button(
            "caption-close",
            Icon::Close,
            WindowControlArea::Close,
            true,
        ))
}
