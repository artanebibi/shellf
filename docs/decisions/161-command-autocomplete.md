# 161: Command autocomplete without AI (owner feedback item 4)

- **Context:** the owner wants Linux command autocomplete in the terminal, no AI.
- **Decision:** `crates/complete` ranks three sources: a bundled list of ~150 common commands with options and descriptions written for shellf (`data/commands.txt`, no GPL completion data), the server's own commands from `compgen -c` (once the UI loads them, bundled commands the server lacks are hidden), and the user's history (frecency: the last few lines win, then frequency). First word: command names; after it: earlier lines and options. Ghost text prefers an earlier line (like fish), else the top suggestion. Lines typed with a leading space are not recorded, like bash's `ignorespace`.
- **History** is machine data: serializable for the vault, redacting `Debug`, wiped on drop, capped at 2,000 lines.
- **Why:** predictable, offline and fast (5,000 commands plus a full 2,000-line history: about 0.2 ms per keystroke in a release build).
