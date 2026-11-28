# 085: What deleting a folder or a session removes

- **Context:** F1's right-click menu has Delete for folders and sessions. The spec does not say what happens to a folder's contents, or to a key stored in the vault for a deleted session.
- **Decision:** Deleting a folder (after a confirmation that gives the counts) removes only the folder. Its sessions and subfolders move up into its parent folder, in place. Deleting a session (also confirmed) removes it with its saved password and passphrase. A private key stored in the vault (`StoredKey`) stays, because other sessions may use it and it may exist nowhere else. Open tabs stay open.
- **Why:** a mis-click on a folder loses nothing, and a key imported into the vault is never thrown away as a side effect. A key manager (later milestone) can remove unused keys on purpose.
