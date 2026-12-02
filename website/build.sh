#!/usr/bin/env bash
# Assemble the landing page into a deployable folder (default: _site).
# Usage: bash website/build.sh [out-dir]   (run from the repository root)
set -euo pipefail

out="${1:-_site}"
root="$(cd "$(dirname "$0")/.." && pwd)"

rm -rf "$out"
mkdir -p "$out/assets"
cp "$root/website/index.html" "$root/website/styles.css" "$root/website/main.js" "$out/"
cp "$root/assets/icon.png" "$root/docs/images/banner.png" "$out/assets/"
for shot in home liquid-glass lyrics search artist explore now-playing equalizer; do
  cp "$root/docs/images/$shot.jpg" "$out/assets/"
done
touch "$out/.nojekyll"
echo "Site assembled in $out"
