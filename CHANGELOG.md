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

### Interface
- Quiet Atelier design system: warm matte Paper and Charcoal themes, one quiet accent, hairline structure, 120–200 ms fades, and layouts that work from about 400 px wide up.

### Packaging
- Single AppImage with a per-user install script (`scripts/install-desktop.sh`).
