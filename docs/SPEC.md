# Rust SSH Client (MobaXterm-style): Design Spec

Nov 27, 2026 · @Artan

## Brief for the Claude Code agent

Paste this section into the repository as `CLAUDE.md` and the whole document as `docs/SPEC.md`. Everything in this section is written to the agent. It assumes Claude Opus 5.5 at max effort, working as a lead agent with subagents.

> You are the lead engineer on a Windows-only, native SSH client written in Rust with the GPUI framework. Version 1 recreates the SSH part of MobaXterm with a clearer UI and adds the owner's features: an encrypted vault with a master password, easy themes, keyword highlighting, a local machine map and live status checks. `docs/SPEC.md` is the full spec. Its **Decisions** table is final; where the spec is silent, decide, record it, and keep going.

### Hard rules (never break these)

1. **Windows only.** Windows 10 version 1903+ and Windows 11, x64, target `x86_64-pc-windows-msvc`. Write no macOS or Linux code paths.
2. **Rust only.** No Electron, Tauri, web views or JavaScript. Windows APIs go through the `windows` crate.
3. **GPUI pinned.** Pin an exact version (`gpui = "=x.y.z"`). GPUI is pre-1.0 and thinly documented: before using any GPUI API, confirm it exists in the pinned version by reading its source in the cargo registry or on docs.rs, or the Zed repository at the matching commit. Never guess an API.
4. **No unexpected network traffic.** The only connections allowed are SSH sessions and tunnels the user starts, and status checks the user turns on. No telemetry, update checks, map tiles, geocoding services, web fonts or crash uploads. All map and city data ships inside the app.
5. **Nothing about the user's machines touches disk unencrypted.** That covers hostnames, IPs, usernames, passwords, private keys, locations, known hosts, macros and session logs. Only settings with no machine data (window size, chosen theme name) may be stored as plain files.
6. **Lock screen first.** The app shows nothing but the unlock screen until the master password is entered.
7. **Secrets hygiene.** Never log a secret. Give secret-holding types a redacting `Debug` impl. Use `zeroize` for passwords and keys in memory.
8. **`unsafe` only in the Windows API wrapper module,** each block with a `// SAFETY:` comment.
9. **Licences.** Dependencies and bundled data must be MIT, Apache-2.0, BSD, ISC, Zlib, MPL-2.0, Unicode, CC0 or public domain. CC BY data is allowed with credit on the About screen, and fonts may use the SIL Open Font License. No GPL code or data: for example, do not copy grc's highlight config files. Enforce with `cargo deny`.

### How to work with subagents

- **Lead (you):** read the whole spec, plan each milestone as tasks with clear crate boundaries and interfaces, start workers in parallel for independent crates, integrate their results, and keep `PROGRESS.md` current.
- **Workers:** one crate or one feature each. Give each worker the relevant spec section, the interfaces it must implement or call, and the hard rules. Logic crates (vault, ssh, term, highlight, map data, status) are built test-first. Each worker reports back: files changed, tests added, anything left open.
- **Reviewer:** a fresh subagent that did not write the code. It checks each milestone's diff against the spec's acceptance criteria and the hard rules. For `vault` and `ssh`, run an extra security review with the same fresh-context rule.
- **Tester:** builds, runs every check, and reports failures with exact output.
- Work that can run in parallel is listed per milestone in the Roadmap.

### Definition of done (every task)

- `cargo build --release` passes with zero warnings.
- `cargo clippy --all-targets -- -D warnings` and `cargo fmt --check` pass.
- `cargo test` passes; new logic has unit tests; SSH code has integration tests against a real OpenSSH server (Docker `linuxserver/openssh-server` or Windows OpenSSH Server).
- `cargo deny check` passes.
- The milestone's acceptance criteria are ticked in `PROGRESS.md`.
- No `TODO` without a matching entry in `PROGRESS.md`.

### Environment

If you run on Linux rather than Windows, build and test the non-UI crates natively, and check the Windows build with `cargo check --target x86_64-pc-windows-msvc` (use `cargo-xwin` if needed). UI behaviour can only be verified on real Windows: end each milestone with a short numbered manual test list for the owner.

### When to stop and ask the owner

Ask only about: the app name, the licence, anything that weakens the security model, a dependency that would need network access at runtime, or dropping a v1 feature. Everything else: decide, write a five-line note in `docs/decisions/NNN-title.md` (context, decision, why), and continue.

### Reporting

The owner wants everything clear and understandable. At the end of each milestone, report in plain language: what works now, how to try it (steps), what is next, and any open questions. No jargon without a one-line explanation.

## Decisions

The owner made these decisions on 27 Nov 2026. They override anything else in this spec.

