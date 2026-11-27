# 041 shellf.exe carries its own C runtime

- **Context:** By default a Rust program for Windows needs Microsoft's Visual C++ runtime (`vcruntime140.dll`), which a fresh Windows install may not have. The owner expects to download `shellf.exe` and run it.
- **Decision:** All Windows builds link the C runtime statically (`-C target-feature=+crt-static` in `.cargo/config.toml`, repeated in CI where `RUSTFLAGS` is set). The Universal C runtime and `d3dcompiler_47.dll` are part of Windows 10/11 already.
- **Why:** A single exe that runs on any Windows 10/11 PC with nothing else to install; it costs a few hundred KB of file size.
