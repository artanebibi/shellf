# 026 The app's pure helpers build and test on any OS

- **Context:** The app crate is Windows-only (decision 004), but its pure logic (text editing, log file names, countdown text, the vault slot, stress grid) deserves unit tests that also run on the Linux dev box.
- **Decision:** These helpers live in `crates/app/src/logic/` with no GPUI or Windows calls and compile on every OS; everything else in the crate is `#[cfg(windows)]`. Off Windows they exist only for `cargo test`.
- **Why:** Tests run natively and on Windows CI, with no feature code for other systems.
