# 001 App name: shellf

- **Context:** The spec used the working name `mobassh` until the owner picked a name.
- **Decision:** The owner named the app **shellf** on 27 Nov 2026. `shellf_core::APP_NAME` holds it; the exe is `shellf.exe`, the data folder `%APPDATA%\shellf\`, crates are `shellf-*`.
- **Why:** Owner decision. One constant keeps user-visible names consistent; crate prefixes are internal.
