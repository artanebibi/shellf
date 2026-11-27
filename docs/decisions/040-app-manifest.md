# 040 shellf embeds its own Windows manifest

- **Context:** The manifest tells Windows how to run the app: without per-monitor DPI awareness, text is blurry on scaled displays (most laptops). GPUI's `windows-manifest` feature compiles its manifest inside the library crate, where it is not reliably linked into the final exe, and not at all in builds made on Linux.
- **Decision:** `crates/app/build.rs` embeds `crates/app/resources/shellf.manifest` (PerMonitorV2 DPI awareness, Windows 10/11, `asInvoker`, Common Controls 6) with `embed-resource` (MIT): `rc.exe` on Windows, `llvm-rc` when cross-compiling. GPUI's `windows-manifest` feature is off, so there is exactly one manifest.
- **Why:** The app owns its identity on Windows (the icon and version info join this resource file in M6).
