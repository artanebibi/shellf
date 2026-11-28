#!/usr/bin/env bash
# Dev-time only: downloads the GeoNames files that `cargo run -p xtask -- geo <dir>` turns into
# assets/geo/. The app itself never downloads anything (hard rule 4).
# Usage: scripts/fetch-geo-data.sh <dir>
set -euo pipefail
if [ $# -ne 1 ]; then
    echo "usage: $0 <dir>" >&2
    exit 2
fi
dir="$1"
mkdir -p "$dir"
base="https://download.geonames.org/export/dump"
# cities15000 (every city with 15,000+ people) fits the 3 MB budget for assets/geo/;
# cities5000 would not (decision 080).
for f in countryInfo.txt admin1CodesASCII.txt cities15000.zip; do
    echo "downloading $f"
    curl --fail --silent --show-error --location -o "$dir/$f" "$base/$f"
done
unzip -o -q "$dir/cities15000.zip" -d "$dir"
rm "$dir/cities15000.zip"
echo "done: $(ls "$dir" | tr '\n' ' ')"
