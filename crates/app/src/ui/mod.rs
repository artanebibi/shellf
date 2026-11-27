//! The views. The root view shows exactly one screen at a time (hard rule 6: lock screen
//! first; while locked, nothing about the workspace exists).

pub mod new_password;
pub mod password_form;
pub mod root;
pub mod settings;
pub mod setup;
pub mod text_field;
pub mod theme;
pub mod unlock;
pub mod widgets;
pub mod workspace;

use gpui::{Div, Pixels, div, prelude::*, px};

/// A card of the given width in the middle of the window, for the lock and setup screens.
pub fn centered_card(body: Div, width: Pixels) -> Div {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(theme::bg())
        .text_color(theme::text())
        .child(
            div()
                .w(width)
                .p(px(28.))
                .rounded(px(10.))
                .bg(theme::surface())
                .border_1()
                .border_color(theme::border())
                .child(body),
        )
}
