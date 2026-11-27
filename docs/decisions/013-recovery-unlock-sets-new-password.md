# 013 After unlocking with the recovery key

- **Context:** The recovery key is for a forgotten master password.
- **Decision:** After a recovery-key unlock the user must set a new master password before the main window opens. The recovery key stays the same (a new one can be made from Settings later).
- **Why:** Someone who forgot the password needs a new one; leaving the old wrapping in place would keep a password they no longer know.
