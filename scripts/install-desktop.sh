#!/usr/bin/env bash
# Install the built AppImage for the current user: ~/Applications + icon + launcher entry (no root needed).
# Run after packaging/appimage/build.sh. Re-run to update; pass --uninstall to remove.
set -euo pipefail
REPO="$(cd "$(dirname "$0")/.." && pwd)"
APP_ID=io.github.tsukiyo.Tsukiyo
BIN="$HOME/Applications/Tsukiyo-x86_64.AppImage"
DATA="${XDG_DATA_HOME:-$HOME/.local/share}"
DESKTOP="$DATA/applications/$APP_ID.desktop"
ICONS="$DATA/icons/hicolor"

# With AppImageLauncher installed, let it own the install: its daemon watches ~/Applications, renames files to
# Name_<hash>.AppImage and adds its own launcher entry, so a second entry from us would point at a vanished path.
AIL=; command -v ail-cli >/dev/null && AIL=1
remove_old() {
  for f in "$HOME"/Applications/Tsukiyo-x86_64*.AppImage; do
    [ -e "$f" ] || continue
    [ -n "$AIL" ] && ail-cli unintegrate "$f" >/dev/null 2>&1 || true
    rm -f "$f"
  done
}

if [ "${1:-}" = "--uninstall" ]; then
  remove_old
  rm -f "$DESKTOP" "$ICONS/scalable/apps/$APP_ID.svg" "$ICONS"/*/apps/"$APP_ID".png
  update-desktop-database "$DATA/applications" 2>/dev/null || true
  echo "Removed (your library data in $DATA/tsukiyo is kept)."
  exit 0
fi

SRC="$REPO/target/appimage/Tsukiyo-x86_64.AppImage"
[ -x "$SRC" ] || { echo "Build it first: packaging/appimage/build.sh" >&2; exit 1; }
remove_old
if [ -n "$AIL" ]; then
  rm -f "$DESKTOP"
  TMP="$(mktemp -d)"; trap 'rm -rf "$TMP"' EXIT
  cp "$SRC" "$TMP/" && ail-cli integrate "$TMP/$(basename "$SRC")" # moves it into ~/Applications, adds the entry
  exit 0
fi
install -Dm755 "$SRC" "$BIN"
install -Dm644 "$REPO/packaging/appimage/tsukiyo.svg" "$ICONS/scalable/apps/$APP_ID.svg"
for s in 48 128 256; do
  mkdir -p "$ICONS/${s}x${s}/apps"
  rsvg-convert -w "$s" -h "$s" "$REPO/packaging/appimage/tsukiyo.svg" -o "$ICONS/${s}x${s}/apps/$APP_ID.png"
done
mkdir -p "$(dirname "$DESKTOP")"
# File name and StartupWMClass match the app id so Wayland compositors pair the window with this entry.
sed -e "s|^Exec=.*|Exec=\"$BIN\" %F|" -e "s|^Icon=.*|Icon=$APP_ID|" \
  "$REPO/packaging/appimage/tsukiyo.desktop" > "$DESKTOP"
update-desktop-database "$DATA/applications" 2>/dev/null || true
gtk-update-icon-cache -q -t "$ICONS" 2>/dev/null || true
echo "Installed: $BIN"
echo "Launcher:  $DESKTOP"
