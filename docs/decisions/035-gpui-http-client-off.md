# 035 GPUI's HTTP client stays switched off

- **Context:** GPUI 0.2.2 links an HTTP stack (`gpui_http_client`, `zed-reqwest`) for loading images from URLs. Hard rule 4 forbids unexpected network traffic.
- **Decision:** `Application::new()` installs GPUI's `NullHttpClient`, which refuses every request. shellf never calls `with_http_client` or `set_http_client`; `scripts/hard-rule-checks.sh` (run in CI) fails if either appears.
- **Why:** The linked code then has nothing it can send with. This is cheaper and safer than forking GPUI to remove the dependency.
