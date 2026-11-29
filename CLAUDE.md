# shellf: brief for the Claude Code agent

This is the agent brief from `docs/SPEC.md` (the full spec). Everything in it is written to the agent. It assumes Claude Opus 5.5 working as a lead agent with subagents. Owner instruction (27 Nov 2026): subagents run Claude Opus 5.5 at medium effort or lower.

> You are the lead engineer on a Windows-only, native SSH client written in Rust with the GPUI framework. Version 1 recreates the SSH part of MobaXterm with a clearer UI and adds the owner's features: an encrypted vault with a master password, easy themes, keyword highlighting, a local machine map and live status checks. `docs/SPEC.md` is the full spec. Its **Decisions** table is final; where the spec is silent, decide, record it, and keep going.

## Hard rules (never break these)

1. **Windows only.** Windows 10 version 1903+ and Windows 11, x64, target `x86_64-pc-windows-msvc`. Write no macOS or Linux code paths.
2. **Rust only.** No Electron, Tauri, web views or JavaScript. Windows APIs go through the `windows` crate.
3. **GPUI pinned.** Pin an exact version (`gpui = "=x.y.z"`). GPUI is pre-1.0 and thinly documented: before using any GPUI API, confirm it exists in the pinned version by reading its source in the cargo registry or on docs.rs, or the Zed repository at the matching commit. Never guess an API.
4. **No unexpected network traffic.** The only connections allowed are SSH sessions and tunnels the user starts, and status checks the user turns on. No telemetry, update checks, map tiles, geocoding services, web fonts or crash uploads. All map and city data ships inside the app.
5. **Nothing about the user's machines touches disk unencrypted.** That covers hostnames, IPs, usernames, passwords, private keys, locations, known hosts, macros and session logs. Only settings with no machine data (window size, chosen theme name) may be stored as plain files.
6. **Lock screen first.** The app shows nothing but the unlock screen until the master password is entered.
7. **Secrets hygiene.** Never log a secret. Give secret-holding types a redacting `Debug` impl. Use `zeroize` for passwords and keys in memory.
8. **`unsafe` only in the Windows API wrapper module,** each block with a `// SAFETY:` comment.
9. **Licences.** Dependencies and bundled data must be MIT, Apache-2.0, BSD, ISC, Zlib, MPL-2.0, Unicode, CC0 or public domain. CC BY data is allowed with credit on the About screen, and fonts may use the SIL Open Font License. No GPL code or data: for example, do not copy grc's highlight config files. Enforce with `cargo deny`.

## How to work with subagents

- **Lead (you):** read the whole spec, plan each milestone as tasks with clear crate boundaries and interfaces, start workers in parallel for independent crates, integrate their results, and keep `PROGRESS.md` current.
- **Workers:** one crate or one feature each. Give each worker the relevant spec section, the interfaces it must implement or call, and the hard rules. Logic crates (vault, ssh, term, highlight, map data, status) are built test-first. Each worker reports back: files changed, tests added, anything left open.
- **Reviewer:** a fresh subagent that did not write the code. It checks each milestone's diff against the spec's acceptance criteria and the hard rules. For `vault` and `ssh`, run an extra security review with the same fresh-context rule.
- **Tester:** builds, runs every check, and reports failures with exact output.
- Work that can run in parallel is listed per milestone in the Roadmap.

## Definition of done (every task)

- `cargo build --release` passes with zero warnings.
- `cargo clippy --all-targets -- -D warnings` and `cargo fmt --check` pass.
- `cargo test` passes; new logic has unit tests; SSH code has integration tests against a real OpenSSH server (Docker `linuxserver/openssh-server` or Windows OpenSSH Server).
- `cargo deny check` passes.
- The milestone's acceptance criteria are ticked in `PROGRESS.md`.
- No `TODO` without a matching entry in `PROGRESS.md`.

## Environment

If you run on Linux rather than Windows, build and test the non-UI crates natively, and check the Windows build with `cargo check --target x86_64-pc-windows-msvc` (use `cargo-xwin` if needed). UI behaviour can only be verified on real Windows: end each milestone with a short numbered manual test list for the owner.

## When to stop and ask the owner

Ask only about: the app name, the licence, anything that weakens the security model, a dependency that would need network access at runtime, or dropping a v1 feature. Everything else: decide, write a five-line note in `docs/decisions/NNN-title.md` (context, decision, why), and continue.

## Reporting

The owner wants everything clear and understandable. At the end of each milestone, report in plain language: what works now, how to try it (steps), what is next, and any open questions. No jargon without a one-line explanation.

## Project notes (kept current by the lead agent)

These notes are not part of the spec; they record how this repository works today.

- **Name:** the app is `shellf` (owner, 27 Nov 2026). The name lives in `shellf_core::APP_NAME`; crates are `shellf-*`, the binary is `shellf.exe`, data lives in `%APPDATA%\shellf\` (or `data\` next to the exe, decision 012).
- **Crates:** `crates/core` (data model, `Secret`, settings, paths, quick connect parser), `crates/vault` (encryption and file format), `crates/win` (the only crate with `unsafe`), `crates/ssh` (russh sessions, M1), `crates/term` (alacritty_terminal wrapper, M1), `crates/app` (GPUI UI; Windows-only, a notice stub elsewhere). Later crates from the spec's project structure are added in the milestone that needs them.
- **Zed's `terminal` and `terminal_view` crates are GPL-3.0:** never copy from them. GPUI itself and `alacritty_terminal` are Apache-2.0.
- **GPUI:** pinned `=0.2.2` (decision 002). Source with examples: `~/.cargo/registry/src/index.crates.io-*/gpui-0.2.2/`.
- **On a Linux dev box (decisions 003, 039):** logic crates build and test natively; the Windows build is checked with `cargo xwin check/clippy --target x86_64-pc-windows-msvc` (`scripts/check-linux.sh` runs everything). A ready-to-run test exe comes from `scripts/build-windows-exe-on-linux.sh` (patched GPUI copy that compiles shaders at start-up). Official builds come from CI on `windows-latest` or `cargo build --release` on Windows. Running downloaded Windows tools under Wine is not allowed in the agent environment.
- **Manifest (decision 040):** the app embeds `crates/app/resources/shellf.manifest`; GPUI's `windows-manifest` feature stays off.
- **C runtime (decision 041):** Windows builds link it statically (`.cargo/config.toml`; CI repeats it because it sets `RUSTFLAGS`), so `shellf.exe` needs nothing installed.
- **Code TODOs** must name an entry in the `PROGRESS.md` register, like `// TODO(P-001): ...`.
- **Logging:** never log secrets, hosts or users; log session ids instead. The panic hook logs
  panic messages, so `expect(...)`/`panic!` texts and error `Display` strings must never contain
  secrets or machine data either.
- **Subagents:** the owner asked that subagents run Claude Opus 5.5 at medium effort or lower.
- **Hard rule 6 exception (owner, 29 Nov 2026, decision 144):** an opt-in setting may unlock the
  vault with a DPAPI-protected key for the current Windows account instead of the master password.
- **From M3 on (owner, 28 Nov 2026, to save usage):** agents only for development work, as few as
  possible; no separate reviewer, tester or fix agents. The lead checks the merged diff itself
  and keeps PROGRESS.md and reports short.
