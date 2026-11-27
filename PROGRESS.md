# shellf progress

Kept current by the lead agent. Milestones and acceptance criteria come from
`docs/SPEC.md` (Roadmap). Decisions live in `docs/decisions/`.

## Current milestone: M0 Foundation and vault

### Plan

| # | Task | Crate / files | Owner | Status |
| --- | --- | --- | --- | --- |
| M0.1 | Workspace, CLAUDE.md, SPEC.md, decisions, `core` data model, interface contracts for `vault` and `win` | root, `crates/core` | lead | done |
| M0.2 | Vault: Argon2id + calibration, XChaCha20-Poly1305, file format, atomic save with backup, recovery key, strength meter, unlock delay, writer thread | `crates/vault` | vault worker | merged (95 tests); lead fixes in decision 036; security review running |
| M0.3 | Windows wrappers: VirtualLock memory, idle time, lock/disconnect/sleep events, AppData folder, process/GPU metrics, message box | `crates/win` | win worker | merged; tests link for Windows, run only on Windows CI |
| M0.4 | App: window with the empty six-region layout, first-run setup, unlock screen, recovery-key unlock, wrong-password delay, auto-lock, lock now, Settings (auto-lock, diagnostics, About) | `crates/app` | app worker | in progress |
| M0.5 | CI on `windows-latest` (fmt, clippy, build, test, deny), `deny.toml`, toolchain pin, dev scripts, README | `.github/`, `deny.toml`, `scripts/` | CI worker | merged; lead added `scripts/hard-rule-checks.sh` |
| M0.6 | Integration, fresh-context review, vault security review, tester run, owner test list | all | lead, reviewers, tester | pending |

Parallel: M0.2, M0.3, M0.4 and M0.5 run at the same time (spec Roadmap). The app codes
against the `vault` and `win` contracts written in M0.1.

### Acceptance criteria (Roadmap "Done when")

- [ ] Fresh install → set password → confirm recovery key → restart → unlock works
- [ ] The recovery key unlocks too
- [ ] The wrong-password delay works
- [ ] A test proves `vault.bin` contains no readable host or user strings
- [ ] Cold start < 300 ms (measured on the owner's PC)
- [ ] GPU memory measured and recorded (owner's PC; see Measurements)
- [ ] Workspace, `CLAUDE.md`, `PROGRESS.md`, `deny.toml`, CI on `windows-latest` (build, clippy, fmt, test, deny)
- [ ] GPUI window with the empty layout
- [ ] Vault crate complete (F9 storage)
- [ ] First-run setup, unlock screen, auto-lock, lock now

### Definition of done

- [ ] `cargo build --release` with zero warnings (Windows)
- [ ] `cargo clippy --all-targets -- -D warnings` and `cargo fmt --check`
- [ ] `cargo test` (Linux: logic crates; Windows CI: everything)
- [ ] `cargo deny check`
- [ ] No `TODO` without an entry in the register below

## TODO register

Every `TODO` in the code names an entry here, for example `// TODO(P-001): ...`.

| ID | What | Where | Planned for |
| --- | --- | --- | --- |
| P-001 | "Export unencrypted": toml's serializer keeps unwiped copies of the plaintext in freed memory; serialize into a zeroizing buffer when the export UI is built | `crates/vault/src/vault.rs` (`export_plaintext`) | M6 |
| P-002 | Durable rename on Windows (`MoveFileExW` with `MOVEFILE_WRITE_THROUGH`, through `shellf-win`), so a save survives a power cut right after the rename | `crates/vault/src/store.rs` | M6 |
| P-004 | If Modern Standby laptops send no suspend event, also lock on the console display turning off (`GUID_CONSOLE_DISPLAY_STATE`); decide after the owner's sleep test | `crates/win/src/events.rs` | M1 |
| P-003 | Help text: page-locked memory does not cover hibernation files or crash dumps (the app locks before sleep); recommend BitLocker | help / docs | M6 |

## Measurements

Performance targets from the spec. "Owner" means measured on the owner's weakest laptop.

| Metric | Target | Measured | Notes |
| --- | --- | --- | --- |
| Cold start to unlock screen | < 300 ms | not yet | Owner; shown in Settings → Diagnostics |
| Unlock (Argon2id + decrypt) | about 1 s, never over 2 s | not yet | Owner |
| Idle memory, unlocked, no sessions | < 80 MB | not yet | Owner; Settings → Diagnostics |
| GPU memory, 30 open tabs | < 150 MB | not yet | Owner; placeholder tabs until M1 |

## Later milestones

- [ ] M1 First SSH session
- [ ] M2 Sessions and themes
- [ ] M3 Power layout and highlighting
- [ ] M4 Files and network
- [ ] M5 Map and status
- [ ] M6 v1.0 release

## Open questions for the owner

- [x] App name: **shellf** (27 Nov 2026).
- [ ] Licence: open source (MIT/Apache-2.0) or closed?
- [ ] Code signing certificate before v1.0, or accept the SmartScreen warning?
- [ ] Windows Hello unlock after v1.0?
- [ ] Which of our own features come first after v1.0?
