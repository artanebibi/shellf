//! App-wide actions and their default shortcuts (spec "UI layout: Default shortcuts").
//! Every app shortcut uses Ctrl+Shift, so plain Ctrl keys always reach the shell.

use gpui::{App, KeyBinding, actions};

actions!(
    shellf,
    [
        /// Lock now (Ctrl+Shift+L).
        LockNow,
        /// Show or hide the sessions sidebar (Ctrl+Shift+S).
        ToggleSidebar,
        /// Show or hide the file panel (Ctrl+Shift+B).
        ToggleFilePanel,
        /// Next tab (Ctrl+Tab).
        NextTab,
        /// Previous tab (Ctrl+Shift+Tab).
        PrevTab,
        /// Close the settings panel (Esc).
        CloseSettings,
        /// Move focus to the next field (Tab).
        FocusNext,
        /// Move focus to the previous field (Shift+Tab).
        FocusPrev,
    ]
);

/// Registers the default key bindings.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-shift-l", LockNow, None),
        KeyBinding::new("tab", FocusNext, None),
        KeyBinding::new("shift-tab", FocusPrev, None),
        KeyBinding::new("ctrl-shift-s", ToggleSidebar, Some("Workspace")),
        KeyBinding::new("ctrl-shift-b", ToggleFilePanel, Some("Workspace")),
        KeyBinding::new("ctrl-tab", NextTab, Some("Workspace")),
        KeyBinding::new("ctrl-shift-tab", PrevTab, Some("Workspace")),
        KeyBinding::new("escape", CloseSettings, Some("Settings")),
    ]);
    crate::ui::text_field::bind_keys(cx);
}
