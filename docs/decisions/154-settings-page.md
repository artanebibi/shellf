# 154: Settings as a page with a side navigation

- **Context:** the owner wants Settings to feel like `docs/design/m6-settings-inspiration.png`, and no text may run out of the window; the old panel was a fixed 760 × 560 dialog.
- **Decision:** Settings replaces the panels and terminals inside the main window (title and status bars stay; Esc or × closes). A 220 px navigation: app mark and name, small group labels (Preferences, Vault, App), items with icons, the selected one on a soft card with a thin accent bar; a light/dark switch (shellf Warm / Warm Light) and About in the bottom corner. The content scrolls, paragraphs wrap, long values use `widgets::truncated` (ellipsis), and nothing has a fixed width wider than the smallest window.
- **Why:** a page grows with the window, so nothing overflows at the minimum size, and the terminals stay alive underneath.
