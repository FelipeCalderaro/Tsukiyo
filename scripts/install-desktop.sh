#!/usr/bin/env bash
# Install the built AppImage for the current user: ~/Applications + icon + launcher entry (no root needed).
# Run after packaging/appimage/build.sh. Re-run to update; pass --uninstall to remove.
set -euo pipefail
REPO="$(cd "$(dirname "$0")/.." && pwd)"
APP_ID=io.github.tsukiyo.MangaDesktop
BIN="$HOME/Applications/MangaDesktop-x86_64.AppImage"
DATA="${XDG_DATA_HOME:-$HOME/.local/share}"
DESKTOP="$DATA/applications/$APP_ID.desktop"
ICONS="$DATA/icons/hicolor"

if [ "${1:-}" = "--uninstall" ]; then
  rm -f "$BIN" "$DESKTOP" "$ICONS/scalable/apps/$APP_ID.svg" "$ICONS"/*/apps/"$APP_ID".png
  update-desktop-database "$DATA/applications" 2>/dev/null || true
  echo "Removed (your library data in $DATA/manga-desktop is kept)."
  exit 0
fi

SRC="$REPO/target/appimage/MangaDesktop-x86_64.AppImage"
[ -x "$SRC" ] || { echo "Build it first: packaging/appimage/build.sh" >&2; exit 1; }
install -Dm755 "$SRC" "$BIN"
install -Dm644 "$REPO/packaging/appimage/manga-desktop.svg" "$ICONS/scalable/apps/$APP_ID.svg"
for s in 48 128 256; do
  mkdir -p "$ICONS/${s}x${s}/apps"
  rsvg-convert -w "$s" -h "$s" "$REPO/packaging/appimage/manga-desktop.svg" -o "$ICONS/${s}x${s}/apps/$APP_ID.png"
done
mkdir -p "$(dirname "$DESKTOP")"
# File name and StartupWMClass match the app id so Wayland compositors pair the window with this entry.
sed -e "s|^Exec=.*|Exec=\"$BIN\" %F|" -e "s|^Icon=.*|Icon=$APP_ID|" \
  "$REPO/packaging/appimage/manga-desktop.desktop" > "$DESKTOP"
update-desktop-database "$DATA/applications" 2>/dev/null || true
gtk-update-icon-cache -q -t "$ICONS" 2>/dev/null || true
echo "Installed: $BIN"
echo "Launcher:  $DESKTOP"
