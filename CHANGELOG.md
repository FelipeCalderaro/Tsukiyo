# Changelog

Notable changes. This project follows [Semantic Versioning](https://semver.org/).

## [Unreleased]

First public release, 0.1.0.

### Reading
- Manga reader: single page, double page (spread-aware, optional page flip), and vertical webtoon scroll that loads the next chapter as you reach it. Right-to-left or left-to-right; fit page, width, height or original size; zoom and pan.
- Resumes where you left off, including the scroll position inside a page. Chapters are marked read when you finish them, including at the end of a webtoon strip.
- Optional page enhancement (sharpening, line darkening), page placeholders with Retry, crop borders, splitting or rotating wide pages, and reader surfaces Paper, Lamp, Charcoal and Blackout.
- Ebooks (EPUB, MOBI, AZW3, FB2) through foliate-js, set in Literata. Opens local CBZ, CBR, CB7 and CBT files; PDFs open in Zathura.

### Library and sources
- Library with categories, filters, sorting, a "Continue reading" row and library updates. Browse sources, global search across sources, a feed, migration between sources, history, downloads and statistics.
- Runs standard Mihon/Tachiyomi extensions through a bundled Suwayomi Server: no Java or Docker needed.
- Tracking (AniList and others), SyncYomi and KOReader sync, backups, and an OPDS feed.

- Reading activity: the library opens with a year of reading as a day-by-day heatmap, with your streak and best day. AniList and Shikimori add their activity log when you're logged in (averaged when both are). Turn it off in Settings → Library.
- Series that fail in a library update show in an alert on Updates, with Retry for just those.
- Trackers are picked and connected in place in Settings → Tracking.

### Performance
- Covers are decoded at the size they're shown, shared between screens, and freed with their tiles. Browsing a 168-series library used to grow to 5.8 GB; it now stays under 60 MB.
- Closing the reader or a series page frees it. Each chapter closed used to leave up to four decoded pages behind (about 46 MB).

### Interface
- Long jobs (library updates, migration, bulk actions, extension updates, sync) report progress in one toast that ends with Retry or Undo.
- Quiet Atelier design system: warm matte Paper and Charcoal themes, one quiet accent, hairline structure, 120–200 ms fades, and layouts that work from about 400 px wide up.

### Packaging
- Single AppImage with a per-user install script (`scripts/install-desktop.sh`).
