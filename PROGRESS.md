# shellf progress

Kept current by the lead agent. Milestones and acceptance criteria come from
`docs/SPEC.md` (Roadmap). Decisions live in `docs/decisions/`.

## Current milestone: M6 v1.0 release (built, waiting for the owner's test)

**Part 1 built 29 Nov 2026** (decisions 140–143): left activity bar (Sessions / SSH browser),
SSH browser, remote monitoring bar under every pane, folder icons, app icon, home screen.
Screen-share mode is dropped (owner).

**Part 2, the owner's redesign round, built 29 Nov** (decision 144, `docs/design/m6-owner-feedback.md`;
decisions 150–155, 160–161, 170–173): warm flat design, VS Code-like title bar, interface size,
settings page, resizable panel, seashell icon; command autocomplete; import from MobaXterm,
ssh_config and PuTTY; tab names, colours, drag to reorder and split; Home tab; "open with the
Windows account" (DPAPI). Notes: each command typed in a saved session writes the vault once;
switching the Windows-account option off does not invalidate a copy of the key file taken
earlier, only the next password change does (decision 173); `deny.toml` ignores
RUSTSEC-2026-0620 (curve25519-dalek AVX-512 backend, never enabled here).

**Part 3, the rest, built 30 Nov** (one development agent, decisions 180–183; 577 tests pass
here): macros (record Ctrl+Shift+R, editor Ctrl+Shift+O, replay into a pane or the MultiExec
panes, start macro per session); encrypted backup and restore (Settings → Vault → Backup and
restore, also on the first-run and unlock screens; the old vault and its spare copy are kept
encrypted); "Export unencrypted" behind the master password (P-001); durable vault renames on
Windows (P-002); per-user MSI installer built with wixl (`scripts/build-msi.sh`, CI job `msi`);
keyboard and high-contrast pass, "What shellf protects" note (P-003). Owner tests:
`docs/testing/M6-manual-tests.md`. Open: P-180, P-181; the MSI is unsigned (code-signing question).

**Feedback round, 30 Nov** (decisions 190–191): the title bar moves the window again
(focus tracking no longer covers it); text in dialogs and panels wraps or ends in "…" instead
of running past the box (flex columns can shrink, button rows wrap); "Check now" checks machines
whose status checks are off, once; machines placed only by country are spread over its main
landmass, and map pins show the machine name; Settings gear at the bottom of the activity bar.

**Feedback round 2, 30 Nov** (decisions 192–193): navy logo; collapse/expand all
folders; the SSH browser opens for a new connection or the pane under the pointer; "Ping all"
on a country (right-click on the map or the list); Appearance drop-downs and an interface size
slider, Ctrl+= / Ctrl+- / Ctrl+0 for the interface size (terminal font: Ctrl+wheel); the
light/dark switch keeps the theme family; the tab, pane and sidebar row you type in stand out;
text fixes (Settings header, title bar items, Import
card, Diagnostics).

**Network tab, 2 Dec** (decision 194, new crate `shellf-net`): port check, ping and name
lookup; TCP client (telnet mode), TCP server and UDP tools with text or hex payloads, repeat
timer, text/hex/binary log; Ctrl+Tab cycles every tab, middle click closes a tab.

**1.1.0: AI access, 7 Dec** (decision 195, new crate `shellf-mcp`): Claude Code can run
pre-defined commands on picked machines through `shellf.exe mcp`, with approval, audit log and a
switch that is off after every start and lock. The SSH browser follows every `cd` (asks the
server after each Enter), refreshes when files change, moves files by drag, and opens a
double-clicked file in vim in its own window (decision 196).

Acceptance (Roadmap "Done when"): [ ] a MobaXterm user imports their sessions and does a full
day's SSH work without missing a feature (owner); [ ] the security review has no high findings
(the spec asks for a fresh-agent review; not run yet, the owner asked for no reviewer agents to
save usage: owner's call); [ ] every performance target is measured and recorded (owner's laptop,
see Measurements).

