# 070: What the theme picker changes

- **Context:** spec F11 says the picker previews on the open terminal and Enter applies; tabs can also have their own theme from the session or its folders.
- **Decision:** the picker (and Settings → Appearance) sets the default terminal theme in Settings. The preview shows on the active tab and on the window (unless the window has its own theme); Enter saves Settings and re-applies every tab, so a tab with its own session or folder theme goes back to that theme, and the picker says so. The picker floats at the top right with no dimming so the preview stays visible. Esc or Ctrl+Shift+T again reverts.
- **Why:** per-session and per-folder themes are set in the session form; one clear meaning for the picker avoids silently editing vault data from a theme list.
