# 010 Disk reads at startup

- **Context:** Threading rule 1: the UI thread never does disk I/O. The cold-start target is under 300 ms.
- **Decision:** Before the window opens, the main thread may read `settings.toml`, check which vault files exist and take the single-instance lock. Once the window is open, every file access (vault, settings saves, logs, unlock-delay file) runs on background threads.
- **Why:** These few tiny reads happen before there is any UI to freeze.
