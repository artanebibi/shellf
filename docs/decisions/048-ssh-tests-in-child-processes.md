# 048 SSH agent and auto tests run in child processes

- **Context:** The agent and auto integration tests need their own `SSH_AUTH_SOCK` and `HOME`; changing environment variables in a running test is `unsafe` in Rust 2024, and the workspace denies `unsafe`.
- **Decision:** Those tests start `ssh-agent` (or prepare a temporary home) and re-run one `#[ignore]`d `*_child` test in a fresh copy of the test binary with `Command::env`. The test server script also exports `SHELLF_TEST_SSH_KEY_RSA` so an RSA key (SHA-2 signatures) is tested directly and through the agent.
- **Why:** No `unsafe`, no races between parallel tests, and the same real OpenSSH server covers every login path.
