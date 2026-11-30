#!/usr/bin/env bash
# Builds the shellf installer (decision 182): scripts/build-msi.sh <shellf.exe> <out.msi>
#
# Needs wixl from msitools (Debian/Ubuntu: apt-get install -y wixl). wixl is a build tool
# only; nothing of it ships in the MSI. The version comes from the workspace Cargo.toml.
set -euo pipefail

if [ "$#" -ne 2 ]; then
    echo "usage: $0 <shellf.exe> <out.msi>" >&2
    exit 2
fi
exe="$1"
out="$2"
root="$(cd "$(dirname "$0")/.." && pwd)"

if [ ! -f "$exe" ]; then
    echo "no such file: $exe" >&2
    exit 1
fi
command -v wixl >/dev/null || { echo "wixl not found: apt-get install -y wixl" >&2; exit 1; }

# The first `version = "x.y.z"` in [workspace.package].
version="$(sed -n '/^\[workspace.package\]/,/^\[/s/^version *= *"\([0-9.]*\)".*/\1/p' \
    "$root/Cargo.toml" | head -n 1)"
if ! [[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
    echo "could not read the workspace version from Cargo.toml" >&2
    exit 1
fi

# wixl reads the license files by path; give them .txt names inside the MSI.
wixl --arch x64 \
    -D Version="$version" \
    -D SourceExe="$exe" \
    -D IconFile="$root/crates/app/resources/shellf.ico" \
    -D LicenseMit="$root/LICENSE-MIT" \
    -D LicenseApache="$root/LICENSE-APACHE" \
    -o "$out" \
    "$root/installer/shellf.wxs"

echo "built $out (shellf $version, $(du -h "$out" | cut -f1))"
