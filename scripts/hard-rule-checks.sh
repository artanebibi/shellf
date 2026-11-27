#!/usr/bin/env bash
# Cheap automatic checks for hard rules that compiler lints cannot see. Run from anywhere.
# Each check lists offending lines; any output means failure.
set -euo pipefail
cd "$(dirname "$0")/.."

failed=0
check() {
    local name="$1" hits="$2"
    if [ -n "$hits" ]; then
        echo "FAIL  ${name}"
        printf '%s\n' "$hits" | sed 's/^/      /'
        failed=1
    else
        echo "PASS  ${name}"
    fi
}

# Hard rule 4 / decision 035: GPUI keeps its built-in NullHttpClient, which refuses every request.
check "GPUI HTTP client stays off (hard rule 4)" \
    "$(grep -rnE 'with_http_client|set_http_client' crates --include='*.rs' || true)"

# Hard rule 8: unsafe code only in crates/win (the workspace lint denies it elsewhere;
# this also catches an `allow(unsafe_code)` that would switch the lint off).
check "unsafe only in crates/win (hard rule 8)" \
    "$(grep -rnE 'unsafe[[:space:]]*\{|unsafe[[:space:]]+(fn|impl|extern|trait)|allow\(unsafe_code\)' crates --include='*.rs' | grep -v '^crates/win/' || true)"

# Definition of done: every TODO names an entry in the PROGRESS.md register, e.g. TODO(P-001).
check "TODOs reference the PROGRESS.md register" \
    "$(grep -rnE '\bTODO\b' crates --include='*.rs' | grep -vE 'TODO\(P-[0-9]{3}\)' || true)"
missing=""
for id in $(grep -rhoE 'TODO\(P-[0-9]{3}\)' crates --include='*.rs' | grep -oE 'P-[0-9]{3}' | sort -u); do
    grep -q "| ${id} |" PROGRESS.md || missing+="${id} is not in the PROGRESS.md register"$'\n'
done
check "referenced TODO ids exist in PROGRESS.md" "${missing%$'\n'}"

# Interface stubs from the M0 scaffold must all be gone.
check "no unimplemented!/todo! left" \
    "$(grep -rnE 'unimplemented!|todo!\(' crates --include='*.rs' || true)"

if [ "$failed" -ne 0 ]; then
    echo "RESULT: FAIL"
    exit 1
fi
echo "RESULT: PASS"
