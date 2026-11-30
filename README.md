# shellf

A native Windows SSH client written in Rust with the GPUI framework: the SSH part of
MobaXterm with a clearer UI and no session limits, plus an encrypted vault behind a master
password, easy themes, keyword highlighting, a local machine map and live status checks.

- Full spec: [`docs/SPEC.md`](docs/SPEC.md)
- Agent brief: [`CLAUDE.md`](CLAUDE.md)
- Progress and open items: [`PROGRESS.md`](PROGRESS.md)
- Decisions: [`docs/decisions/`](docs/decisions/)

Windows 10 (1903+) and Windows 11, 64-bit only.

## Try it

`shellf.exe` is a single file: nothing else to install. Put it in a folder and
double-click it, or use the installer `shellf-x64.msi` (CI artifact
`shellf-windows-x64-msi`): it installs for your Windows account only, with no admin prompt,
into `%LOCALAPPDATA%\Programs\shellf` with a Start-menu entry; uninstalling (Settings →
Apps) never touches your vault in `%APPDATA%\shellf`. Builds are not code-signed yet, so
Windows SmartScreen may say "Windows protected your PC": click **More info**, then
**Run anyway**.

Accessibility: shellf works with the keyboard alone and follows Windows high-contrast mode,
but screen readers cannot read it yet (its UI framework, GPUI, has no accessibility support;
decision 183).

Where to get it: from GitHub Actions (each run's **Artifacts**, `shellf-windows-x64`), or a
test build made on the Linux dev box (`scripts/build-windows-exe-on-linux.sh`, decision 039).

## Building and checks

### What you need on Windows

- **Rust**, installed with [rustup](https://rustup.rs) (the official Rust installer). The
  exact Rust version is pinned in `rust-toolchain.toml`; rustup downloads it by itself the
  first time you build.
- **Visual Studio 2022 Build Tools** (free, from Microsoft) with the **"Desktop development
  with C++"** workload and a **Windows 10 or 11 SDK** ticked. This gives Rust the linker (the
  tool that turns compiled code into an `.exe`) and `fxc.exe`, the shader compiler GPUI uses
  for the graphics code that runs on the GPU.

### Build

The easy way, in PowerShell from the repository folder:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\build-release.ps1
```

The script checks the prerequisites, finds `fxc.exe`, builds, and prints where the exe is.
By hand, the same thing is:

```powershell
$env:GPUI_FXC_PATH = "C:\Program Files (x86)\Windows Kits\10\bin\<version>\x64\fxc.exe"
cargo build --release -p shellf-app
```

The program lands in `target\release\shellf.exe`. It is a single file; copy it anywhere.

**Portable mode:** create a folder named `data` next to `shellf.exe`, and shellf keeps all
its files there instead of in `%APPDATA%\shellf\` (decision 012). Handy for a USB stick.

### Download a build from CI

Every push is built on GitHub's Windows machines. Open the repository's **Actions** tab,
click the latest successful run, and download **shellf-windows-x64** from the **Artifacts**
section at the bottom (it is a zip holding `shellf.exe`; kept for 14 days).

CI runs `cargo fmt --check`, `cargo clippy -D warnings`, a release build with zero warnings,
`cargo test`, and `cargo deny check` (licences, advisories, banned crates, sources).

### Developing on Linux

The logic crates (`core`, `vault`) build and test natively on Linux; the app and
`shellf-win` are checked for Windows with [cargo-xwin](https://github.com/rust-cross/cargo-xwin),
which downloads Microsoft's Windows SDK libraries so Rust can cross-compile. Install it and
cargo-deny with `cargo install cargo-xwin cargo-deny`, then run the full suite:

```bash
scripts/check-linux.sh
```

It runs fmt, native clippy and tests, Windows clippy and a Windows test build through
cargo-xwin, and cargo-deny, and prints a PASS/FAIL summary. `CARGO_TARGET_DIR` is respected.

A plain `cargo xwin build` exe made on Linux cannot be shipped: GPUI precompiles its
shaders only on Windows, and a debug exe reads shader source from a path on the build
machine (decision 003). For a ready-to-run **test** exe, use
`scripts/build-windows-exe-on-linux.sh`: it builds against a patched copy of GPUI that
compiles the shaders at start-up with Windows' own `d3dcompiler_47.dll` (decision 039) and
writes `dist/shellf-<version>-<commit>-test.exe`. Official builds come from CI or a
Windows PC.

## Licence

shellf is open source, under the MIT licence or the Apache Licence 2.0, at your choice
(`LICENSE-MIT`, `LICENSE-APACHE`, decision 060). Bundled third-party parts keep their own
licences and are credited on the About screen: the Cascadia Mono font (SIL Open Font
License) and the EFF word list used for recovery keys (CC BY 4.0).
