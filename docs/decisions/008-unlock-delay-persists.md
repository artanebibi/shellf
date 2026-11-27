# 008 The wrong-password delay survives restarts

- **Context:** Spec: after 5 wrong passwords the wait grows 2 s, 4 s, 8 s, up to 60 s.
- **Decision:** Attempt 5 starts a 2 s wait, then 4, 8, 16, 32 and 60 s for every later one. Wrong recovery keys count too. The counter is saved in `unlock-guard.toml` (no machine data) and capped at 60 s even if the clock moves.
- **Why:** Otherwise closing and reopening the app would reset the delay.
