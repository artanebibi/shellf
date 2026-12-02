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
        /// Open the connect form (Ctrl+Shift+N).
        NewSession,
        /// Focus the quick connect box (Ctrl+Shift+K).
        FocusQuickConnect,
        /// Close the focused pane; a tab closes with its last pane (Ctrl+Shift+W).
        CloseTab,
        /// Split the focused pane: new pane to the right (Ctrl+Shift+D).
        SplitRight,
        /// Split the focused pane: new pane below (Ctrl+Shift+E).
        SplitDown,
        /// MultiExec on or off (Ctrl+Shift+M).
        ToggleMultiExec,
        /// Move focus to the pane on the left, right, above or below (Ctrl+Shift+Arrow).
        FocusPaneLeft,
        FocusPaneRight,
        FocusPaneUp,
        FocusPaneDown,
        /// Close a dialog or overlay in the workspace (Esc).
        CloseOverlay,
        /// Open the theme picker (Ctrl+Shift+T).
        OpenThemePicker,
        ToggleMap,
        /// Start or stop recording a macro in the focused pane (Ctrl+Shift+R, spec F8).
        ToggleRecording,
        /// Open the macro editor (Ctrl+Shift+O, spec F8).
        OpenMacros,
        /// Interface size one step larger, smaller, or back to the default
        /// (Ctrl+=, Ctrl+-, Ctrl+0; decision 192).
        /// Open or close the Network tab (Ctrl+Shift+P, decision 194).
        OpenNetwork,
        InterfaceLarger,
        InterfaceSmaller,
        InterfaceReset,
    ]
);

actions!(map, [CloseMap, MapZoomIn, MapZoomOut]);

actions!(
    sidebar,
    [
        /// Up and Down in the sessions sidebar.
        SelectUp,
        SelectDown,
        /// Enter: open the selected session, or open/close the selected folder.
        OpenSelected,
        /// Left and Right: close or open the selected folder.
        CollapseSelected,
        ExpandSelected,
        /// Esc: close a menu or dialog, else clear the search.
        ClearSearch,
        /// Delete: delete the selected session or folder (asks first).
        DeleteSelected,
    ]
);

actions!(
    terminal,
    [
        /// Tab and Shift+Tab go to the shell while the terminal has focus.
        SendTab,
        SendBackTab,
        /// Ctrl+Shift+C.
        CopySelection,
        /// Ctrl+Shift+V.
        PasteClipboard,
        /// Terminal font one step larger or smaller (Ctrl+mouse wheel; Ctrl+= and Ctrl+- change
        /// the interface size since decision 192).
        ZoomIn,
        ZoomOut,
        /// Ctrl+Shift+F: search in scrollback.
        SearchScrollback,
        /// Ctrl+Shift+H: pause or resume keyword highlighting in this tab (spec F12).
        ToggleHighlight,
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
        KeyBinding::new("ctrl-tab", NextTab, None),
        KeyBinding::new("ctrl-shift-tab", PrevTab, None),
        KeyBinding::new("escape", CloseSettings, Some("Settings")),
        KeyBinding::new("ctrl-shift-n", NewSession, Some("Workspace")),
        KeyBinding::new("ctrl-shift-k", FocusQuickConnect, Some("Workspace")),
        KeyBinding::new("ctrl-shift-w", CloseTab, Some("Workspace")),
        KeyBinding::new("ctrl-shift-d", SplitRight, Some("Workspace")),
        KeyBinding::new("ctrl-shift-e", SplitDown, Some("Workspace")),
        KeyBinding::new("ctrl-shift-m", ToggleMultiExec, Some("Workspace")),
        KeyBinding::new("ctrl-shift-left", FocusPaneLeft, Some("Workspace")),
        KeyBinding::new("ctrl-shift-right", FocusPaneRight, Some("Workspace")),
        KeyBinding::new("ctrl-shift-up", FocusPaneUp, Some("Workspace")),
        KeyBinding::new("ctrl-shift-down", FocusPaneDown, Some("Workspace")),
        KeyBinding::new("ctrl-shift-t", OpenThemePicker, Some("Workspace")),
        KeyBinding::new("ctrl-shift-g", ToggleMap, Some("Workspace")),
        KeyBinding::new("ctrl-shift-r", ToggleRecording, Some("Workspace")),
        KeyBinding::new("ctrl-shift-o", OpenMacros, Some("Workspace")),
        KeyBinding::new("ctrl-shift-p", OpenNetwork, Some("Workspace")),
        KeyBinding::new("escape", CloseMap, Some("MapView")),
        KeyBinding::new("+", MapZoomIn, Some("MapCanvas")),
        KeyBinding::new("=", MapZoomIn, Some("MapCanvas")),
        KeyBinding::new("shift-=", MapZoomIn, Some("MapCanvas")),
        KeyBinding::new("-", MapZoomOut, Some("MapCanvas")),
        KeyBinding::new("escape", CloseOverlay, Some("Overlay")),
        KeyBinding::new("up", SelectUp, Some("Sidebar")),
        KeyBinding::new("down", SelectDown, Some("Sidebar")),
        KeyBinding::new("enter", OpenSelected, Some("Sidebar")),
        KeyBinding::new("left", CollapseSelected, Some("Sidebar")),
        KeyBinding::new("right", ExpandSelected, Some("Sidebar")),
        KeyBinding::new("escape", ClearSearch, Some("Sidebar")),
        KeyBinding::new("delete", DeleteSelected, Some("Sidebar")),
        KeyBinding::new("tab", SendTab, Some("Terminal")),
        KeyBinding::new("shift-tab", SendBackTab, Some("Terminal")),
        KeyBinding::new("ctrl-shift-c", CopySelection, Some("Terminal")),
        KeyBinding::new("ctrl-shift-v", PasteClipboard, Some("Terminal")),
        KeyBinding::new("ctrl-=", InterfaceLarger, None),
        KeyBinding::new("ctrl-+", InterfaceLarger, None),
        KeyBinding::new("ctrl-shift-=", InterfaceLarger, None),
        KeyBinding::new("ctrl--", InterfaceSmaller, None),
        KeyBinding::new("ctrl-0", InterfaceReset, None),
        KeyBinding::new("ctrl-shift-f", SearchScrollback, Some("Terminal")),
        KeyBinding::new("ctrl-shift-h", ToggleHighlight, Some("Terminal")),
    ]);
    crate::ui::text_field::bind_keys(cx);
}
