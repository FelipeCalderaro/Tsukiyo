<img src="packaging/appimage/tsukiyo.svg" width="96" alt="Tsukiyo icon">

# Tsukiyo

**A native Linux reader for manga, webtoons, comics and ebooks.** Use the extension sources you already know from Mihon and Tachiyomi, keep your library and reading progress in one place, and read offline. It ships as a single AppImage and never sends your data anywhere.

- **Thousands of sources.** Install Mihon/Tachiyomi extensions from any repository and browse, search and filter each source the way it was meant to be used.
- **A reader built for comics.** Single page, double page, or continuous vertical scroll for webtoons. Right-to-left or left-to-right, zoom and pan, and autoscroll.
- **Your library, your way.** Categories, filters, sorting, unread counts, downloads for offline reading, and full reading history.
- **Ebooks too.** EPUB, MOBI, AZW3 and FB2 open in the same app, with a table of contents, bookmarks and adjustable typography.
- **Bring your Komikku/Mihon library.** Restore a `.tachibk` backup and keep your library, read chapters and history.
- **Sync with AniList and friends.** Your progress updates your tracker as you read, and you can set status and score from the series page.

## Install

Build the AppImage and install it for your user (needs the build requirements below):

```bash
scripts/install-desktop.sh        # builds it, copies it to ~/Applications and adds it to your app launcher
```

