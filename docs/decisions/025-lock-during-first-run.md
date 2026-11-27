# 025 Locking during first-run setup

- **Context:** Auto-lock, Windows lock and sleep can happen while first-run setup is open, when no vault exists on disk yet but a new one (and its recovery words) may be in memory.
- **Decision:** A lock during setup drops the unsaved vault and restarts setup at the welcome step (new words next time). While the vault is being written, the lock waits and happens right after the save, before the workspace opens.
- **Why:** There is nothing to unlock yet, and leaving the recovery words on screen for anyone at an unattended PC would defeat them. Interrupting a save could leave a vault the user never finished setting up.
