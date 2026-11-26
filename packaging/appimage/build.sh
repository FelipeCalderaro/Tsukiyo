#!/usr/bin/env bash
# Build MangaDesktop-x86_64.AppImage (SPEC §15). Run on the oldest distro you want to support:
#   packaging/appimage/docker-build.sh   (Ubuntu 24.04 baseline, glibc 2.39)  — recommended for releases
#   packaging/appimage/build.sh          (host build; only runs on distros with this host's glibc or newer)
# Needs: cargo, GTK4/libadwaita/WebKitGTK-6.0 dev packages, patchelf, curl, file. Downloads linuxdeploy + appimagetool.
set -euo pipefail
REPO="$(cd "$(dirname "$0")/../.." && pwd)"
OUT="$REPO/target/appimage"
APPDIR="$OUT/AppDir"
TOOLS="$OUT/tools"
export APPIMAGE_EXTRACT_AND_RUN=1 # tools run without FUSE (containers)
mkdir -p "$TOOLS"

[ -x "$REPO/runtime/suwayomi/jre/bin/java" ] || "$REPO/scripts/download-backend.sh"

fetch() { [ -s "$TOOLS/$1" ] || curl -fL --retry 3 -o "$TOOLS/$1" "$2"; chmod +x "$TOOLS/$1"; }
# shortcut: linuxdeploy/appimagetool only publish rolling "continuous" builds; pin by checksum once a release pipeline exists.
fetch linuxdeploy https://github.com/linuxdeploy/linuxdeploy/releases/download/continuous/linuxdeploy-x86_64.AppImage
fetch appimagetool https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage

cargo build --release --manifest-path "$REPO/Cargo.toml" --target-dir "$OUT/cargo"

rm -rf "$APPDIR"
mkdir -p "$APPDIR/usr/bin" "$APPDIR/runtime/suwayomi"
install -m755 "$OUT/cargo/release/manga-desktop" "$APPDIR/usr/bin/"
# Backend: JRE + server jar only (the upstream tarball's electron/launcher are not used).
cp -a "$REPO/runtime/suwayomi/jre" "$REPO/runtime/suwayomi/bin" "$REPO/runtime/suwayomi/VERSION" "$APPDIR/runtime/suwayomi/"
cp "$REPO/LICENSE-THIRD-PARTY.md" "$APPDIR/" 2>/dev/null || true

# WebKitGTK spawns helper processes from a path compiled into libwebkitgtk (/usr/lib/<triplet>/webkitgtk-6.0).
WK_SRC=$(dirname "$(find /usr/lib /usr/lib64 -maxdepth 3 -path '*webkitgtk-6.0/WebKitWebProcess' | head -1)")
LIBDIR_REL=${WK_SRC#/usr/}                 # e.g. lib/x86_64-linux-gnu/webkitgtk-6.0 or lib/webkitgtk-6.0
mkdir -p "$APPDIR/usr/$LIBDIR_REL"
cp -a "$WK_SRC"/. "$APPDIR/usr/$LIBDIR_REL/"
rm -f "$APPDIR/usr/$LIBDIR_REL/MiniBrowser"

HELPERS=()
for x in "$APPDIR/usr/$LIBDIR_REL"/WebKit*Process "$APPDIR/usr/$LIBDIR_REL"/injected-bundle/*.so; do HELPERS+=("--deploy-deps-only=$x"); done
DEPLOY_GTK_VERSION=4 "$TOOLS/linuxdeploy" --appdir "$APPDIR" \
  -e "$APPDIR/usr/bin/manga-desktop" \
  "${HELPERS[@]}" \
  -d "$REPO/packaging/appimage/manga-desktop.desktop" \
  -i "$REPO/packaging/appimage/manga-desktop.svg"

# GTK's own GSettings schemas. (linuxdeploy-plugin-gtk isn't used: it fails on GTK ≥ 4.20, which has no
# lib/gtk-4.0 modules dir, and its other jobs — typelibs, pixbuf loaders — don't apply to this Rust/glycin build.)
SCHEMAS="$APPDIR/usr/share/glib-2.0/schemas"
mkdir -p "$SCHEMAS"
cp /usr/share/glib-2.0/schemas/org.gtk.gtk4.*.gschema.xml "$SCHEMAS/"
glib-compile-schemas "$SCHEMAS"

# Point libwebkitgtk's absolute helper path at the AppDir: "/usr/" -> "././/" keeps the string length (binary patch),
# and AppRun cd's into $APPDIR/usr so the now-relative path resolves there.
WK_LIB=$(find "$APPDIR/usr/lib" -name 'libwebkitgtk-6.0.so*' -type f | head -1)
grep -aq "/usr/$LIBDIR_REL" "$WK_LIB" || { echo "helper path not found in $WK_LIB" >&2; exit 1; }
sed -i -e "s|/usr/$LIBDIR_REL|././/$LIBDIR_REL|g" "$WK_LIB"

rm -f "$APPDIR/AppRun" # linuxdeploy leaves a symlink to the binary here; never write through it
install -m755 "$REPO/packaging/appimage/AppRun" "$APPDIR/AppRun"
# Suwayomi creates an (empty) jre/bin/extensions dir on first start; ship it pre-made so it never has to write into
# the read-only image, and make everything readable for users other than the packager.
mkdir -p "$APPDIR/runtime/suwayomi/jre/bin/extensions"
chmod -R a+rX "$APPDIR"
# Top-level icon → .DirIcon (file-manager thumbnail of the AppImage).
rsvg-convert -w 256 -h 256 "$REPO/packaging/appimage/manga-desktop.svg" -o "$APPDIR/manga-desktop.png"
ARCH=x86_64 "$TOOLS/appimagetool" --no-appstream "$APPDIR" "$OUT/MangaDesktop-x86_64.AppImage"
echo "Built $OUT/MangaDesktop-x86_64.AppImage"
