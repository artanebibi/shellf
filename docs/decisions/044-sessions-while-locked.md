# 044 SSH sessions keep running while shellf is locked

- **Context:** Spec F9: "Locking hides every window; open SSH sessions keep running by default (setting: disconnect on lock)". Threading rule 7: locking wipes the vault key and decrypted session list; open connections keep only what they need.
- **Decision:** Sessions (connection task, terminal grid with its scrollback) live in a session manager owned by the app services, not in the workspace view, so a lock drops the view but not the sessions. After unlock the workspace shows them again. While locked no input reaches a session. With "Disconnect SSH sessions when shellf locks" on, every session is closed on lock.
- **Why:** Matches the spec; the terminal contents are needed to show the session again and never touch disk.
