# 192: Ctrl+= / Ctrl+- change the interface size; Appearance uses drop-downs and a slider

- **Context:** the owner asked for Ctrl+= and Ctrl+- to change the interface size, drop-downs in Settings → Appearance, and a slider for the interface size. Ctrl+= / Ctrl+- zoomed the terminal font until now.
- **Decision:** Ctrl+= (also Ctrl++ and Ctrl+Shift+=) and Ctrl+- step the interface size by 5 % between 75 % and 150 %, Ctrl+0 resets it to the default, from any screen of the main window. The terminal font keeps Ctrl+mouse wheel and Settings → Terminal. Window and terminal themes are drop-downs; the interface size is a slider (drag or click; a drag applies when let go, so the page does not rescale under the pointer).
- **Why:** the owner's request; one shortcut doing two things depending on focus would be confusing, and the mouse wheel zoom already covers the terminal font.
