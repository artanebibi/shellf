# 160: Import parsers (spec F10)

- **Context:** F10 imports MobaXterm `.mxtsessions`, PuTTY registry sessions and `~/.ssh/config`; shellf requires a country per session, which no source has.
- **Decision:** `crates/import` holds pure text/data parsers; the registry read is `shellf_win::registry`. Every session gets the placeholder country `ZZ` (ISO "unknown") plus `Missing::Country` (and `Missing::User` when the source has no user) so the UI asks before saving. Jump hosts (MobaXterm gateway, ssh `ProxyJump`, PuTTY proxy type 6) become shared sessions linked by id. ssh config `Match`/`Include` are reported as skipped; non-SSH entries are skipped with a reason.
- **MobaXterm fields** are read by position (host 1, port 2, user 3, login command 7, gateway 8–10, key file 14) from public examples of the format; this is best-effort and must be checked against a real export on the owner's PC. `_ProfileDir_` and `~` are expanded when the UI passes the home folder.
- **Why:** pure parsers test on Linux with hand-written fixtures; the placeholder keeps `Session` unchanged.