| Topic | Decision |
| --- | --- |
| Platform | Windows only (10 1903+ and 11, x64). macOS and Linux maybe later, not planned. |
| UI framework | GPUI, the Rust UI framework from the Zed editor team. Never Electron, Tauri or a web view. |
| v1 scope | The SSH part of MobaXterm plus the owner's features below. No Ansible, X11, RDP or VNC. |
| Security | Everything about machines is encrypted at rest. A master password is required at every app start. |
| Machine map | Drawn locally from data bundled in the app. No public API, no internet. |
| Location | Country is required, city is optional. |
| Status | Each machine is checked (ping and SSH port) and its status shows in the sidebar and on the map. |
| Keyword highlighting | A large built-in set of well-known rules, plus rules the user defines. |
| Themes | Easy: built-in themes, import of common formats, live preview, per-folder override. |
| UX | Clear and understandable beats an exact MobaXterm copy. |
| App name | `shellf` (picked by the owner on 27 Nov 2026; replaces the working name `mobassh`). Keep it in one constant. |

## Overview and goals

A native Windows SSH client written in Rust, with the workflow of MobaXterm's SSH sessions, our own UI and no session limits. Version 1 copies the SSH part of MobaXterm and adds five features of our own: an encrypted vault behind a master password, easy themes, keyword highlighting, a local map of your machines, and live status checks.

Why build it:

- MobaXterm Home Edition caps you at 12 saved sessions, 2 SSH tunnels and 4 macros. Removing the caps costs $69 per user for Pro.
- The UI is dated, cluttered and hard to customize, and it has no way to see where your machines are or whether they are up.

Design principles:

1. **Secure first.** Every detail about your machines is encrypted on disk, and the app opens only with your master password.
2. **Clear and understandable.** Plain words, sensible defaults, advanced options tucked away. When clarity and an exact MobaXterm copy conflict, clarity wins.
3. **Fast.** Pure Rust and GPU drawing through DirectX 11, with no web view, no Electron and no JavaScript runtime.
4. **No artificial limits.** Unlimited sessions, tunnels, macros, tabs and highlight rules.
5. **Local only.** No account, no cloud, no telemetry. The only network traffic is to your own machines.
6. **Windows only.** Windows 10 (1903+) and Windows 11, 64-bit. Other systems are not planned for now.

## Scope for v1

Version 1 covers what MobaXterm does for SSH work, plus the owner's features: vault, themes, highlighting, map and status. Everything under "In v1" ships before any further feature starts.

| Area | In v1 | Out of v1 (later or never) |
| --- | --- | --- |
| Platform | Windows 10 (1903+) and 11, x64 | macOS, Linux, ARM64 |
| Security | Encrypted vault, master password at start, auto-lock, recovery key | Windows Hello unlock (later), smart cards |
| Sessions | Saved SSH sessions, folders, quick connect, duplicate, search | RDP, VNC, Telnet, Mosh, serial, FTP sessions |
| Terminal | Full xterm-256color/truecolor terminal, scrollback, copy/paste | Local shell tabs (WSL, PowerShell) |
| Themes | Built-in themes, import, live preview, per-folder override | Theme marketplace |
| Highlighting | Large built-in rule set, user-defined rules, rule editor | Sharing rule packs online |
| Machine map | Offline world map, country (required) and city (optional) per machine | Street-level maps, online map tiles |
| Status | Ping and SSH-port checks, shown in sidebar and on the map | Alerts by email or push, history graphs |
| Layout | Tabs, split view (2 or 4 panes), detach tab to window | Games, screensaver, built-in text editor |
| Multi-host | MultiExec (type into many panes at once) | Ansible integration (dropped) |
| Files | SFTP side panel, upload/download, drag and drop, follow terminal folder | Graphical diff, sync jobs |
| Network | SSH tunnels (local, remote, dynamic SOCKS), jump hosts, HTTP/SOCKS proxy | Built-in servers (TFTP, NFS, HTTP, cron) |
| Automation | Macros (record, replay, run at session start) | Scripting API |
| Graphics | (none) | X11 forwarding |
| Migration | Import from MobaXterm (.mxtsessions), PuTTY and `~/.ssh/config` | Export to other clients |

## Feature spec

Each feature below is a requirement for v1. IDs (F1, F2…) are used in the roadmap.

### F1 Session manager

- Tree of saved sessions in the left sidebar, with nested folders, drag and drop to reorder, and a custom icon and colour per session.
- Live search box that filters by name, host, user or tag.
- Double-click opens the session in a new tab. Right-click offers Open, Open in split, Edit, Duplicate, Delete, Copy host.
- Quick connect bar: type `user@host:port` and press Enter, with an option to save it.
- Open a whole folder at once, as tabs or as tiled panes.
- No limit on sessions, folders or open tabs.

### F2 SSH session settings

The session form shows only the **Basic** fields at first. Everything else sits behind an "Advanced" expander, grouped in the sections below. Every field has a one-line help text and a sensible default, so a new session needs only host, user and country.

