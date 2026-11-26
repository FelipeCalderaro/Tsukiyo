# Manga Desktop

Native Linux manga and ebook reader: GTK4/libadwaita frontend in Rust, with [Suwayomi Server](https://github.com/Suwayomi/Suwayomi-Server) running Mihon/Tachiyomi extensions as a bundled backend. See [docs/SPEC.md](docs/SPEC.md) for the spec and [docs/compatibility-report.md](docs/compatibility-report.md) for tested extensions.

## Develop

Requires Rust plus the GTK4, libadwaita (≥ 1.5) and WebKitGTK 6.0 development packages.

```bash
scripts/download-backend.sh     # pinned Suwayomi + bundled JRE into runtime/ (sha256-checked)
cargo run                       # starts or reuses the backend on 127.0.0.1:4567
cargo test                      # unit tests
cargo test -- --ignored         # backend integration tests (backup round-trip needs a backend on 4567)
```

Data lives in `~/.local/share/manga-desktop/backend` (owned by Suwayomi, and the app's single store).

| File | Holds |
|---|---|
| `~/.config/manga-desktop/config.toml` | `port`, `remote_access`, `jvm_max_heap` |
| `~/.config/manga-desktop/shortcuts.toml` | `action = Key Key` overrides; defaults are listed in Settings |

Start with the Keiyoushi repository under Extensions: `https://github.com/keiyoushi/extensions/raw/repo/index.pb`

## Package

```bash
packaging/appimage/docker-build.sh   # Ubuntu 24.04 baseline (glibc 2.39), recommended
packaging/appimage/build.sh          # host build, runs on the host's glibc or newer
```

Licensed under GPL-3.0-or-later ([LICENSE](LICENSE)). Third-party licenses are listed in [LICENSE-THIRD-PARTY.md](LICENSE-THIRD-PARTY.md).
