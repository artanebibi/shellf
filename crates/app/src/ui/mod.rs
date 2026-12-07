//! The views. The root view shows exactly one screen at a time (hard rule 6: lock screen
//! first; while locked, nothing about the workspace exists).

pub mod color_picker;
pub mod context_menu;
pub mod detached;
pub mod file_panel;
pub mod highlight_editor;
pub mod home;
pub mod icon;
pub mod import;
pub mod macro_editor;
pub mod map_view;
pub mod monitor_bar;
pub mod network;
pub mod new_password;
pub mod panes;
pub mod password_form;
pub mod place_picker;
pub mod prompt;
pub mod restore;
pub mod root;
pub mod session_form;
pub mod settings;
pub mod settings_ai;
pub mod setup;
pub mod sidebar;
pub mod terminal_font;
pub mod terminal_view;
pub mod text_field;
pub mod theme;
pub mod theme_editor;
pub mod theme_picker;
pub mod title_bar;
pub mod tunnels;
pub mod unlock;
pub mod widgets;
pub mod workspace;

use gpui::{Div, Pixels, div, prelude::*, relative};

use theme::px;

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
            widgets::card()
                .id("centered-card")
                .overflow_y_scroll()
                .w(width)
                .max_w(relative(0.92))
                .max_h(relative(0.94))
                .p(px(theme::space::XXL + 4.))
                .child(body),
        )
}

/// Plain words for a vault error that reaches the screen.
pub fn plain_vault_error(err: &shellf_vault::VaultError) -> String {
    use shellf_vault::VaultError;
    match err {
        VaultError::WeakPassword => "That password is too weak. Use at least 12 characters, \
            rated Good or better."
            .to_string(),
        VaultError::Io(_) => "shellf could not read or write your vault file. Another program \
            (antivirus, backup or sync software) may be using it."
            .to_string(),
        VaultError::Damaged => "The vault file is damaged.".to_string(),
        VaultError::TooNew => "This vault was created by a newer version of shellf.".to_string(),
        other => format!("Something went wrong: {other}."),
    }
}

/// Re-renders `view` every second while `keep_going` says so (live countdowns).
/// `keep_going` runs on the UI thread after each tick.
pub fn tick_every_second<V: 'static>(
    cx: &mut gpui::Context<V>,
    keep_going: impl Fn(&mut V, &mut gpui::Context<V>) -> bool + 'static,
) {
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(1))
                .await;
            let go = this
                .update(cx, |view, cx| {
                    cx.notify();
                    keep_going(view, cx)
                })
                .unwrap_or(false);
            if !go {
                break;
            }
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vault_errors_in_plain_words() {
        use shellf_vault::VaultError;
        let weak = plain_vault_error(&VaultError::WeakPassword);
        assert!(weak.contains("12 characters"), "{weak}");
        let io = plain_vault_error(&VaultError::Io(std::io::Error::other("x")));
        assert!(io.contains("Another program"), "{io}");
    }
}
