# 009 Auto-lock: what counts as idle

- **Context:** Spec F9: lock after a chosen idle time (default 15 min), on Windows lock and on sleep.
- **Decision:** Idle means no keyboard or mouse input anywhere in the Windows session (`GetLastInputInfo`). The app also locks on Windows lock, on a session disconnect (remote desktop or fast user switching) and before sleep. Times from 1 min to 4 h; no "never".
- **Why:** It locks when the person has stepped away, not while they work in another window. "Never" would weaken the security model.
