# 042 SSH library: russh with the ring backend

- **Context:** The spec names russh. russh 0.65 needs a crypto backend: `aws-lc-rs` (its default) or `ring`; ChaCha20-Poly1305 and AES-GCM come from that backend.
- **Decision:** `russh` 0.65.4 with `default-features = false, features = ["ring", "rsa", "flate2"]`. Only modern algorithms are offered by default (curve25519 and ML-KEM hybrid key exchange, ChaCha20-Poly1305, AES-GCM, SHA-2 HMACs, Ed25519/ECDSA/RSA with SHA-2 signatures); legacy ones only with `ConnectParams::allow_legacy`.
- **Why:** `aws-lc-rs` includes an OpenSSL-licensed part (not allowed by hard rule 9) and a heavy C/CMake build. `ring` is Apache-2.0 AND ISC, passes `cargo deny`, and cross-compiles with cargo-xwin.
