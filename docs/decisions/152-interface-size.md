# 152: Interface size

- **Context:** the owner finds buttons, tabs and terminals too big and asked for a smaller scale or a setting.
- **Decision:** Settings → Appearance → Interface size (85, 90, 100, 110, 125 %; default 90 %, `appearance.interface_size` in `settings.toml`). Views write `px(..)` from `ui::theme`, which multiplies by the factor, and windows set GPUI's rem size from it, so one helper scales every UI size. Geometry that must not scale (the terminal grid and its overlays in `terminal_view`, the map projection, pointer positions) keeps `gpui::px`. The terminal font size stays its own setting.
- **Why:** one multiplier covers every view without touching each number; the default is clearly smaller than before, and 100 to 125 % remain for large screens.
