# 037 A password change or new recovery key also replaces the data key

- **Context:** Security review (M0, finding F1): the spec re-wraps the same data key on a password change ("changing the password never re-encrypts the data"), so an old copy of `vault.bin` (OneDrive version history, an old backup) plus the old password reveals the data key, which then decrypts every later vault file.
- **Decision:** `change_password` and `rotate_recovery_phrase` generate a new random data key, re-wrap both slots and re-seal the body under it. Changing the password re-derives the recovery slot key from the phrase held in memory; making a new recovery key needs the current password. This deviates from that one spec sentence; the two-slot envelope design stays.
- **Why:** The spec's threat model includes backups and cloud sync of the app folder. The vault body is small, so re-encrypting it costs milliseconds; only the extra Argon2id derivation (about 1 s) is noticeable.