It shows up in the launcher as **Tsukiyo**. If [AppImageLauncher](https://github.com/TheAssassin/AppImageLauncher) is installed, the script hands the AppImage to it instead, so you get a single launcher entry. You can also run the AppImage directly: `chmod +x Tsukiyo-x86_64.AppImage && ./Tsukiyo-x86_64.AppImage`.

You don't need Java, Docker or anything else installed; everything comes inside the AppImage. On first launch, the app downloads a small web runtime (~250 MB) that some sources need to get past their browser checks.

To remove it: `scripts/install-desktop.sh --uninstall`. This keeps your library.

## Getting started

1. **Add a repository.** Open **Extensions** and paste a repository address into *Add repository*. 
2. **Install sources.** Switch the list to **All**, search for a site you read, and press **Install**.
3. **Find something to read.** In **Browse**, pick a source, then use *Popular*, *Latest* or the search bar. **Filters** shows that source's genres, sorting and other options.
4. **Build your library.** Open a series and press **Add to library**. Download chapters for offline reading with the download button, or use *Download unread* in the ⋮ menu.
5. **Read.** Press **Start reading** or **Continue ch.N**. Your place is saved automatically.

Already use Komikku, Mihon or Tachiyomi? Go to **Settings → Backup & restore → Restore backup** and choose your `.tachibk` file. The app then tells you which sources to install so every series works again.

## Reading

The reader remembers its mode, direction and scaling for each series. By default, **Auto** mode picks vertical scrolling when a chapter turns out to be a webtoon strip, and single-page reading otherwise. You can change the default in **Settings → Reader**, or per series with the *Mode* menu on its page.

- **Vertical scroll:** as you reach the end of a chapter, the next one loads below it, so you can keep scrolling. *End of the series · no next chapter* marks the last one.
- **Double page:** the cover stays on its own and wide spreads are shown alone, so pages always pair correctly. Turn on **Page flip** (display menu, or Settings → Reader) to have spreads turn like a book's pages: the corner lifts as the page turns, hovering near a page's outer corner peeks at the next spread, and dragging a page turns it by hand (let go past the middle to turn it, before that to drop it back). The flip duration is adjustable next to the toggle.
- **Enhance pages:** sharpening (contrast adaptive sharpening, as in MPV's CAS shader) and Anime4K-style line darkening, each with its own strength. Toggle and tune it in the display menu or Settings → Reader.
- **Click zones:** click the left or right third of a page to turn it (respecting reading direction), click the middle to hide or show the top and bottom bars (also in vertical scroll; the choice is remembered), and double-click for fullscreen. While hidden, move the pointer to the top or bottom edge to bring them back over the page.

| Key | Action |
|---|---|
| `→` / `←` | Next / previous page, following the reading direction |
| `Space` · `Page Down` | Scroll down a screen, then turn the page |
| `↓` / `↑` (or `j` / `k`) | Scroll a little; at a page's edge, turn the page |
| Mouse drag | Scroll through a webtoon chapter; in paged modes pan a zoomed page, or swipe sideways to turn the page |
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

Shortcuts can be changed in `~/.config/tsukiyo/shortcuts.toml`, one `action = Key Key` per line (for example `next = space j`). **Settings → Reader → Keyboard shortcuts** lists every action.

Local files work too: use the open button in **Library** for CBZ, ZIP, CBR, CB7 and CBT archives, image folders, ebooks and PDFs. PDFs open in [Zathura](https://pwmt.org/projects/zathura/) if it's installed. Any downloaded chapter can also be opened in Zathura, exported as CBZ, or revealed in your file manager from its ⋮ menu.

## Tracking

Log in under **Settings → Trackers**. AniList, MyAnimeList, Kitsu, MangaUpdates, Shikimori and Bangumi are available. AniList and MyAnimeList open your browser and complete the login automatically. On a series page, the **Tracking** section lets you link the series and change its status, score and chapters read. Finishing a chapter updates your tracker.

## Appearance

Two themes: **Paper** (light) and **Charcoal** (dark). By default the app follows your system setting; you can pick one in **Settings → Appearance**. Warm matte grounds and a single quiet accent keep the covers and pages in front. The reader has its own surfaces (Paper, Lamp, Charcoal, Blackout) in its display menu.

## Your data

- Everything is stored on your machine in `~/.local/share/tsukiyo/`, never inside the AppImage. Data from versions named "Manga Desktop" (`~/.local/share/manga-desktop/` and friends) moves over automatically on first launch. Updating or deleting the AppImage leaves your library alone.
- The built-in server listens only on your own machine (`127.0.0.1`). There's no telemetry and no account.
- Extensions are third-party code that runs with your user's permissions. Install them only from repositories you trust. The Extensions screen shows each one's package name, version and repository.
- **Settings → Backup & restore** creates a full backup at any time. **Export diagnostics** saves logs with cookie, token and password lines removed.

Advanced options live in `~/.config/tsukiyo/config.toml`:

```toml
port = 4567             # built-in server port
remote_access = false   # true = let other devices on your network reach it (off by default)
jvm_max_heap = "1g"     # memory limit for the built-in server
```

## Building from source

Requires Rust, plus the development packages for GTK 4, libadwaita (≥ 1.5), WebKitGTK 6.0 and libarchive.

```bash
scripts/download-backend.sh          # fetches the pinned, checksum-verified backend
cargo run                            # run from source
cargo test                           # tests

packaging/appimage/build.sh          # AppImage for this machine's Linux version or newer
packaging/appimage/docker-build.sh   # AppImage for Ubuntu 24.04 and newer distros (needs Docker)
```

Under the hood it's a Rust + GTK 4/libadwaita app. It runs [Suwayomi Server](https://github.com/Suwayomi/Suwayomi-Server) as a private background service to execute extensions, and renders ebooks with [foliate-js](https://github.com/johnfactotum/foliate-js). Design and status notes are in [docs/SPEC.md](docs/SPEC.md); tested sources are in [docs/compatibility-report.md](docs/compatibility-report.md).

## Status

Early but complete for daily reading. Known gaps:

- The release AppImage for older distributions hasn't been built and tested yet.
- Extensions written specifically for Komikku aren't covered, because none have been published yet. Standard Mihon/Tachiyomi extensions work.
- Sources that show an interactive Cloudflare challenge may need FlareSolverr (**Settings → Backend**).

## Contributing

Bug reports, source compatibility reports and pull requests are welcome. [CONTRIBUTING.md](CONTRIBUTING.md) covers setting up a development build, where things live, the design rules and how to open a PR. Please follow the [Code of Conduct](CODE_OF_CONDUCT.md), and report security problems privately as described in [SECURITY.md](SECURITY.md). Changes are listed in [CHANGELOG.md](CHANGELOG.md).

## License

GPL-3.0-or-later. See [LICENSE](LICENSE). Bundled components and their licenses are listed in [LICENSE-THIRD-PARTY.md](LICENSE-THIRD-PARTY.md). Not affiliated with Mihon, Tachiyomi, Komikku, Suwayomi or any source site.
