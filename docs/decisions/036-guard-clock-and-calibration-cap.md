# 036 Unlock delay when the clock moves back; calibration memory cap

- **Context:** Review of the vault (lead, M0): moving the clock back more than 60 s skipped the wrong-password wait entirely, and calibration could pick up to 1 GiB of Argon2id memory.
- **Decision:** If the clock is earlier than the last wrong attempt, that attempt is re-anchored at the current time, so the wait restarts (never skipped, never longer than one 60 s wait). Calibration raises memory only up to 512 MiB, then raises passes.
- **Why:** Changing the clock must not bypass the delay, and a wrong clock must not lock anyone out for hours. An encrypted backup made on a big PC must still open on a small laptop (spec F9 Backup) without needing gigabytes of RAM.
