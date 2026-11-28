#!/usr/bin/env bash
# Downloads the Natural Earth country borders (public domain) for `xtask borders`.
# Dev-time only: the app never downloads anything (hard rule 4). See assets/geo/SOURCES.md.
#
#   scripts/fetch-map-data.sh /some/empty/dir
#   cargo run -p xtask --release -- borders /some/empty/dir
set -euo pipefail
if [ $# -ne 1 ]; then
    echo "usage: $0 <dir>" >&2
    exit 2
fi
dir="$1"
mkdir -p "$dir"
name="ne_50m_admin_0_countries"
echo "downloading ${name}.zip"
curl --fail --silent --show-error --location -o "$dir/${name}.zip" \
    "https://naciscdn.org/naturalearth/50m/cultural/${name}.zip"
unzip -o -q "$dir/${name}.zip" -d "$dir"
rm "$dir/${name}.zip"
echo "done: $(ls "$dir" | tr '\n' ' ')"