## Built, waiting for the owner's test: M5 Map and status

**Built 28 Nov 2026** by one development agent. 497 tests pass here, including TCP checks
against the real test server. Status checks (`crates/status`, ICMP in `crates/win`, decision 130)
and the machine map (Natural Earth borders, 2.3 MB of map data in total, Miller projection,
decision 131). Open: P-100…P-103. Waiting for the owner's Windows test.

Acceptance (owner tests): [ ] the map works with the network adapter disabled; [ ] 1,000 pins at
60 fps; [ ] 500 machines checked with no typing lag; [ ] machines behind a jump host show the
right state.

## Built, waiting for the owner's test: M4 Files and network

**Built 28 Nov 2026** by one development agent (owner's instruction). 471 tests pass here,
including real-server tests for a two-hop jump, a SOCKS5 proxy, local, remote and SOCKS tunnels
and SFTP with a 32 MB file; a 1 GB upload took 10.7 s with the slowest typed echo at 38 ms.
Decisions 120–123. Open: P-090 (edit a remote file locally), P-091 (SCP panel works like SFTP),
P-092 (folder upload and download). Waiting for the owner's Windows test.

Acceptance (owner tests): [ ] a 1 GB upload runs while the terminal stays responsive;
[ ] local, remote and SOCKS tunnels work; [ ] a two-hop jump works.

## Built, waiting for the owner's test: M3 Power layout and highlighting

**Started and built 28 Nov 2026.** Two development agents, no separate review (owner's
instruction, see CLAUDE.md). 434 tests pass here; waiting for the owner's Windows test.

- M3.1 layout (decisions 100–103): split view (1–4 panes per tab), MultiExec (Ctrl+Shift+M),
  detach a tab into its own window (closed on lock), "Open in split", "Open as tiled panes",
  per-pane zoom (P-009 closed).
- M3.2 highlighting (decisions 110–112): `crates/highlight` with 13 built-in sets, drawn on visible
  rows only (0.62 ms per frame with 60 new rows, all sets on), off in vim/htop, Ctrl+Shift+H,
  Settings → Highlighting editor, per-folder and per-session sets.

Acceptance (owner tests): [ ] typing into 16 panes at once has no visible lag; [ ] highlighting
switches off in vim and htop; [ ] throughput holds with all built-in sets on.

## Built, waiting for the owner's test: M2 Sessions and themes

**Started 28 Nov 2026; built, reviewed and fixed the same day.** Roadmap: sidebar tree, search,
quick connect (F1); session form with Basic and Advanced, including country and city (F2);
themes (F11). Scope: decision 061. Everything checkable on the Linux dev box passes (about 400
tests; CI green on Windows). Waiting for the owner's Windows test
(`docs/testing/M2-manual-tests.md`).

### Plan

| # | Task | Crate / files | Owner | Status |
| --- | --- | --- | --- | --- |
| M2.1 | Contracts: core model (folder theme and tab colour, session icon, colour and Advanced options, `Auth::Auto`, saved key passphrase), settings (appearance, sidebar), `themes` and `geo` skeletons, SSH login options, `Services::read_vault` / `edit_vault`, decisions 061–063 | root, `crates/core`, `crates/app` | lead | done |
| M2.2 | Countries and cities: `xtask geo` turns GeoNames files into compact data in `assets/geo/`; `shellf-geo` search API; licence notes and About credit | `xtask`, `crates/geo`, `assets/geo`, `scripts/` | geo worker | done: 250 countries, 34,251 cities (GeoNames cities15000, 1.7 MB), accent-insensitive offline search, first load 19–35 ms; 16 tests (decision 080) |
| M2.3 | SSH: compression, environment variables, command on login, stay open, time limit for the login phase (P-005, P-008); integration tests | `crates/ssh` | ssh worker | done: zlib on request, env vars, login command with stay open, per-round-trip login time limit (P-005, P-008 closed); 45 unit and 29 real-server tests (decision 065) |
| M2.4 | Themes: built-ins, import and export (Windows Terminal, iTerm2, base16), contrast check, theme files, picker with live preview, editor, window colours follow the terminal theme, per-folder and per-session theme and tab border | `crates/themes`, `assets/themes`, theme UI in `crates/app` | themes worker | done: 13 built-ins (MIT/Apache), Windows Terminal / iTerm2 / base16 / TOML import and export, contrast warnings, window colours from the theme, per-tab look, picker with live preview, editor, drag and drop, tab border; 32 tests (decisions 070–072) |
| M2.5 | Sessions: sidebar tree with nested folders, drag and drop, icons and colours, live search, right-click menus, session form (Basic and Advanced, country and city), saved logins, save from quick connect, open on double-click or Enter, auto-reconnect, per-session terminal options | `crates/app` | sessions worker | done: sidebar tree (nested folders, search, drag and drop, icons and colours, menus), session form (Basic and Advanced, country and city), saved logins (decisions 063, 087), save from quick connect, auto-reconnect (086), 200 test sessions; 81 app tests (decisions 085–087) |
| M2.6 | Integration, fresh combined milestone and security review, check suite, test exe, owner test list | all | lead, reviewer | done: review fixes merged (decision 066; 085 and 086 updated); test exe built |

### Acceptance criteria (Roadmap "Done when")

`[ ]` with a note = code done and tested here; the owner's Windows test (number in
`docs/testing/M2-manual-tests.md`) confirms it.

