# 153: Resizable left panel

- **Context:** the owner asked for resizable side panels and terminal area.
- **Decision:** the left panel (sessions or SSH browser) has a 6 px drag handle on its right edge; dragging sets `sidebar.width` (logical pixels at 100 %, 180 to 520, default 250) in `settings.toml`, saved on drop and on close. Split panes keep their own dividers.
- **Why:** a width is not machine data, so it may live in the plain settings file (hard rule 5); storing it unscaled keeps it right when the interface size changes.
