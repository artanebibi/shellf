# 003 What can be built from Linux

- **Context:** GPUI 0.2.2 compiles its Windows shaders with `fxc.exe` only when the build machine is Windows; debug builds read the shader source at run time from an absolute path baked in at compile time.
- **Decision:** On Linux we run `cargo xwin check/clippy --target x86_64-pc-windows-msvc` and test the logic crates natively. Runnable `shellf.exe` builds come from Windows (CI on `windows-latest`, or the owner's PC). We do not patch GPUI for cross-builds.
- **Why:** A Linux-built exe would crash on another PC. Forking GPUI only for convenience is not worth it.
- **Update (decision 039):** ready-to-run *test* builds can now be made on Linux with run-time shader compilation; official builds still come from Windows.