| Section | Settings |
| --- | --- |
| Basic (always visible) | Name, host or IP, port (default 22), username, auth method, folder, **country (required)**, **city (optional)**, tags |
| Auth | Password, private key (stored inside the vault or as a file path), SSH agent (Windows OpenSSH agent, Pageant), keyboard-interactive for 2FA prompts |
| Connection | Jump hosts (one or more, like `ProxyJump`), HTTP/SOCKS4/SOCKS5 proxy, connect timeout, keepalive, compression |
| On login | Command to run, stay open after it ends, remote environment variables, macro to run at start |
| Files | File panel type (SFTP, SCP, off), follow terminal folder |
| Look | Theme (or inherit from folder), font and size, cursor style, scrollback lines, highlight rule sets (F12) |
| Status | Status checks on/off, interval, method (F14) |
| Keys | Backspace sends ^H or ^?, right-click pastes, auto-reconnect |

### F3 Terminal

- xterm-256color and 24-bit truecolor, Unicode, wide characters and emoji.
- Mouse support for apps like htop, vim and tmux; bracketed paste; alternate screen.
- Scrollback (default 10,000 lines, configurable), search in scrollback with highlights.
- Select to copy (optional), Ctrl+Shift+C / Ctrl+Shift+V, right-click paste (optional), paste confirmation for multi-line text.
- Clickable URLs; zoom with Ctrl+scroll.
- Terminal resize sends the new size to the server immediately.

### F4 Tabs and split view

- Tabs with status dot (connecting, connected, disconnected), rename, reorder, close-others.
- Split current tab horizontally or vertically; preset layouts: 2 side by side, 2 stacked, 4 tiles.
- Detach a tab into its own window and drag it back.
- Disconnected tab shows "R to reconnect" instead of closing.

### F5 MultiExec

- Toggle in the toolbar. While on, keystrokes go to every selected pane or tab.
- Each pane has a checkbox to include or exclude it; a coloured border shows which panes receive input.

### F6 SFTP side panel

- Opens automatically next to the session's terminal (setting: SFTP, SCP or off).
- Browse, upload, download, rename, delete, new folder, change permissions.
- Drag and drop files from the OS file manager.
- Follow terminal folder: the panel follows `cd` in the shell.
- Open a remote file in a local editor; save uploads it back.
- Transfer queue with progress, speed and cancel.

### F7 SSH tunnels

- Tunnel manager window: local (-L), remote (-R) and dynamic SOCKS (-D) forwards.
- Each tunnel has a name, uses a saved session to connect, starts and stops with one click, and can auto-start at launch.
- No limit on the number of tunnels.

### F8 Macros

- Record keystrokes in a terminal, save as a named macro, replay into one pane or into all MultiExec panes.
- Edit macros as text with delays (`{wait 500}`) and special keys (`{enter}`).
- Assign a macro to run at session start (F2 Terminal tab).

### F9 Vault and lock screen

- **First run:** the user creates a master password (with a strength meter). The app then shows a recovery key once and asks the user to type back 4 of its words before continuing.
- **Every start:** only the unlock screen shows. Wrong password: a clear message, and a growing delay after 5 failures.
- **Auto-lock:** after a chosen idle time (default 15 minutes), on Windows lock and on sleep. Locking hides every window; open SSH sessions keep running by default (setting: disconnect on lock).
- **Lock now:** toolbar button and Ctrl+Shift+L.
- **Change master password** and **show recovery key again** (needs the current password).
- **Screen-share mode:** one toggle masks IPs, usernames and locations in the sidebar, map, tabs and status bar.
- **Known hosts:** clear prompt on first connect showing the SHA-256 fingerprint; a changed host key blocks the connection with a red warning.
- **Clipboard:** a copied password is wiped from the clipboard after 30 seconds.
- **Backup:** export an encrypted backup file and restore it on another Windows PC with the master password or the recovery key.

### F10 Import

- Import a MobaXterm `.mxtsessions` export, keeping folders.
- Import PuTTY sessions from the Windows registry.
- Import hosts from `~/.ssh/config`.

### F11 Themes

