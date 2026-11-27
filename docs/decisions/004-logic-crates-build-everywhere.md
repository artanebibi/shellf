# 004 Logic crates compile on any OS (for tests only)

- **Context:** Hard rule 1 says no macOS or Linux code paths, but the brief says to test non-UI crates natively when the agent runs on Linux.
- **Decision:** `core` and `vault` are plain Rust. `shellf-win` compiles to nothing off Windows. Off Windows, the vault keeps keys in a zeroizing heap buffer (not page-locked), and the `shellf` binary only prints "Windows only" and exits. No feature code exists for other systems.
- **Why:** Lets the security-critical vault be tested on the Linux dev box while the product stays Windows-only.