- [ ] 200 sessions load instantly and survive a restart (tree timing test with 200 and 2,000 sessions; owner test 10)
- [ ] A new session needs only host, user and country (form check in `logic/session_form.rs`; owner test 1)
- [ ] A Windows Terminal scheme imports and previews live (importer tests incl. a full `settings.json`; owner tests 11–12)
- [ ] A per-folder theme works (`resolved_look` tests; owner test 13)

Owner wishes (28 Nov 2026), part of M2:

- [ ] The sidebar works like a file system: folders inside folders (spec F1). (Done; owner tests 6–9.)
- [ ] A saved session can keep its login (password or key passphrase), only inside the encrypted
  vault; opening it logs in straight away with no prompt (decisions 062, 063, 087). (Done; owner
  tests 2–5.)

### Reviews in M2

- **Combined milestone and security review** (fresh agent, 28 Nov 2026): no Critical or High
  findings; no hard-rule breaks. Medium: an edit racing a master password change could save the
  vault with the old password (M1), auto-reconnect could retry failed logins and get an IP
  banned (M2, M3), a reconnected tab kept its old colours (M4), editing a session dropped fields
  the form does not show (M5). All fixed, with Low items 6–14 (decision 066; 085 and 086 updated); item 15 (display
  copies of host and user names are not zeroized; memory only, not disk) is accepted.

Known gaps after M2 (not bugs): the key passphrase prompt has no "Save in the vault" box (the
session form can save it); zoom changes only the global font size (P-009).

## Previous milestone: M1 First SSH session (waiting for the owner's Windows test)

**Started 27 Nov 2026; built, reviewed and fixed 28 Nov 2026.** Everything checkable on the
Linux dev box passes (310 tests, 22 of them against a real OpenSSH server). Waiting for the
owner's Windows test (`docs/testing/M1-manual-tests.md`). The M0 Windows boxes stay open below.

**28 Nov 2026, owner:** first Windows run of M1: sessions connect, vim renders fast, the lock
screen works. Asked for a way to close a tab: an **×** now appears in a tab's top-right corner
on hover (same as Ctrl+Shift+W).

### Plan

