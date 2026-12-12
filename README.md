<div align="center">

<img src="packaging/appimage/tsukiyo.svg" width="96" alt="Tsukiyo icon">

# Tsukiyo

**A native Linux reader for manga, webtoons, comics and ebooks.**

[![CI](https://github.com/FelipeCalderaro/Tsukiyo/actions/workflows/ci.yml/badge.svg)](https://github.com/FelipeCalderaro/Tsukiyo/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/FelipeCalderaro/Tsukiyo)](https://github.com/FelipeCalderaro/Tsukiyo/releases)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue)](LICENSE)

</div>

<p align="center"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/library-charcoal.png"><img src="docs/screenshots/library-paper.png" alt="Tsukiyo's library: a continue-reading shelf above a grid of covers"></picture></p>

Tsukiyo keeps your comics and books in one library, remembers where you stopped, and gives you a reader built for both paged comics and long vertical strips. It's a GTK 4 / libadwaita app, ships as a single AppImage, works offline, and has no accounts and no telemetry.

## Features

- **A reader built for comics.** Single page, double page (spread-aware, with an optional page-flip animation) or continuous vertical scroll. Right-to-left or left-to-right, zoom and pan, autoscroll, and optional page sharpening.
- **Ebooks too.** EPUB, MOBI, AZW3 and FB2 with a table of contents, bookmarks and adjustable typography. CBZ, CBR, CB7 and CBT archives and image folders open in the same reader.
- **One library.** Categories, filters, sorting, unread counts, reading history, a reading-activity heatmap, statistics, and downloads for offline reading.
- **Picks up where you left off.** Read position is saved per chapter, down to the scroll offset in long strips.
- **Progress tracking.** Sync with AniList, MyAnimeList, Kitsu, MangaUpdates, Shikimori and Bangumi. Finishing a chapter updates your tracker, and progress recorded on a tracker is pulled back into your library.
- **Extensible.** Content comes from extensions compatible with the Mihon/Tachiyomi extension format. Tsukiyo ships with no extensions and no content.
- **Backups.** Create and restore full backups, including `.tachibk` backups from compatible apps.
- **Made for the desktop.** Keyboard-first, remappable shortcuts, light and dark themes, and layouts that work from narrow tiled windows to full screen.

## Screenshots

| | |
|---|---|
| <picture><source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/details-charcoal.png"><img src="docs/screenshots/details-paper.png" alt="Series page with chapters and tracking"></picture><br>Series page with chapters and tracking | <picture><source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/updates-charcoal.png"><img src="docs/screenshots/updates-paper.png" alt="Updates grouped by day"></picture><br>Updates grouped by day |
| <picture><source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/reader-paged-charcoal.png"><img src="docs/screenshots/reader-paged-paper.png" alt="Paged comic reader"></picture><br>Paged comic reader | <picture><source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/reader-webtoon-charcoal.png"><img src="docs/screenshots/reader-webtoon-paper.png" alt="Vertical scroll for long strips"></picture><br>Vertical scroll for long strips |
| <picture><source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/ebook-charcoal.png"><img src="docs/screenshots/ebook-paper.png" alt="Ebook reader in two columns"></picture><br>Ebook reader in two columns | <picture><source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/settings-charcoal.png"><img src="docs/screenshots/settings-paper.png" alt="Reader settings"></picture><br>Reader settings |

Screenshots follow your GitHub theme: Paper (light) or Charcoal (dark). The cover and comic art shown is generated placeholder art; the ebook is *Alice's Adventures in Wonderland* (public domain).

## Install

### AppImage (recommended)

Download `Tsukiyo-x86_64.AppImage` from the [latest release](https://github.com/FelipeCalderaro/Tsukiyo/releases/latest), then:

```bash
chmod +x Tsukiyo-x86_64.AppImage
./Tsukiyo-x86_64.AppImage
```

The AppImage runs on Ubuntu 24.04 and newer, or any distribution with glibc 2.39 or later. Everything it needs, including its background service, is inside the image. To verify the download, compare it with `Tsukiyo-x86_64.AppImage.sha256` from the same release: `sha256sum -c Tsukiyo-x86_64.AppImage.sha256`.

### From source

See [Building from source](#building-from-source). `scripts/install-desktop.sh` builds the AppImage and adds it to your app launcher. `scripts/install-desktop.sh --uninstall` removes it and keeps your library.

## Getting started

1. **Open something you have.** In **Library**, use the open button to read local files: comic archives, image folders, ebooks or PDFs. PDFs open in [Zathura](https://pwmt.org/projects/zathura/) if it's installed.
2. **Add content sources (optional).** Under **Extensions**, add an extension repository you trust and install the extensions you want. Tsukiyo doesn't include or recommend any.
3. **Build your library.** Open a series and press **Add to library**. Download chapters for offline reading from the series page.
4. **Read.** Press **Start reading** or **Continue**. Your place is saved automatically.

Moving from another reader? **Settings → Data → Restore backup** accepts `.tachibk` backups.

## Reading

The reader remembers its mode, direction and scaling for each series. **Auto** mode picks vertical scrolling for long strips and single pages otherwise. You can change the default in **Settings → Reader**.

- **Vertical scroll:** the next chapter loads below the current one as you reach the end.
- **Double page:** the cover stays on its own and wide spreads are shown alone, so pages always pair correctly. **Page flip** turns spreads like a book's pages. You can drag a page to turn it by hand.
- **Display menu:** brightness, grayscale, sepia, reader surfaces (Paper, Lamp, Charcoal, Blackout), crop borders, splitting or rotating wide pages, and page enhancement (sharpening and line darkening).
- **Click zones:** the left and right thirds of a page turn it, the middle shows or hides the controls, and a double-click toggles fullscreen.

| Key | Action |
|---|---|
| `→` / `←` | Next / previous page, following the reading direction |
| `Space` · `Page Down` | Scroll down a screen, then turn the page |
| `↓` / `↑` (or `j` / `k`) | Scroll a little; at a page's edge, turn the page |
| `Backspace` · `Page Up` | Scroll up a screen, then go back |
| `Home` / `End` | First / last page |
| `]` or `N` / `[` | Next / previous chapter |
| `P` or `A` | Play / pause autoscroll · `,` / `.` slower / faster |
| `M` | Cycle reading mode |
| `D` | Flip reading direction |
| `+` / `-` / `0` | Zoom in / out / reset |
| `F` · `F11` | Fullscreen |
| `O` · `Enter` | Show or hide the controls |
| `Esc` | Leave fullscreen, then go back |

Shortcuts can be remapped in `~/.config/tsukiyo/shortcuts.toml`, one `action = Key Key` per line (for example `next = space j`). **Settings → Reader → Keyboard shortcuts** lists every action.

## Privacy and your data

- Your library, progress and downloads are stored in `~/.local/share/tsukiyo/`, never inside the AppImage. Updating or deleting the AppImage leaves them alone.
- The built-in background service listens only on your own machine (`127.0.0.1`), unless you turn on remote access yourself.
- There's no telemetry and no account. Network requests go only to things you set up: extension repositories and extensions, trackers, and sync services (SyncYomi, KOReader). If you're logged in to AniList or Shikimori, the library's reading activity also reads your public activity log there (**Settings → Library → Reading activity** turns it off). There are two exceptions. On first launch the background service downloads a WebView runtime (about 250 MB) that some extensions use; you can turn it off in **Settings → Server**. Opening a series' recommendations queries AniList's public API.
- Extensions are third-party code that runs with your user's permissions. Install them only from sources you trust. The Extensions screen shows each one's package name, version and repository.
- **Settings → Data** creates a full backup at any time. **Export diagnostics** saves logs with cookie, token and password lines removed.

Advanced options live in `~/.config/tsukiyo/config.toml`:

```toml
port = 4567             # background service port
remote_access = false   # true = let other devices on your network reach it (off by default)
jvm_max_heap = "1g"     # memory limit for the background service
```

## Building from source

You need Rust (stable, edition 2024) and the development packages for GTK 4 (≥ 4.12), libadwaita (≥ 1.5), WebKitGTK 6.0 and libarchive:

```bash
sudo apt install pkg-config libgtk-4-dev libadwaita-1-dev libwebkitgtk-6.0-dev libarchive-dev   # Debian / Ubuntu 24.04+
sudo pacman -S gtk4 libadwaita webkitgtk-6.0 libarchive                                          # Arch
sudo dnf install gtk4-devel libadwaita-devel webkitgtk6.0-devel libarchive-devel                  # Fedora
```

```bash
git clone https://github.com/FelipeCalderaro/Tsukiyo.git
cd Tsukiyo
scripts/download-backend.sh          # fetches the pinned, checksum-verified background service
cargo run                            # run from source
cargo test                           # tests

packaging/appimage/build.sh          # AppImage for this machine's Linux version or newer
packaging/appimage/docker-build.sh   # AppImage for Ubuntu 24.04 and newer (needs Docker)
```

Tsukiyo is written in Rust with GTK 4 and libadwaita. It runs [Suwayomi Server](https://github.com/Suwayomi/Suwayomi-Server) as a private background service to host extensions, and renders ebooks with [foliate-js](https://github.com/johnfactotum/foliate-js). Design notes and decisions are in [docs/SPEC.md](docs/SPEC.md).

## Contributing

Bug reports, feature ideas and pull requests are welcome. [CONTRIBUTING.md](CONTRIBUTING.md) covers the development setup, project layout, design rules and how to open a pull request. Please follow the [Code of Conduct](CODE_OF_CONDUCT.md), and report security problems privately as described in [SECURITY.md](SECURITY.md). Changes are listed in [CHANGELOG.md](CHANGELOG.md).

## Legal notice

Tsukiyo is a reader. It doesn't host, include, distribute or endorse any content, and it ships with no extensions or extension repositories. You're responsible for making sure that anything you read, download or install with it, including third-party extensions, is something you have the right to access in your country.

Tsukiyo isn't affiliated with Mihon, Tachiyomi, Komikku, Suwayomi or any tracker, publisher or website.

## License

Tsukiyo is free software, licensed under the [GNU General Public License v3.0 or later](LICENSE). Bundled third-party components and their licenses are listed in [LICENSE-THIRD-PARTY.md](LICENSE-THIRD-PARTY.md).
