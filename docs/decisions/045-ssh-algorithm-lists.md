# 045 SSH algorithm lists: strict by default, wider with "allow legacy"

- **Context:** Spec "Security" and decision 042 ask for modern algorithms only, with old ones behind the per-session "allow legacy" switch; russh's own defaults also offer finite-field DH groups and `ssh-rsa`.
- **Decision:** All lists live in `crates/ssh/src/algorithms.rs`. Default: key exchange `mlkem768x25519-sha256` and curve25519 only; ChaCha20-Poly1305, AES-GCM, AES-CTR with SHA-2 HMACs (encrypt-then-MAC first); host keys Ed25519, ECDSA, `rsa-sha2-512/256`; no compression. "Allow legacy" appends NIST ECDH, DH groups (SHA-2, then SHA-1), CBC ciphers, `hmac-sha1` and `ssh-rsa`, after the modern ones.
- **Why:** Every OpenSSH since 6.5 (2014) has curve25519, so the strict list costs nothing for real servers, while old appliances still connect through the visible legacy switch; one module with unit tests makes the policy easy to review.
