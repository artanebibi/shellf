# 043 Integration tests against a real OpenSSH server

- **Context:** The definition of done asks for SSH integration tests against a real OpenSSH server (Docker `linuxserver/openssh-server` or Windows OpenSSH Server). The Linux dev box has no Docker daemon.
- **Decision:** The tests read the server from `SHELLF_TEST_SSH_*` environment variables and skip with a clear message when they are missing; `SHELLF_TEST_SSH_REQUIRED=1` turns a skip into a failure (CI sets it). On the dev box `scripts/ssh-test-server.sh` starts Ubuntu's OpenSSH `sshd` on a high port with a test user; CI runs the same tests in a Linux job.
- **Why:** Same real OpenSSH server either way, no Docker needed, and a missing server can never pass silently in CI.
