# 102: Detached tab windows

- **Context:** spec F4: detach a tab into its own window and drag it back. F9 and hard rule 6: locking hides every window. GPUI 0.2.2 has no drag and drop between windows.
- **Decision:** the ↗ button on a tab moves it into a new window (one tab per window, title "shellf" only, no machine data). The window's "Back to main window" button or its close button moves the tab back; sessions never close with the window. On lock every detached window is closed at once and its tab returns to the main window, which shows only the unlock screen; windows are not reopened on unlock. The view also draws nothing if it ever renders while locked. Ctrl+Shift+L in a detached window locks the app.
- **Why:** a button replaces the drag back because GPUI cannot drag across windows; closing (not hiding) windows on lock is the simplest way to be sure nothing stays visible, and it costs only one click to detach again.
