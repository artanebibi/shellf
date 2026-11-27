# 028 A lock cancels vault work that is still running

- **Context:** Milestone review (M0, F1, F4): an unlock attempt or a password change runs Argon2id for 1 to 3 seconds in the background. A lock arriving in that time was lost, and a failed save after an in-memory password change left the session and the file disagreeing.
- **Decision:** Every unlock or recovery attempt takes a ticket from one gate; a lock cancels all tickets, and a cancelled attempt records its result in the wrong-password counter, drops the vault it opened and stays on the unlock screen. A password change builds a new vault with `with_new_password`, saves it, and only then swaps it into the slot under the same generation; if the app locked meanwhile, the swap is refused. Before reading the vault files, an unlock waits for queued saves (`VaultWriter::flush`).
- **Why:** Hard rule 6 must hold whatever the timing, and what the user sees must match what is on disk.
