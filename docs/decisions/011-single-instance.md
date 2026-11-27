# 011 One running copy per data folder

- **Context:** Two copies saving the same `vault.bin` could lose changes.
- **Decision:** At start the app takes an exclusive lock on `shellf.lock` in its data folder (`std::fs::File::try_lock`). If another copy holds it, a message box says shellf is already running and the new copy exits.
- **Why:** Simple, needs no unsafe code, and releases itself if the app crashes.
