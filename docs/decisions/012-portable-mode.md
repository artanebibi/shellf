# 012 How portable mode switches on

- **Context:** Spec: files live in `%APPDATA%\shellf\`, or in a `data\` folder next to the exe in portable mode.
- **Decision:** Portable mode is on when a folder named `data` exists next to `shellf.exe`.
- **Why:** No settings file can choose the location (it lives in that location), so the folder itself is the switch. To make a portable copy, create the folder.
