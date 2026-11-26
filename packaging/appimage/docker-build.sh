#!/usr/bin/env bash
# Release build on the Ubuntu 24.04 baseline (glibc 2.39, GTK 4.14, libadwaita 1.5, WebKitGTK 6.0).
set -euo pipefail
REPO="$(cd "$(dirname "$0")/../.." && pwd)"
docker run --rm -v "$REPO:/src" -w /src -e HOME=/tmp/home ubuntu:24.04 bash -c '
  set -e
  apt-get update -qq
  DEBIAN_FRONTEND=noninteractive apt-get install -y -qq curl build-essential pkg-config file patchelf desktop-file-utils \
    libgtk-4-dev libadwaita-1-dev libwebkitgtk-6.0-dev libarchive-dev librsvg2-common librsvg2-bin >/dev/null
  curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal >/dev/null
  . /tmp/home/.cargo/env
  packaging/appimage/build.sh
  chown -R '"$(id -u):$(id -g)"' target/appimage'
