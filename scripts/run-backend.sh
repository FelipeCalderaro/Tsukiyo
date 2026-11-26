#!/usr/bin/env bash
# Run the bundled Suwayomi on loopback with app-owned data dir. Single instance via flock.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)/runtime/suwayomi"
DATA="${XDG_DATA_HOME:-$HOME/.local/share}/manga-desktop/backend"
PORT="${MANGA_BACKEND_PORT:-4567}"
mkdir -p "$DATA"
exec 9>"$DATA/.lock"
flock -n 9 || { echo "backend already running (lock: $DATA/.lock)" >&2; exit 1; }
P=-Dsuwayomi.tachidesk.config.server
cd "$ROOT"
LD_PRELOAD="$ROOT/bin/catch_abort.so" exec ./jre/bin/java \
  $P.rootDir="$DATA" $P.ip=127.0.0.1 $P.port="$PORT" \
  $P.initialOpenInBrowserEnabled=false $P.systemTrayEnabled=false \
  -jar ./bin/Suwayomi-Server.jar
