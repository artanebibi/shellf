# 057 Sessions, prompts and vault edits around locks

- **Context:** Decision 044 keeps sessions running while locked. Prompts can arrive while locked; trusted host keys are saved into the vault; a password change swaps in a new vault only after its save (decision 028).
- **Decision:** While locked, no input reaches a session and every prompt is cancelled at once (its reply is dropped), also ones that arrive later; "Disconnect SSH sessions when shellf locks" closes every session, and its tab says so. R reconnects with the same parameters into the same terminal. Trusted host keys that arrive during a password change wait and are saved after the new vault is in place; removing a known host is refused during the change. Only the active tab's first question is shown; other tabs show a "?".
- **Why:** A locked app must not answer anything for the user, and no save of the old vault may land after the new one.
