<div align="center">

```
███████╗██╗  ██╗███████╗██╗     ██╗     ███████╗
██╔════╝██║  ██║██╔════╝██║     ██║     ██╔════╝
███████╗███████║█████╗  ██║     ██║     █████╗
╚════██║██╔══██║██╔══╝  ██║     ██║     ██╔══╝
███████║██║  ██║███████╗███████╗███████╗██║
╚══════╝╚═╝  ╚═╝╚══════╝╚══════╝╚══════╝╚═╝
         your machines, one window, zero leaks
```

**A native SSH workbench for Windows, written in Rust.**
Terminals, files, tunnels, a world map of your servers, a network playground,
and an AI that can only touch what you allow, all behind one master password.

`v1.1.0` · Windows 10 (1903+) and 11 · x64 · MIT or Apache-2.0

</div>

---

## Why shellf

Most SSH clients either look like 2005 or leave your server list in a plain file anyone can
copy. shellf does neither:

- **Native and fast.** Pure Rust on the GPU-drawn [GPUI](https://www.gpui.rs) framework. No
  Electron, no web views, one `shellf.exe` with nothing to install.
- **Locked by default.** Hosts, users, passwords, keys, known hosts, macros, logs, even where
  your machines sit on the map: all of it lives in one encrypted vault. Until you type the
  master password, the app shows nothing but the unlock screen.
- **Quiet.** No telemetry, no update checks, no map tiles, no web fonts. The only network
  traffic is the connections you start.

## What's inside

### Terminal and sessions
- Tabs, split panes (up to four per tab) and detachable windows; drag tabs to reorder or to
  split. Ctrl+Tab walks through every tab, a middle click closes one.
- **MultiExec**: type once into several panes.
- Saved sessions in folders with colours, icons and per-session themes; quick connect with
  `user@host:port`.
- Jump hosts, SOCKS/HTTP proxies, keys, agent, keyboard-interactive, auto-reconnect.
- Command autocomplete from your history and the server's commands.
- Keyword highlighting (errors in red, IPs, dates and your own rules).
- **Macros**: record keystrokes, edit them, replay them into one pane or all of them.
- Remote monitoring bar under each pane: CPU, memory, disk and network at a glance.
- Import from MobaXterm, OpenSSH `ssh_config` and PuTTY.

### SSH browser
- SFTP file panel that **follows every `cd`** you type, with no shell setup needed: after each
  command shellf asks the server where your terminal is.
- **Live**: files you create, delete or unzip from the terminal appear within seconds.
- Drag files onto folders to move them, drop files from Windows to upload, rename, chmod,
  new file or folder.
- **Double-click a file to edit it in vim** on the server, in its own window.

### Network tab (new in 1.1)
A playground for everything you used to type `telnet`, `nc` or `Test-NetConnection` for:
- **Quick checks**: port check (lists and ranges), ping, name lookup.
- **TCP client** with telnet mode, **TCP server** with many clients (send to one or all,
  echo back), **UDP** socket.
- Payloads as text (with `\r \n \xHH`) or hex, any line ending, send once or repeat on a timer.
- Log as text, hex or binary with millisecond times, byte counters and an optional beep.

### AI access (new in 1.1)
Let [Claude Code](https://code.claude.com) run commands on your machines, on your terms:
- You pick the **machines** it may use and your **allowed commands**, as templates like
  `systemctl status {service}` or `journalctl -u {service} -n {lines:number}`. Claude fills in
  the `{words}` for each run; shellf checks and quotes every value, so it can never add a
  second command.
- **Allowed commands run at once**, and a card in the corner shows exactly what ran.
- **Anything else asks first**: the exact command line in a window, with *Allow once*,
  *Allow and add to my commands* or *Deny*.
- Off after every start and lock; a full audit log in the vault; no network listener (Claude
  Code starts `shellf.exe mcp`, which talks to shellf through a local pipe with a secret key).

### Map and status
- A world map of your machines, placed by city or spread across their country, with names on
  the pins. Map and city data ship inside the app.
- Live status checks (ping and/or port), "Check now", and **Ping all** for a whole country.

### Vault and security
- Argon2id key derivation, ChaCha20-Poly1305 encryption, keys kept out of the page file.
- Recovery key, encrypted backup and restore, auto-lock on idle, Windows lock and sleep.
- Optional unlock with your Windows account (DPAPI) instead of the master password.

### Looks
- Theme picker with live preview, light and dark window themes, a warm built-in pair,
  imported themes, a theme editor.
- Interface size slider, or Ctrl+= / Ctrl+- / Ctrl+0 from anywhere.
- Keyboard-only use and Windows high-contrast mode.

## Quick start

1. Get `shellf.exe` (or `shellf-x64.msi`) from the latest successful run under
   **Actions → Artifacts**.
2. Run it, choose a master password, and write down the recovery key.
3. Press **Ctrl+Shift+N** for a new session, or type `user@host` into the box at the top.

The MSI installs for your account only (no admin prompt) into
`%LOCALAPPDATA%\Programs\shellf`; uninstalling never touches your vault in `%APPDATA%\shellf`.
Builds are not code-signed yet, so SmartScreen may say "Windows protected your PC": click
**More info**, then **Run anyway**.

**Portable mode:** create a folder named `data` next to `shellf.exe` and everything stays in
there. Handy for a USB stick.

## Shortcuts

| Keys | What it does |
| --- | --- |
| Ctrl+Shift+N | New session |
| Ctrl+Shift+K | Quick connect |
| Ctrl+Tab / Ctrl+Shift+Tab | Next / previous tab |
| Ctrl+Shift+W | Close the pane or tab |
| Ctrl+Shift+D / Ctrl+Shift+E | Split right / down |
| Ctrl+Shift+M | MultiExec |
| Ctrl+Shift+S / Ctrl+Shift+B | Sessions panel / SSH browser |
| Ctrl+Shift+G | Machine map |
| Ctrl+Shift+P | Network tab |
| Ctrl+Shift+T | Theme picker |
| Ctrl+Shift+R / Ctrl+Shift+O | Record a macro / macro editor |
| Ctrl+Shift+F | Search the scrollback |
| Ctrl+= / Ctrl+- / Ctrl+0 | Interface size |
| Ctrl+mouse wheel | Terminal font size |
| Ctrl+Shift+L | Lock now |

## Building

### On Windows

You need **Rust** ([rustup](https://rustup.rs); the version is pinned in
`rust-toolchain.toml`) and **Visual Studio 2022 Build Tools** with "Desktop development with
C++" and a Windows 10/11 SDK (for the linker and `fxc.exe`, GPUI's shader compiler). Then:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1
```

The exe lands in `target\release\shellf.exe`.

### On Linux

The logic crates build and test natively; the Windows build is checked with
[cargo-xwin](https://github.com/rust-cross/cargo-xwin):

```bash
cargo install cargo-xwin cargo-deny
scripts/check-linux.sh
```

That runs fmt, clippy and tests on both targets plus cargo-deny and prints a PASS/FAIL
summary. `scripts/build-windows-exe-on-linux.sh` makes a test exe; official builds come from
CI or a Windows PC.

### CI

Every push runs `cargo fmt --check`, `cargo clippy -D warnings`, a release build with zero
warnings, `cargo test`, SSH integration tests against a real OpenSSH server, `cargo deny
check`, and builds the MSI.

## Under the hood

| Crate | Job |
| --- | --- |
| `app` | The GPUI user interface |
| `core` | Data model, settings, paths |
| `vault` | Encryption and the vault file |
| `ssh` | SSH sessions (russh), tunnels |
| `term` | Terminal emulation (alacritty_terminal) |
| `sftp` | File browser and transfers |
| `net` | Network tab: TCP, UDP, port checks |
| `mcp` | AI access: command templates, MCP server, pipe |
| `status` | Status checks |
| `geo` | Offline map and city data |
| `highlight`, `complete`, `import`, `themes` | Highlighting, autocomplete, importers, themes |
| `win` | The only place with Windows API calls |

Design notes live in [`docs/decisions/`](docs/decisions/), progress in
[`PROGRESS.md`](PROGRESS.md), the full spec in [`docs/SPEC.md`](docs/SPEC.md).

## Licence

MIT or Apache-2.0, at your choice (`LICENSE-MIT`, `LICENSE-APACHE`). Bundled parts keep their
own licences and are credited on the About screen: Cascadia Mono (SIL Open Font License),
Lucide icons (ISC), Natural Earth borders (public domain), GeoNames cities (CC BY 4.0) and
the EFF word list for recovery keys (CC BY 4.0).
