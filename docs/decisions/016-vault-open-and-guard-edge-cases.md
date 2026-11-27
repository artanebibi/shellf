# 016 Vault opening edge cases

- **Context:** Decision 014 covers the backup; three edge cases were still open: a `vault.bin` from a newer shellf, password changes with new Argon2id settings, and the unlock-delay clock moving backwards.
- **Decision:** A `TooNew` primary (format or body schema) is refused and never bypassed for the backup. If `change_password` gets settings different from the recovery slot's, the recovery slot is re-wrapped too (same phrase, new salt), so both slots keep the same cost. If the clock is earlier than the last failure by up to 60 s the full wait applies; by more, the stored time is ignored (no wait).
- **Why:** Opening the older backup and saving would overwrite data a newer build wrote. Equal cost on both slots keeps the weaker one from being the cheaper target. The guard file is plain and editable anyway (Argon2id is the real protection), so a bounded rule beats locking out a user whose clock jumped.
