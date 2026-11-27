#!/usr/bin/env bash
# Builds a ready-to-run test `shellf.exe` for Windows on a Linux dev box (decision 039).
#
# GPUI's own Windows build precompiles its shaders with fxc.exe, which only runs on
# Windows. This script builds against a patched copy of GPUI 0.2.2 that embeds the shader
# source and compiles it when the app starts, with the d3dcompiler_47.dll that ships with
# Windows 10 and 11 (scripts/cross/patch_gpui.py). Everything else is the normal release
# build. Official builds still come from CI on windows-latest with the unpatched GPUI.
#
# Needs: cargo-xwin (cross-compiling for MSVC), llvm-rc (the manifest), python3, git.
# Builds the committed HEAD (uncommitted changes are not included), in a scratch copy, so
# this checkout and its Cargo.lock are never touched.
# Output: dist/shellf-<version>-<commit>-test.exe
set -euo pipefail
cd "$(dirname "$0")/.."
ROOT="$(pwd)"
TARGET=x86_64-pc-windows-msvc
WORK="${SHELLF_CROSS_DIR:-$ROOT/target/cross}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$WORK/target}"

for tool in cargo-xwin llvm-rc python3 git; do
    command -v "$tool" >/dev/null || { echo "missing tool: $tool" >&2; exit 1; }
done

echo "==> Locating GPUI 0.2.2"
cargo fetch --target "$TARGET" >/dev/null
GPUI_MANIFEST="$(cargo metadata --format-version 1 --filter-platform "$TARGET" |
    python3 -c 'import json, sys; m = json.load(sys.stdin); print(next(p["manifest_path"] for p in m["packages"] if p["name"] == "gpui"))')"
GPUI_SRC="$(dirname "$GPUI_MANIFEST")"

echo "==> Patching a copy of GPUI for run-time shader compilation"
mkdir -p "$WORK"
python3 scripts/cross/patch_gpui.py "$GPUI_SRC" "$WORK/gpui-0.2.2"

echo "==> Copying the committed sources"
SRC="$WORK/src"
rm -rf "$SRC"
mkdir -p "$SRC"
git archive HEAD | tar -x -C "$SRC"
COMMIT="$(git rev-parse --short HEAD)"
VERSION="$(cargo metadata --format-version 1 --no-deps | python3 -c 'import json, sys; print(next(p["version"] for p in json.load(sys.stdin)["packages"] if p["name"] == "shellf-app"))')"

echo "==> Building the release exe (the first build takes a while)"
(cd "$SRC" && cargo xwin build --release --target "$TARGET" -p shellf-app \
    --config "patch.crates-io.gpui.path=\"$WORK/gpui-0.2.2\"")

mkdir -p "$ROOT/dist"
OUT="$ROOT/dist/shellf-$VERSION-$COMMIT-test.exe"
cp "$CARGO_TARGET_DIR/$TARGET/release/shellf.exe" "$OUT"
echo "==> Done: $OUT ($(du -h "$OUT" | cut -f1))"
