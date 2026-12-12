# Third-party components (SPEC §23)

Inventory as of 2026-11-26. Regenerate the Rust part with `cargo metadata` when dependencies change.

| Component | Version | License | How it is used | Obligations |
|---|---|---|---|---|
| Suwayomi Server | v2.4.2373 (`scripts/download-backend.sh`) | MPL-2.0 | Unmodified upstream jar, separate process, GraphQL API | Ship the license and a link to the source (https://github.com/Suwayomi/Suwayomi-Server/tree/v2.4.2373). Modified files would have to be published under MPL-2.0. |
| OpenJDK runtime (bundled in the Suwayomi tarball) | 25.0.5.1 | GPL-2.0 with Classpath Exception | Runs Suwayomi | Keep `runtime/suwayomi/jre/legal/` (copied as-is into the AppImage). |
| foliate-js | commit 78914ae (`resources/foliate-js/COMMIT`) | MIT | Vendored subset, embedded in the binary | Keep `resources/foliate-js/LICENSE`. |
| GTK 4, libadwaita, WebKitGTK 6.0, GLib, Pango, etc. | distro versions at build time | LGPL-2.1-or-later (WebKit parts BSD-2/LGPL) | Dynamically linked; bundled as shared libraries in the AppImage | Allow relinking (unmodified `.so` files ship separately, which satisfies this). Offer the corresponding source of the bundled versions (the build distro's source packages). |
| Geist, Geist Mono, Literata fonts | google/fonts@5026800 (`resources/fonts/SOURCE`) | SIL OFL 1.1 | Embedded in the binary and registered with fontconfig for this process only | Keep `resources/fonts/*-OFL.txt`; do not sell the fonts on their own. |
| KokonutUI (inline alert, promise toast, platform picker) | kokonutui.com, 2026-12 | MIT | Designs reimplemented in GTK (`alert.rs`, `toast.rs`, `picker.rs`); no source files included | Keep this credit. |
| libarchive | distro version | BSD-2-Clause | CBR/CB7/CBT reading, dynamically linked (bundled in the AppImage) | Keep its notice. |
| Rust crates (gtk-rs, libadwaita-rs, webkit6-rs, ureq, serde_json, zip, imagesize, compress-tools, and transitive deps) | see `Cargo.lock` | MIT, Apache-2.0, MIT OR Apache-2.0, Unicode-3.0, Zlib, Unlicense OR MIT, CC0/MIT-0 | Statically linked | Keep their notices. No copyleft crates in the graph (one dual-licensed crate offers LGPL as an option and is used under MIT/Apache). |

Not redistributed:

- **Extension APKs.** Users add repositories and install extensions through the backend (SPEC §23). Nothing is bundled.
- **KCEF/Chromium.** Suwayomi downloads it into the user's data directory on first start.
- **Zathura.** Optional, and launched from the user's system.

This project is licensed under **GPL-3.0-or-later** (see `LICENSE`). All components above are compatible with it: MPL-2.0 (§3.3 secondary-license compatibility; Suwayomi is a separate process anyway), MIT/Apache-2.0/BSD, and LGPL-2.1+ dynamic linking.