- **Built-in themes** with permissive licences, for example Campbell (Windows Terminal default), Dracula, Solarized Dark and Light, Gruvbox Dark, Nord, Catppuccin Mocha and Latte, Tokyo Night, One Dark, plus a high-contrast theme. The agent checks each theme's licence before bundling it.
- **Picker with live preview:** moving through the list previews the theme on the open terminal; Enter applies it, Esc goes back.
- **Import** by file or drag and drop: Windows Terminal color schemes (JSON), iTerm2 `.itermcolors`, base16 YAML. **Export** to the same formats.
- **Editor:** 16 ANSI colours, foreground, background, cursor and selection, with colour pickers. Warns in plain words when text would be hard to read (contrast below 4.5:1).
- **App and terminal:** the window theme follows the terminal theme by default, or can be set on its own.
- **Per-folder and per-session override,** with an optional coloured tab border. Example: the Production folder gets a red-tinted theme so you always know you are on a production machine.
- Themes hold no machine data, so they are plain files in `%APPDATA%\shellf\themes\`.

### F12 Keyword highlighting

- Rules live in **sets**. Each set can be switched on or off globally, per folder and per session.
- **Built-in sets** (table below) are written by us, following the conventions of well-known tools (MobaXterm's syntax highlighting, grc, common log viewers). No GPL rule files are copied.
- **Own rules:** a plain word or a regular expression, case-sensitive and whole-word switches, text colour, background colour, bold or underline, and where it applies (everywhere, a folder, a session).
- **Rule editor with a test box:** paste sample output and see the highlights instantly. An invalid regex is explained in plain words.
- **Priority:** user rules beat built-in rules; within a list, the first match wins. Drag to reorder.
- **Full-screen apps:** highlighting switches off automatically in vim, htop, less and anything else using the alternate screen. Ctrl+Shift+H toggles it by hand.
- **Performance:** all active rules compile into one matcher; only visible rows are checked, at draw time, and cached until the row changes. A rule that takes over 1 ms per row is switched off with a notice.
- **Import and export** rule sets as files to share them between PCs.

| Built-in set | What it highlights | Default |
| --- | --- | --- |
| Errors (red) | error, failed, failure, fatal, critical, panic, exception, traceback, denied, permission denied, refused, connection refused, no such file or directory, segmentation fault, out of memory, killed, timed out, unreachable | On |
| Warnings (yellow) | warn, warning, deprecated, retrying, degraded, not found | On |
| Success (green) | ok, success, succeeded, passed, done, completed, `[ OK ]`, active (running), enabled | On |
| Log levels | TRACE and DEBUG (dim), INFO (blue), NOTICE, WARN, ERROR, CRIT, ALERT, EMERG | On |
| Network | IPv4 with optional /CIDR, IPv6, MAC addresses, `host:port`, URLs, email addresses | On |
| Identifiers | UUIDs, git and SHA-256 hashes, container IDs | On |
| Time | ISO 8601 timestamps, syslog dates, durations such as 12ms or 3.4s | On |
| HTTP | Methods (GET, POST, …), status codes coloured by class: 2xx green, 3xx cyan, 4xx yellow, 5xx red | On |
| Services | systemd states: active, inactive, failed, activating, loaded | On |
| Danger (red background) | `root@` prompts, `rm -rf`, `DROP TABLE`, `shutdown`, `reboot`, `mkfs` | On |
| Package managers | apt `E:` and `W:` lines, dnf/yum errors, `npm ERR!`, pip errors | On |
| File paths | Unix paths such as `/var/log/syslog` | Off (noisy) |
| Numbers | Plain numbers | Off (noisy) |

### F13 Machine map

- A **Map** view (toolbar button, Ctrl+Shift+G) shows a world map that the app draws itself from data bundled inside it. It never uses the internet or any public API.
- **Bundled data:** country borders from Natural Earth (public domain), simplified to keep the app small; city names and coordinates from GeoNames (CC BY 4.0, credited on the About screen). The agent confirms both licences and keeps all map data under 10 MB.
- **Location fields:** country is a required, searchable list of all countries. City is optional, with autocomplete limited to the chosen country. A city that is not in the list can be typed in and placed by clicking on the map.
- **Placement:** with a city, the pin sits on the city; with only a country, the pin sits on the country's label point and the country is shaded. Machines at the same place group into one bubble with a count; clicking it lists them.
- **Pins** are coloured by status (F14). Hover shows name, IP, user, status and latency. Clicking opens a card with Connect, Open files, Edit and Check now.
- **Inventory list** beside the map: machines grouped by country, then city, with counts. This is the "where are my machines" view.
- **Filters:** folder, tag, status (for example, only offline machines) and search. Zoom with the mouse wheel or + and −, pan by dragging, and "fit all pins".
- Screen-share mode (F9) masks IPs on the map. Must stay at 60 fps with 1,000 pins.

### F14 Status checks

- **Switch on** globally, per folder or per session. Default interval 60 seconds (minimum 10), with a little random spread so checks don't all fire at once.
- **Method:** ICMP ping through the Windows API (no admin rights needed) plus a TCP connect to the SSH port. Both run by default, because many servers block ping.
- **Behind a jump host:** checked through the jump host when that session is open; otherwise shown as "unknown, behind jump host".
- **States:** Online (green, SSH port answers), Ping only (yellow, host answers but SSH port is closed), Offline (red), Checking (grey pulse), Not checked (grey).
- **Shown** as a dot in the sidebar and on tabs, the pin colour on the map, latency in ms, "offline since 14:02", and a summary in the status bar ("42 online · 3 offline").
- **Optional Windows notification** when a machine goes offline or comes back (off by default).
- At most 32 checks run at the same time, never on the UI thread. Checks pause while the app is locked.

## UI layout

One main window with six regions, plus a full-window Map view. Unlike MobaXterm, the file panel sits beside the terminal it belongs to, not in a shared sidebar tab.

Regions, top to bottom and left to right (described in words so the layout survives a Markdown export):

1. **Toolbar:** New, Split, MultiExec, Map, Lock, Settings on the left; the quick connect box on the right.
2. **Sessions sidebar** (left, about 200 px): search box, then the folder tree with a status dot per machine.
3. **Tab bar:** one tab per session, with status dot, and a + button.
4. **Terminal area:** one to four panes per tab. Panes receiving MultiExec input get a highlighted border.
5. **File panel** (right, about 180 px): SFTP listing of the current folder, follows the terminal.
6. **Status bar:** user@host, status and latency, terminal size, transfers, and the "42 online · 3 offline" summary.

[Image in the original document: main window wireframe · 6 regions]

The highlighted border marks panes that receive MultiExec input. The sidebar and SFTP panel can be hidden for a terminal-only view.

**Map view** (F13) replaces the terminal area and file panel: the world map on the left two-thirds, the inventory list (country → city → machines) on the right, and filters above both. Esc or the Map button returns to the terminals.

**Unlock screen** (F9): app name, one password field, an Unlock button, and a "Use recovery key" link. Nothing else is visible.

**Dialogs and windows:** session form (F2), theme picker and editor (F11), highlight rule editor (F12), tunnel manager (F7), macro editor (F8), settings, host-key prompt.

**Default shortcuts.** Every app shortcut uses Ctrl+Shift, so plain Ctrl keys (Ctrl+B for tmux, Ctrl+R, Ctrl+C) always reach the shell. All shortcuts can be changed in Settings.

| Action | Shortcut |
| --- | --- |
| New session form | Ctrl+Shift+N |
| Focus quick connect | Ctrl+Shift+K |
| Split right / split down | Ctrl+Shift+D / Ctrl+Shift+E |
| Toggle MultiExec | Ctrl+Shift+M |
| Map view | Ctrl+Shift+G |
| Lock now | Ctrl+Shift+L |
| Screen-share mode (mask IPs) | Ctrl+Shift+X |
| Toggle keyword highlighting | Ctrl+Shift+H |
| Theme picker | Ctrl+Shift+T |
| Next / previous tab | Ctrl+Tab / Ctrl+Shift+Tab |
| Close tab | Ctrl+Shift+W |
| Copy / paste | Ctrl+Shift+C / Ctrl+Shift+V |
| Search scrollback | Ctrl+Shift+F |
| Toggle sidebar / file panel | Ctrl+Shift+S / Ctrl+Shift+B |
| Reconnect a disconnected tab | R (in the tab) |
| Zoom in / out | Ctrl+= / Ctrl+- |

## Architecture and tech stack

Two groups of threads keep the app fast: GPUI owns the UI thread, and a tokio runtime runs all network and parsing work in the background.

[Image in the original document: architecture · 2 thread groups, data flow per session]

A keystroke goes from the terminal view to the session's SSH task. Server output comes back as bytes, the parser updates the grid, and the UI redraws only the cells that changed.

**Stack**

- **GPUI** (Zed's UI framework, also chosen by Discord for its new desktop client). On Windows it draws the whole window through DirectX 11 and renders text with DirectWrite.
- **alacritty\_terminal** for terminal emulation, the same engine Zed's built-in terminal uses.
- **russh** for the SSH protocol, **russh-sftp** for file transfer, **tokio** as the async runtime.
- **Vault** (in memory after unlock): holds every session, location, key and password. Background tasks get only the fields they need, such as a host and port for a status check.
- **Status checker** (tokio): ICMP through the Windows API plus TCP connects, results sent to the UI as events.
- **Map renderer** (UI thread): country shapes are pre-projected once at startup and drawn as GPU paths; pins and clusters are recomputed only on zoom, pan or status change.
- **Highlighter** (UI thread, at draw time): one compiled matcher applied to visible rows, cached per row.

**Threading rules**

1. The UI thread never does network I/O, disk I/O, encryption or terminal parsing.
2. Each open session is one tokio task that owns its russh connection and channels.
3. UI and background talk through async channels: commands go down (keys, resize, open file, check now), events come up (output ready, connected, disconnected, transfer progress, status changed).
4. The terminal grid sits behind a lock; the parser writes, the terminal view reads, and the view holds the lock only while drawing a frame.
5. Output is batched: the parser wakes the UI at most once per frame, however much data arrives.
6. Vault writes go through one background task that encrypts and writes atomically, so two saves can never race.
7. Locking wipes the vault key and the decrypted session list from memory and pauses status checks. Open SSH connections keep only what they need to stay connected.

## Data model and storage

Everything about your machines lives in one encrypted file, `vault.bin`. Only settings that contain no machine data are plain files. All files sit in `%APPDATA%\shellf\`, or in a `data\` folder next to the .exe in portable mode.

| File | Holds | Encrypted |
| --- | --- | --- |
| `vault.bin` | Folders, sessions, locations, usernames, passwords, private keys, known hosts, tunnels, macros, user highlight rules, status settings | Yes |
| `vault.bin.bak` | The previous vault, kept to recover from a failed write | Yes |
| `settings.toml` | Window size, theme name, shortcuts, auto-lock time | No (no machine data) |
| `themes\*.toml` | Imported and edited themes | No (no machine data) |
| `logs\*.log` | App logs, with hosts and users masked | No |

**Vault file layout:** a small plain header (magic bytes, format version, Argon2id settings, salt, nonce) followed by the encrypted body. The body is the whole data model, serialized with serde and encrypted with XChaCha20-Poly1305 using a random 256-bit data key. That data key is stored twice, wrapped by the master-password key and by the recovery key, so changing the password never re-encrypts the data.

One folder and one session as they look inside the vault after decryption (TOML here for readability; the agent picks the serialization format):

```toml
[[folder]]
id = "f-prod"
name = "Production"
theme = "production-red"          # F11 per-folder override