| # | Task | Crate / files | Owner | Status |
| --- | --- | --- | --- | --- |
| M1.1 | Plan, decisions 042–044, core additions (terminal settings, disconnect on lock, quick connect parser, known-host date), `ssh` and `term` contracts, workspace wiring | root, `crates/core`, `crates/ssh`, `crates/term` | lead | done |
| M1.2 | SSH sessions: connect, host-key check, password / key / agent (Windows OpenSSH agent, Pageant) / keyboard-interactive / auto auth, PTY, resize, keepalive, legacy switch; integration tests against real OpenSSH; test server script; Linux CI job | `crates/ssh`, `scripts/`, `.github/` | ssh worker | done: 62 tests (25 against real OpenSSH); review fixes merged (decisions 045–048) |
| M1.3 | Terminal: alacritty_terminal wrapper, frames, scrollback, selection, search, URLs, input encoding (keys, mouse, paste, focus), Campbell palette; replay tests with vim/htop/tmux/mc output; throughput test | `crates/term` | term worker | done: 64 tests incl. vim/htop/tmux/mc replays (decisions 050–053) |
| M1.4 | App: tokio runtime, session manager (survives lock), tabs, terminal view, quick connect and connect form, prompts (host key, password, passphrase, 2FA), known hosts in the vault and Settings, terminal settings, copy/paste, zoom, bundled font | `crates/app`, `assets/fonts` | app worker | done: P1 and P2; 63 logic tests; review fixes merged (decisions 055–058) |
| M1.5 | Integration, fresh combined milestone + SSH security review, check suite, test exe, owner test list | all | lead, reviewer | done (no Critical/High findings; M1, L1–L3, L5 fixed; L4, L6 registered) |

### Acceptance criteria (Roadmap "Done when")

- [ ] vim, htop, tmux and mc render correctly (replay tests pass here; owner test 4 on Windows)
- [ ] `cat` of a 100 MB file keeps the UI responsive (parser ~100 MB/s and SSH 68–99 MB/s here, off the UI thread; owner test 10)
- [x] Integration tests pass against a real OpenSSH server (25 tests incl. 22 server logins, `crates/ssh/tests/openssh.rs`; CI job `ssh-integration`)
- [ ] Password, key, agent and keyboard-interactive auth; PTY; terminal view (F3); resize; host-key prompt with known hosts in the vault (all tested here except the Windows agent pipe, Pageant and the UI; owner tests 1–3, 5–9, 11–13)

## Earlier milestone: M0 Foundation and vault (waiting for the owner's Windows test)

**Status:** built, reviewed and fixed. Everything that can be checked on the Linux dev box
passes. A ready-to-run test `shellf.exe` is made on Linux (decisions 039–041: run-time
shader compilation, own manifest, static C runtime). Waiting for the owner's Windows test
(`docs/testing/M0-manual-tests.md`) and the first CI run (needs the GitHub repository).

**27 Nov 2026, owner:** the Linux-made test build (`shellf-0.1.0-7ae4d23-test.exe`, delivered
as a zip because the chat app blocks `.exe` downloads) opens on the owner's Windows PC. First
real run of the GPUI window and the run-time shader compilation (decision 039).

### Plan

| # | Task | Crate / files | Owner | Status |
| --- | --- | --- | --- | --- |
| M0.1 | Workspace, CLAUDE.md, SPEC.md, decisions, `core` data model, interface contracts for `vault` and `win` | root, `crates/core` | lead | done |
| M0.2 | Vault: Argon2id + calibration, XChaCha20-Poly1305, file format, atomic save with backup, recovery key, strength meter, unlock delay, writer thread | `crates/vault` | vault worker | done: 98 tests; security review fixed (decisions 015–017, 036, 037) |
| M0.3 | Windows wrappers: VirtualLock memory, idle time, lock/disconnect/sleep events, AppData folder, process/GPU metrics, message box | `crates/win` | win worker | done; tests build and link for Windows, first run on Windows CI |
| M0.4 | App: window with the empty six-region layout, first-run setup, unlock screen, recovery-key unlock, wrong-password delay, auto-lock, lock now, Settings (auto-lock, change password, show recovery key, diagnostics, About), `--stress-tabs` | `crates/app` | app worker | done: 39 logic tests; milestone review fixed (decisions 025–028) |
| M0.5 | CI on `windows-latest` (fmt, clippy, release build, test, deny, exe artifact), `deny.toml`, toolchain pin, scripts, README | `.github/`, `deny.toml`, `scripts/` | CI worker | done; the workflow has not run yet (no GitHub repository) |
| M0.6 | Integration, fresh-context milestone review, vault security review, tester runs, owner test list | all | lead, reviewers, tester | done: 154 tests pass, every Linux check green |

