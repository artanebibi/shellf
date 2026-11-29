# 143: Application icon

- **Context:** decision 064 asks for an icon for `shellf.exe`; GPUI 0.2.2 loads icon resource 1 of the exe for its windows (`platform/windows/platform.rs`, `load_icon`).
- **Decision:** an original design: a rounded square in a blue gradient (the default Campbell accent) with a white prompt chevron and an amber cursor bar. `scripts/make-app-icon.py` (Pillow) draws it at 1024 px and writes `crates/app/resources/shellf.ico` (16, 20, 24, 32, 40, 48, 64, 128, 256 px); `shellf.rc` embeds it as `1 ICON` next to the manifest.
- **Why:** one resource gives Explorer, the taskbar and the title bar the same icon; the generator keeps it reproducible and the artwork is ours (no licence questions).
