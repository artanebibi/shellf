# 020 Locked memory quota and the system event window

- **Context:** `VirtualLock` fails once the locked pages exceed the process's minimum working set (about 200 KB by default); lock and sleep notifications need a window.
- **Decision:** On a quota failure `LockedBuf` raises the working-set limits by its own size and retries once; if that fails it stays usable but unlocked (`is_locked() == false`). An empty buffer allocates nothing and counts as locked. Events come from a hidden, never-shown top-level window (class `shellf.SystemEvents`, registered once per process) on its own thread.
- **Why:** Keys stay out of the page file without failing startup on locked-down PCs; message-only windows miss `WM_POWERBROADCAST`, so a hidden top-level window is required.
