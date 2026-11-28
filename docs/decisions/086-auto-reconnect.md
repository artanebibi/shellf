# 086: Auto-reconnect schedule

- **Context:** F2 "Keys" has a per-session auto-reconnect. The brief gives the waits (2, 5, 10, 30 and 60 s), a visible banner and Esc to stop.
- **Decision:** Only a lost connection (`Network`) or an unreachable server (`Timeout`) is retried. A shell that exited, a user close, "disconnect on lock", a failed login and host-key problems are never retried. After the five waits shellf keeps trying every 60 s. It stops when a try connects (the schedule then starts again from 2 s), when the user presses Esc or R, or when the tab is closed. While shellf is locked, a due try waits until the unlock. The schedule is pure logic in `crates/app/src/logic/reconnect.rs`.
- **Why:** servers that reboot and VPNs that drop come back after minutes, not seconds, and one try a minute costs nothing. Anything that needs the user (a wrong password, a changed key) must not be retried by itself.
