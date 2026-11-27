# 016 Vault opening edge cases

- **Context:** Decision 014 covers the backup; three edge cases were still open: a `vault.bin` from a newer shellf, password changes with new Argon2id settings, and the unlock-delay clock moving backwards.
- **Decision:** A `TooNew` primary (format or body schema) is refused and never bypassed for the backup. If `change_password` gets settings different from the recovery slot's, the recovery slot is re-wrapped too (same phrase, new salt), so both slots keep the same cost. (Clock moving backwards: superseded by decision 036.)
- **Why:** Opening the older backup and saving would overwrite data a newer build wrote. Equal cost on both slots keeps the weaker one from being the cheaper target.
