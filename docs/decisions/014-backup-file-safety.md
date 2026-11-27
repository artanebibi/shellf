# 014 Keeping vault.bin.bak safe

- **Context:** `vault.bin.bak` keeps the previous vault. After a password change it would still open with the old password, and after opening a damaged `vault.bin` the next save must not replace the good backup.
- **Decision:** Saves take a backup policy: normally the old `vault.bin` becomes the backup; after a password change, a new recovery key or opening from the backup, the backup gets the new data too. A `vault.bin` that is not a complete vault file is never copied over the backup. A wrong password never falls back to the backup.
- **Why:** Stops an old (maybe leaked) password from opening the backup, and keeps the backup usable.
