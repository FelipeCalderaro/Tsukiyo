#!/usr/bin/env bash
# Fetch the pinned Suwayomi Server release (ships its own JRE) into runtime/suwayomi.
set -euo pipefail
VERSION=v2.4.2373
ASSET="Suwayomi-Server-$VERSION-linux-x64.tar.gz"
BASE="https://github.com/Suwayomi/Suwayomi-Server/releases/download/$VERSION"
DEST="$(cd "$(dirname "$0")/.." && pwd)/runtime"
mkdir -p "$DEST/dl"
cd "$DEST/dl"
curl -fL --retry 3 -o "$ASSET" "$BASE/$ASSET"
curl -fL --retry 3 -o Checksums.sha256 "$BASE/Checksums.sha256"
grep " \*\?$ASSET\$" Checksums.sha256 | sha256sum -c -
rm -rf "$DEST/suwayomi" && mkdir -p "$DEST/suwayomi"
tar -xzf "$ASSET" -C "$DEST/suwayomi" --strip-components=1 --no-same-owner
echo "$VERSION" > "$DEST/suwayomi/VERSION"
echo "Installed Suwayomi $VERSION to $DEST/suwayomi"