### Acceptance criteria (Roadmap "Done when")

`[x]` = verified here (Linux dev box, automated). `[ ]` = needs Windows; the number is the
step in `docs/testing/M0-manual-tests.md`.

- [ ] Fresh install → set password → confirm recovery key → restart → unlock works (code done; owner tests 1–6)
- [x] The recovery key unlocks too (vault tests `save_load_unlock_with_password_and_phrase`, `tamper.rs`; the UI flow is owner test 8)
- [x] The wrong-password delay works (guard tests `exact_wait_sequence`, `clock_moved_back_restarts_the_wait`, `missing_timestamp_still_waits`; the countdown UI is owner test 7)
- [x] A test proves `vault.bin` contains no readable host or user strings (`crates/vault/tests/no_plaintext.rs`: `vault.bin` and `.bak`, UTF-8 and UTF-16LE, any case)
- [ ] Cold start < 300 ms (measured by the app and shown in Diagnostics; owner test 10)
- [ ] GPU memory measured and recorded (measured by the app; owner tests 10–11; record below)
- [x] Workspace, `CLAUDE.md`, `PROGRESS.md`, `deny.toml`
- [ ] CI on `windows-latest` green (build, clippy, fmt, test, deny): workflow written; first run needs the GitHub repository
- [ ] GPUI window with the empty layout (compiles and links for Windows; its look is owner test 5)
- [x] Vault crate complete (F9 storage)
- [ ] First-run setup, unlock screen, auto-lock, lock now (code done and reviewed; owner tests 1–9)

### Definition of done

- [ ] `cargo build --release` with zero warnings: Windows only (GPUI compiles its shaders with `fxc.exe`, decision 003); runs in CI
- [x] `cargo clippy --all-targets -- -D warnings` and `cargo fmt --check` (native, and for the Windows target via cargo-xwin)
- [x] `cargo test`: 154 pass natively (app 39, core 17, vault 98). Windows-only tests (`crates/win`, one app test) build and link; they first run in CI
- [x] `cargo deny check` (licences, advisories, bans, sources)
- [x] No `TODO` without an entry in the register below (`scripts/hard-rule-checks.sh`)

### Reviews in M0

- **Vault security review** (fresh agent): no critical findings. F1 (High: an old file plus the old password decrypted later files) was fixed by a new data key on every credential change (decision 037). F2–F9, and the re-check findings N1–N3, are fixed, apart from the items in the register.
- **Milestone review** (fresh agent): no High findings. F1 (Medium: a lock during an unlock attempt was lost) was fixed with an attempt gate (decision 028). F2–F17 are fixed, documented (decision 038) or registered.

## TODO register

Every `TODO` in the code names an entry here, for example `// TODO(P-001): ...`.

