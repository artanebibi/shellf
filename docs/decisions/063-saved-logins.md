# 063: Saved logins live only in the vault

- **Context:** the owner wants saved sessions to log in without prompts, stored securely on the laptop. Hard rules 5 and 7.
- **Decision:** a saved password (`Auth::Password.saved`) or key passphrase (`Auth::Key.passphrase`) is stored only inside the encrypted vault; private keys either live in the vault (`StoredKey`) or stay a file path. The password prompt of a saved session offers "Save in the vault", and the password is saved only after the server accepted it. Opening a session reads its secret on a background thread right before connecting and hands it straight to that session's SSH task; tabs, the sidebar and the form never keep a copy (the form wipes its fields when it closes or the app locks). A rejected saved password asks again and offers to replace the saved one.
- **Why:** no prompts for the owner, while a secret exists in clear only in the unlocked vault and in the one SSH task that needs it (and russh's own copies, P-006).