[[session]]
id = "3c1e9a52-7d41-4b6e-9f0a-2a8e6c1d5b77"
folder = "f-prod"
name = "web-01"
host = "10.0.1.21"
port = 22
user = "deploy"
tags = ["web", "eu"]
location = { country = "DE", city = "Frankfurt am Main", geonames_id = 2925533 }
# city is optional; a custom place stores lat/lon instead of geonames_id
auth = { method = "key", key_id = "k-deploy", use_agent = true }
jump = ["bastion"]
file_panel = "sftp"
follow_cwd = true
status = { enabled = true, interval_secs = 60, method = "ping+tcp" }
highlight_sets = ["errors", "warnings", "network", "danger"]
startup_macro = "tail-logs"

[[key]]
id = "k-deploy"
kind = "ed25519"
private_key = "<stored encrypted inside the vault>"
```

Rules:

- Country is an ISO 3166-1 alpha-2 code and is required; city is optional.
- Every object has a stable UUID, so renames and moves never break references.
- Writes are atomic: write a temp file, flush, rename over `vault.bin`, keeping the previous file as `vault.bin.bak`.
- The vault carries a format version for future migrations.
- The only way to get plain text out is "Export unencrypted", behind a warning dialog that needs the master password.

## Security

Without the master password or the recovery key, nobody can see which machines you have, where they are, or how to log in to them.

**What this protects against:**

- A lost or stolen laptop, or someone copying the disk.
- Other Windows accounts on the same PC.
- Backups and cloud sync of the app folder (OneDrive, roaming profiles): the copied files are encrypted.
- Someone watching your screen, through screen-share mode.

**What it cannot protect against:** malware already running under your Windows account while the vault is unlocked, since it can read the screen, keystrokes and memory. The app says this plainly in its help. For full-disk protection, also turn on BitLocker.

**How it works:**

- **Master password → key:** Argon2id with at least 64 MiB of memory and 3 passes, tuned on first run to take about 1 second on that PC. The settings are stored in the vault header.
- **Encryption:** XChaCha20-Poly1305 with a random 256-bit data key (see Data model). Any change to the file is detected and refused.
- **Recovery key:** 12 random words from a public word list (about 150 bits). Shown once at setup, and again only after entering the master password. If both the password and the recovery key are lost, the data cannot be recovered, and the app says so before setup.
- **No Windows DPAPI or Credential Manager for the main key:** any program running as you can open those without a password, which would defeat the master password. Windows Hello unlock is a possible later option (see Open questions).
- **Brute-force guard:** after 5 wrong passwords the wait grows (2 s, 4 s, 8 s, up to 60 s). The slow Argon2id step also makes guessing a stolen file expensive.
- **Memory:** keys and passwords are held in `zeroize` buffers, wiped after use and on lock. Key pages are pinned with `VirtualLock` so they are not written to the page file.
- **Host keys:** the first connection shows the SHA-256 fingerprint and asks to trust it. A changed key blocks the connection with a red warning; the old key must be removed on purpose.
- **Keys and agent:** Ed25519, ECDSA and RSA (SHA-2 signatures only). Private keys can be imported into the vault so they no longer sit in `~/.ssh`. Agent forwarding is off by default.
- **Algorithms:** modern russh defaults (curve25519, ChaCha20-Poly1305, AES-GCM). Old algorithms only through a per-session "allow legacy" switch with a warning.
- **Logs and clipboard:** logs never contain passwords or keys, and hosts and users are masked. Copied passwords are cleared from the clipboard after 30 seconds.
- **Network:** the app talks only to your own machines (SSH, tunnels, status checks). No telemetry, updates, map tiles or any other outside service.

## Performance targets

These are release blockers, measured on the owner's weakest Windows laptop with integrated graphics. They are our own goals, not benchmarks of other clients.

**Minimum hardware:** Windows 10 (1903+) or 11, 64-bit; any GPU with DirectX 11 support (most PCs from 2012 on) and a current Intel, AMD or NVIDIA driver. The generic "Microsoft Basic Display Adapter" driver is not supported. No dedicated graphics card is needed.

| Metric | Target |
| --- | --- |
| Cold start to unlock screen | < 300 ms |
| Unlock (Argon2id + decrypt) | About 1 s by design, never over 2 s |
| Idle memory, unlocked, no sessions | < 80 MB |
| Memory per extra open SSH tab (10k scrollback) | < 15 MB |
| GPU memory, 30 open tabs (Task Manager, "Dedicated GPU memory") | < 150 MB |
| Keystroke to screen (excluding network) | < 8 ms |
| Frame rate while output scrolls, highlighting on | 60 fps, no dropped input |
| Output throughput | ≥ 100 MB/s parsed without freezing the UI |
| Map with 1,000 machines, zoom and pan | 60 fps |
| Status checks for 500 machines | No visible effect on typing; < 2% CPU on average |
| Open 50 sessions from one folder | All tabs created in < 1 s, connections in parallel |
| Installer size, including map data | < 40 MB |

How we hit them: no web view; parsing and network off the UI thread; redraw only what changed; highlight only visible rows. The GPU budget is an estimate to be measured in M0. Zed's team hit GPU-memory crashes on Windows before fixing them, so the agent tests with 30+ tabs on integrated graphics from the first milestone.

## Project structure

One Cargo workspace with small crates, so the SSH and terminal logic can be tested without any UI.

```text
shellf/
├─ Cargo.toml                 # workspace; gpui pinned with =x.y.z
├─ CLAUDE.md                  # the agent brief from this spec
├─ PROGRESS.md                # milestone checklist, kept by the lead agent
├─ deny.toml                  # cargo-deny licence and advisory rules
├─ docs/
│  ├─ SPEC.md                 # this document
│  └─ decisions/              # one short note per decision (NNN-title.md)
├─ crates/
│  ├─ app/                    # binary: GPUI windows, views, actions, keymap, lock screen
│  │  └─ src/ui/{sidebar, tabs, pane, terminal_view, sftp_panel, map_view,
│  │            session_form, theme_picker, rule_editor, unlock, tunnels}.rs
│  ├─ core/                   # data model: Session, Folder, Location, Tunnel, Macro
│  ├─ vault/                  # Argon2id, XChaCha20-Poly1305, file format, atomic save, recovery key
│  ├─ ssh/                    # russh client: connect, auth, jump hosts, PTY, forwards
│  ├─ sftp/                   # russh-sftp wrapper, transfer queue
│  ├─ term/                   # alacritty_terminal wrapper: grid, scrollback, input encoding
│  ├─ highlight/              # rule model, built-in sets, compiled matcher, row cache
│  ├─ themes/                 # built-ins, importers (Windows Terminal, iTerm2, base16), contrast check
│  ├─ geo/                    # country shapes, cities, projection, clustering (no network)
│  ├─ status/                 # ICMP + TCP checks, scheduler, jump-host checks
│  ├─ win/                    # the ONLY crate with unsafe: ICMP, VirtualLock, notifications
│  └─ import/                 # .mxtsessions, PuTTY registry, ~/.ssh/config parsers
├─ xtask/                     # build-time tool: turns raw map data into compact files
├─ assets/
│  ├─ geo/                    # processed countries + cities (committed), with LICENSE notes
│  ├─ themes/                 # built-in theme files
│  └─ fonts/                  # bundled monospace font (OFL licence is allowed for fonts)
└─ tests/                     # integration tests against a real OpenSSH server
```

Key dependencies:

| Crate | Purpose |
| --- | --- |
| `gpui` (exact pin) | UI framework (Zed's), DirectX 11 rendering on Windows |
| `alacritty_terminal` | Terminal emulation: escape codes, grid, scrollback |
| `russh`, `russh-sftp` | SSH protocol and key handling, SFTP |
| `tokio` | Async runtime for network, status checks, vault writes |
| `argon2`, `chacha20poly1305`, `rand`, `zeroize` | Vault encryption and memory hygiene |
| `serde`, `toml`, `postcard` (or similar) | Settings files and vault serialization |
| `regex`, `aho-corasick` | Keyword highlighting matcher |
| `windows` | ICMP ping, VirtualLock, toast notifications, idle and lock detection |
| `geo` (xtask only) | Simplifying country borders at build time |
| `uuid` | Stable object IDs |

## Roadmap

Seven milestones, in order; security comes first because every later feature stores its data in the vault. Each milestone ends with a build the owner can use, the checks below ticked in `PROGRESS.md`, a fresh-context review, and a short manual test list for the owner. "Parallel" lists the workers the lead agent can run at the same time.

1. **M0 Foundation and vault.** Workspace, `CLAUDE.md`, `PROGRESS.md`, `deny.toml`, CI on `windows-latest` (build, clippy, fmt, test, deny). GPUI window with the empty layout. Vault crate complete (F9 storage). First-run setup, unlock screen, auto-lock, lock now.
   - Parallel: `vault` · `app` skeleton and unlock UI · `win` (VirtualLock, idle and lock detection) · CI and tooling.
   - Done when: fresh install → set password → confirm recovery key → restart → unlock works; recovery key unlocks too; wrong-password delay works; a test proves `vault.bin` contains no readable host or user strings; cold start < 300 ms; GPU memory measured and recorded.
2. **M1 First SSH session.** Password, key, agent and keyboard-interactive auth; PTY; terminal view (F3); resize; host-key prompt with known hosts in the vault.
   - Parallel: `ssh` · `term` · terminal view in `app`.
   - Done when: vim, htop, tmux and mc render correctly; `cat` of a 100 MB file keeps the UI responsive; integration tests pass against a real OpenSSH server.
3. **M2 Sessions and themes.** Sidebar tree, search, quick connect (F1); session form with Basic and Advanced, including country and city (F2); themes (F11).
   - Parallel: sidebar and session form · `themes` and theme picker · `geo` country and city lists via `xtask` (the form needs them).
   - Done when: 200 sessions load instantly and survive restart; a new session needs only host, user and country; a Windows Terminal scheme imports and previews live; per-folder theme works.
4. **M3 Power layout and highlighting.** Split view, detach, MultiExec (F4, F5); keyword highlighting with built-in sets and rule editor (F12).
   - Parallel: layout and MultiExec · `highlight` crate and rule editor.
   - Done when: typing into 16 panes at once has no visible lag; highlighting switches off in vim and htop; throughput target holds with all built-in sets on.
5. **M4 Files and network.** SFTP panel with follow-folder and transfer queue (F6); tunnels (F7); jump hosts and proxies.
   - Parallel: `sftp` · tunnels · jump hosts and proxies.
   - Done when: a 1 GB upload runs while the terminal stays responsive; local, remote and SOCKS tunnels work; a two-hop jump works.
6. **M5 Map and status.** Machine map with inventory list (F13); status checks (F14).
   - Parallel: `geo` and map view · `status` with ICMP in `win`.
   - Done when: the map works with the network adapter disabled; 1,000 pins at 60 fps; 500 machines checked with no typing lag; machines behind a jump host show the right state.
7. **M6 v1.0 release.** Macros (F8); import from MobaXterm, PuTTY and ssh\_config (F10); screen-share mode; encrypted backup and restore; MSI installer; basic accessibility pass; full security review by a fresh agent.
   - Done when: a MobaXterm user imports their sessions and does a full day's SSH work without missing a feature; the security review has no high findings; every performance target is measured and recorded.

After v1.0: Windows Hello unlock, more of our own features, and maybe other operating systems (see Open questions).

## Open questions and risks

- [x] **App name.** Decided on 27 Nov 2026: `shellf`.
- [x] **Licence.** Decided on 28 Nov 2026: open source, MIT OR Apache-2.0 (decision 060).
- [ ] **Code signing.** An unsigned installer triggers Windows SmartScreen warnings. Buy a code-signing certificate before v1.0, or accept the warning?
- [ ] **Windows Hello unlock** after v1.0: faster unlock, but adds a second way in. Wanted?
- [ ] **Own features after v1.0.** Which come first? Ideas: command palette, per-host notes, uptime history on the map, encrypted sync between two PCs.

Risks:

- **GPUI is pre-1.0.** Its API changes between versions and the docs are thin. Mitigation: exact version pin, check every API against the pinned source, keep GPUI code inside `crates/app`. If a needed fix is missing, fork GPUI (Discord also carries its own patches) and record the decision.
- **GPUI on Windows is younger than on macOS.** Zed's team hit GPU-memory crashes there. Mitigation: test on Windows with integrated graphics and 30+ tabs from M0.
- **Forgotten master password means lost data.** Mitigation: recovery key confirmed at setup, encrypted backups, clear warnings.
- **Firewalls block ping.** Mitigation: the SSH-port check runs alongside ping, and "Ping only" and "Offline" are separate states.
- **Map data size and licences.** Mitigation: simplify borders at build time, size budget under 10 MB, licence notes in `assets/geo/`.
- **Terminal correctness** (wide characters, mouse modes, tmux). Mitigation: `alacritty_terminal`, plus vttest in CI.
- **Accessibility.** GPU-drawn UIs get no screen-reader support for free. Mitigation: a basic accessibility pass in M6.

## Sources

- [MobaXterm editions and Home Edition limits (FileHorse)](https://filehorse.com/download-mobaxterm)
- [MobaXterm Home vs Professional (FitGap)](https://us.fitgap.com/products/016680/mobaxterm)
- [Discord rebuilding its desktop app in Rust on GPUI (gHacks)](https://www.ghacks.net/2026/11/06/discord-is-rebuilding-its-desktop-app-in-rust-with-the-new-client-using-290-mb-of-ram/)
- [gpui on docs.rs](https://docs.rs/crate/gpui/latest)

* [Zed on Windows: system requirements and troubleshooting](https://zed.dev/docs/windows.md)
* [Zed blog: Windows progress report (DirectX 11 renderer, GPU memory issues)](https://zed.dev/blog/windows-progress-report)
* [Zed docs change listing DirectX 11 and current-driver requirements](https://git.secluded.site/zed/commit/fc8744068213741b8bf4508919af460b4eb59b66)
