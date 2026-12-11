#!/usr/bin/env bash
# Set the app version in Cargo.toml and the matching Cargo.lock entry: scripts/set-version.sh 0.2.0
set -euo pipefail
v="${1:?usage: set-version.sh X.Y.Z[-suffix]}"
cd "$(dirname "$0")/.."
perl -0pi -e 's/(\[package\]\nname = "tsukiyo"\nversion = ")[^"]+"/${1}'"$v"'"/' Cargo.toml
perl -0pi -e 's/(\[\[package\]\]\nname = "tsukiyo"\nversion = ")[^"]+"/${1}'"$v"'"/' Cargo.lock
grep -q "^version = \"$v\"" Cargo.toml || { echo "Cargo.toml: version not set" >&2; exit 1; }
grep -A1 '^name = "tsukiyo"$' Cargo.lock | grep -q "version = \"$v\"" || { echo "Cargo.lock: version not set" >&2; exit 1; }