| ID | What | Where | Planned for |
| --- | --- | --- | --- |
| P-080 | Highlight sets: import and export as files to share between PCs (spec F12) | `crates/app/src/ui/highlight_editor.rs` | M3 or M6 (decision 112) |
| P-081 | Highlight rules: drag to reorder (Move up / Move down buttons today) | `crates/app/src/ui/highlight_editor.rs` | later (decision 112) |
| P-006 | russh keeps its own unwiped copies of passwords, keyboard-interactive answers and typed input; revisit if russh adds zeroizing buffers | `crates/ssh/src/auth.rs` | later |
| P-007 | OSC 8 hyperlinks: show the real link target on hover before Ctrl+click opens it | `crates/app/src/ui/terminal_view.rs` | M3 (decision 061) |
| P-004 | If Modern Standby laptops send no suspend event, also lock when the console display turns off (`GUID_CONSOLE_DISPLAY_STATE`); decide after the owner's sleep test | `crates/win/src/events.rs` | M1 |
| P-090 | File panel: open a remote file in a local editor and upload it back on save (spec F6) | `crates/app/src/ui/file_panel.rs` | M4 follow-up (decision 123) |
| P-091 | File panel type SCP: transfers over `scp` instead of SFTP (today SCP works like SFTP) | `crates/core/src/model.rs` | later (decision 123) |
| P-092 | File panel: upload and download whole folders (files only today) | `crates/sftp/src/transfer.rs` | M4 follow-up (decision 123) |
| P-100 | Status checks switched on per folder or globally (today per session) | `crates/core/src/model.rs` | M5 follow-up (decision 130) |
| P-101 | Status dot on tabs (today: sidebar, status bar, map) | `crates/app/src/ui/workspace.rs` | M5 follow-up (decision 130) |
| P-102 | Optional Windows notification when a machine goes offline or comes back (spec F14) | `crates/app/src/status.rs` | M5 follow-up (decision 130) |
| P-103 | Session form: place a custom city by clicking on the map (spec F13) | `crates/app/src/ui/map_view.rs` | M5 follow-up (decision 131) |
| P-180 | Terminal right-click menu: "Run macro" submenu (today: title bar, Ctrl+Shift+O editor) | `crates/app/src/ui/terminal_view.rs` | later (decision 180) |
| P-181 | Follow a Windows high-contrast change while shellf runs (today: read at start and on settings changes) | `crates/app/src/appearance.rs` | later (decision 183) |

## Measurements

Performance targets from the spec. "Owner" means measured on the owner's weakest laptop.

| Metric | Target | Measured | Notes |
| --- | --- | --- | --- |
| Cold start to unlock screen | < 300 ms | not yet | Owner; Settings → Diagnostics, also in the log. A Linux-made test exe compiles its shaders at start-up, so its number is an upper bound; the CI build counts |
| Unlock (Argon2id + decrypt) | about 1 s, never over 2 s | 1.1 s per derivation on the Linux dev box (calibrated to 416 MiB, 3 passes) | Calibrated per PC at first run; owner's laptop not yet |
| Idle memory, unlocked, no sessions | < 80 MB | not yet | Owner; Settings → Diagnostics |
| GPU memory, 30 open tabs | < 150 MB | not yet | Owner; `shellf.exe --stress-tabs 30` (real terminal renderer since M1) |
| Output throughput (parser) | ≥ 100 MB/s | 80–100 MB/s on the Linux dev box (release, shared CPU) | Bound by alacritty itself; measure on the owner's laptop |
| SSH throughput (100 MB through a session) | (none) | 68–99 MB/s on the Linux dev box | Same as OpenSSH's own client here |
| City list first load (250 countries, 34,251 cities) | (none) | 19–35 ms on the Linux dev box (release) | Loaded in the background when the session form opens |
| City search in one country | (none) | 9–37 µs on the Linux dev box (release) | Per keystroke |

## Later milestones

- [ ] M1 First SSH session (built, waiting for the owner's test)
- [ ] M2 Sessions and themes (built, waiting for the owner's test)
- [ ] M3 Power layout and highlighting
- [ ] M4 Files and network
- [ ] M5 Map and status
- [ ] M6 v1.0 release

## Open questions for the owner

- [x] App name: **shellf** (27 Nov 2026).
- [x] Licence: open source, MIT OR Apache-2.0 (owner, 28 Nov 2026; decision 060).
- [ ] Code signing certificate before v1.0, or accept the SmartScreen warning?
- [ ] Windows Hello unlock after v1.0?
- [ ] Which of our own features come first after v1.0?
- [x] GitHub: `artanebibi/shellf` (owner, 28 Nov 2026); CI runs there and is green.
- [ ] Decision 037 changes one spec sentence ("changing the password never re-encrypts the data"): every password or recovery-key change now also replaces the data key. OK to keep?
