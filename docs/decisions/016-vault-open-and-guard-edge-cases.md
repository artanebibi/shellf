# 016 Vault opening edge cases

- **Context:** Decision 014 covers the backup; open cases were a `vault.bin` from a newer shellf and the master password policy outside the UI. (The Argon2id cost of both slots and the clock rule first decided here are now covered by decisions 037 and 036.)
- **Decision:** A `TooNew` primary (format or body schema) is refused and never bypassed for the backup. `create` and `change_password` also refuse passwords that fail the decision 007 policy (`VaultError::WeakPassword`), so the rule does not depend on the UI. Both slots always share one set of Argon2id settings.
- **Why:** Opening the older backup and saving would overwrite data a newer build wrote. Checking the policy where the key is made means no caller can skip it. Equal cost on both slots keeps the weaker one from being the cheaper target.
