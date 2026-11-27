#!/usr/bin/env bash
# Full check suite for a Linux dev box. Run from the repository root.
# Native steps test the logic crates (decision 004); the xwin steps check and link the
# Windows build (decision 003). Set CARGO_TARGET_DIR to use another target directory.
set -euo pipefail

cd "$(dirname "$0")/.."

WIN_TARGET="x86_64-pc-windows-msvc"
JOBS="${CARGO_BUILD_JOBS:-2}"
results=()
failed=0

step() {
    local name="$1"
    shift
    echo
    echo "==> ${name}"
    if "$@"; then
        results+=("PASS  ${name}")
    else
        results+=("FAIL  ${name}")
        failed=1
    fi
}

step "fmt" cargo fmt --all -- --check
step "clippy (native)" cargo clippy -j "$JOBS" --workspace --all-targets -- -D warnings
step "test (native)" cargo test -j "$JOBS" --workspace
step "clippy (windows, xwin)" cargo xwin clippy -j "$JOBS" --target "$WIN_TARGET" --workspace --all-targets -- -D warnings
step "test build (windows, xwin)" cargo xwin test -j "$JOBS" --target "$WIN_TARGET" --workspace --no-run
step "cargo deny" cargo deny check
step "hard-rule checks" scripts/hard-rule-checks.sh

echo
echo "==> Summary"
printf '%s\n' "${results[@]}"
if [ "$failed" -ne 0 ]; then
    echo "RESULT: FAIL"
    exit 1
fi
echo "RESULT: PASS"
