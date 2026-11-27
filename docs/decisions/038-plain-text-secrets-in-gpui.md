# 038 Secrets shown as plain text pass through GPUI's own copies

- **Context:** Milestone review (M0, F15): the recovery words on screen, the recovery-key and confirmation fields, and a password with "Show password" on become GPUI `SharedString`s and line-layout cache entries, which GPUI frees without wiping. Hard rule 7 asks for `zeroize`.
- **Decision:** Accepted as a known limit. shellf keeps its own copies in zeroizing buffers, shows plain text only where the user needs to read it, masks password fields by default (the input method sees only bullets), and leaves screens holding secrets as soon as they are done. GPUI's per-frame layout cache drops the copies within a frame or two.
- **Why:** GPUI 0.2.2 has no API to render text without copying it; forking its text system for this is out of proportion. Malware reading process memory while unlocked is outside the threat model (spec Security).
