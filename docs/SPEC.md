# SPEC.md — Native Linux Manga & Ebook Platform

**Working title:** Tsukiyo  
**Project type:** Native Linux desktop application  
**Primary target:** Linux x86_64  
**Distribution:** AppImage (Type 2)  
**Frontend:** Rust + GTK4 / Libadwaita  
**Extension backend:** Suwayomi Server  
**Reader:** Native Rust manga renderer + Foliate integration  
**Optional external reader:** Zathura  
**Database:** SQLite  
**Status:** Implemented (single-crate prototype, ~12.6k lines of Rust). §1–§27 are the original design; what the app does today is in **§28 Current capabilities** and the implementation-status log after it.  
**Specification date:** November 26, 2026 (status updated November 29, 2026)

---

# 1. Project Overview

## 1.1 Vision

Build a native Linux desktop manga and ebook reader that combines the manga-management capabilities and source ecosystem of Komikku with the reading experience and document-rendering capabilities of established Linux applications.

The application should provide:

- A native Linux desktop experience.
- Compatibility with existing Mihon/Tachiyomi APK extensions.
- Compatibility with the Komikku source ecosystem wherever technically possible.
- Online manga discovery and browsing.
- Local manga library management.
- Background downloads.
- High-performance manga rendering.
- EPUB and other ebook support.
- Reading history and progress synchronization.
- A single-file AppImage distribution.

The project should avoid reimplementing Android-specific infrastructure wherever an existing compatibility implementation can be reused.

The primary architectural strategy is:

**Build a new native Linux frontend and reuse Suwayomi Server as the extension execution and manga-source backend.**

This avoids porting Komikku's Android application, reproducing Android APIs, or implementing a new APK execution runtime.

## 1.2 Core concept

The application is divided into three principal systems:

1. **Native desktop application:** Library, discovery, reader, settings and user interaction.
2. **Manga backend:** Suwayomi Server, responsible for APK extensions, manga sources, metadata retrieval, downloads and source execution.
3. **Reading engines:** Native Rust manga renderer, Foliate-based ebook rendering and optional Zathura integration.

The application should feel like one unified product. Users should not need to know which underlying engine handles each content format.

## 1.3 Primary objectives

| ID | Objective | Priority |
|---|---|---|
| OBJ-01 | Run natively on Linux | Critical |
| OBJ-02 | Support existing Mihon/Tachiyomi APK extensions | Critical |
| OBJ-03 | Investigate Komikku-specific extension compatibility | Critical |
| OBJ-04 | Provide a unified manga library | Critical |
| OBJ-05 | Implement native manga rendering | Critical |
| OBJ-06 | Support CBZ and ZIP | Critical |
| OBJ-07 | Support EPUB | High |
| OBJ-08 | Distribute through AppImage | Critical |
| OBJ-09 | Support offline reading | Critical |
| OBJ-10 | Preserve reading progress | High |
| OBJ-11 | Support trackers | Medium |
| OBJ-12 | Provide backup and restore | Medium |

## 1.4 Non-goals

The initial project will not:

- Port the Android Komikku UI.
- Reproduce the entire Android operating system.
- Implement a custom Dalvik/ART runtime.
- Reimplement the Mihon extension ecosystem.
- Require Waydroid.
- Require Docker.
- Require a system-wide Java installation.
- Require users to install GTK development dependencies.
- Embed Zathura as an internal rendering library.
- Reimplement Foliate's complete ebook parser.

---

# 2. Research Findings and Existing Projects

## 2.1 Komikku Android

Repository:

https://github.com/komikku-app/komikku

Komikku is an Android manga reader based on Mihon/Tachiyomi and TachiyomiSY.

It contains functionality for:

- Manga source management.
- Extension repositories and stores.
- Manga discovery.
- Search.
- Manga metadata.
- Chapter listings.
- Library management.
- Reading history.
- Offline downloads.
- Reading preferences.
- Trackers.
- Recommendations.
- Local manga.
- Multiple source integrations.

The repository documents an architecture divided into application, domain, data, source and presentation components.

Relevant modules include:

| Module | Responsibility | Linux strategy |
|---|---|---|
| app | Android application | Do not port |
| domain | Business logic | Use as reference |
| data | Persistence and repositories | Reimplement/adapt |
| core:common | Networking and shared utilities | Use as reference |
| core:archive | Archive handling | Reuse concepts |
| core-metadata | Comic metadata | Reuse concepts |
| source-api | Source interfaces | Compatibility reference |
| source-local | Local sources | Reimplement |
| presentation-core | Compose UI | Replace |
| presentation-widget | Android widgets | Discard |

Komikku's package ecosystem contains code inherited from Mihon and TachiyomiSY, alongside Komikku-specific modifications.

The application also supports newer extension functionality, including TachiyomiX-related changes and newer extension-store formats.

### Important architectural finding

Komikku should be treated as the reference for product functionality, not as the primary Linux runtime.

The new application should not depend on Android lifecycle, Android storage, Compose or Android-specific application services.

Sources:

- https://github.com/komikku-app/komikku
- https://github.com/komikku-app/komikku/blob/master/AGENTS.md
- https://komikku-app.github.io/download/

## 2.2 Suwayomi Server

Repository:

https://github.com/Suwayomi/Suwayomi-Server

Suwayomi is a desktop/server rewrite of Tachiyomi that supports Mihon/Tachiyomi extensions.

This is the most important existing project for the proposed architecture.

Its documented capabilities include:

- Installing and executing Mihon/Tachiyomi extensions.
- Searching installed sources.
- Browsing manga.
- Library management.
- Categories.
- Chapter retrieval.
- Automated library updates.
- Background downloads.
- Offline manga.
- Backup and restore.
- Tracking.
- FlareSolverr integration.
- OPDS support.
- GraphQL API.

The server is JVM-based and can run on Linux without Android or Waydroid.

It includes an AndroidCompat module, which provides Android compatibility functionality needed by extension code.

### Architectural decision

Reuse Suwayomi as a bundled backend process.

Do not reimplement its Android compatibility layer.

Do not directly integrate its Kotlin classes into the Rust application.

Communicate through its external API, primarily GraphQL.

### Important distinction

Suwayomi's stated compatibility target is Mihon/Tachiyomi.

This does not automatically guarantee compatibility with every Komikku extension or every Komikku-specific extension-store format.

The following must be verified:

- Source API versions.
- APK metadata conventions.
- Extension repository formats.
- TachiyomiX-specific interfaces.
- Komikku delegated sources.
- Extensions requiring custom Android APIs.

The compatibility proof-of-concept is a mandatory project milestone.

Sources:

- https://github.com/Suwayomi/Suwayomi-Server
- https://github.com/Suwayomi/Suwayomi-Server/tree/master/AndroidCompat
- https://github.com/Suwayomi/Suwayomi-Server/blob/master/docs/Getting-Extensions.md

## 2.3 Kototoro

Repository:

https://github.com/Kototoro-app/Kototoro

Documentation:

https://kototoro-app.github.io/Kototoro/architecture/external-extension-integration-guide

Kototoro provides another important architectural reference.

Its documentation describes how a reader can load Mihon/Tachiyomi extensions without being the original application.

Relevant findings:

- APK extensions are library packages, not standalone applications.
- Extension metadata can be extracted from AndroidManifest.xml.
- Extensions expose source classes through declared metadata.
- Extension class loading requires dependency isolation.
- Extensions expect Android application context and dependency injection.
- Networking instances and cookie handling must be compatible.
- Internal source models need conversion into the host application's models.
- Cloudflare cookies and WebView fallback mechanisms can be essential.

This confirms that APK compatibility is technically achievable outside the original reader application.

It also confirms why implementing a compatibility runtime from scratch would be expensive.

### Architectural decision

Use Suwayomi for APK execution rather than recreating Kototoro's Android integration approach.

Use Kototoro as a reference for understanding compatibility failures and future migration options.

Source:

https://kototoro-app.github.io/Kototoro/architecture/external-extension-integration-guide

## 2.4 Foliate

Repository:

https://github.com/johnfactotum/foliate

Foliate is a Linux ebook reader based on GTK4, Libadwaita and GJS.

Its architecture includes:

- GTK4 interface.
- GJS application logic.
- WebKitGTK rendering.
- JavaScript ebook parsing.
- Book navigation.
- Reading preferences.
- Bookmarks.
- Annotations.

Foliate's rendering ecosystem is particularly interesting because it has a separate JavaScript library:

https://github.com/johnfactotum/foliate-js

foliate-js supports:

- EPUB.
- MOBI.
- KF8/AZW3.
- FB2.
- CBZ.
- Experimental PDF support.

It is modular, written in JavaScript and can be used independently of the complete Foliate application.

### Architectural decision

Do not embed the entire Foliate application.

Investigate foliate-js as a rendering component for ebook and CBZ support.

Use a native Rust manga renderer for the main manga-reading experience.

This avoids forcing the manga experience into Foliate's ebook abstractions.

Important distinction: foliate-js is not the same thing as Foliate 3.x. Its integration and maintenance compatibility must be tested independently.

Sources:

- https://github.com/johnfactotum/foliate
- https://github.com/johnfactotum/foliate-js

## 2.5 Zathura

Project:

https://pwmt.org/projects/zathura/

Comic plugin:

https://pwmt.org/projects/zathura-cb/

Zathura is a minimalist document viewer with a plugin architecture.

The zathura-cb plugin provides comic-book support using libarchive.

It is particularly interesting for:

- Minimalist reading.
- Keyboard-first navigation.
- External application integration.
- CBZ/CBR support.
- A distraction-free interface.

### Architectural decision

Zathura should initially be an optional external reader.

Do not embed it into the main application.

Provide an Open With Zathura action for compatible local chapters.

The primary application should remain capable of rendering manga independently.

Source:

https://pwmt.org/projects/zathura-cb/

---

# 3. Architecture Decisions

## ADR-001: Native Linux application instead of Android port

**Decision:** Build a new Linux desktop application.

Rationale:

- Avoid Android lifecycle and permission dependencies.
- Avoid reproducing Compose UI.
- Provide native filesystem integration.
- Control desktop keyboard and window behavior.
- Distribute through AppImage.
- Keep application architecture independent from Android.

## ADR-002: Suwayomi as the manga backend

**Decision:** Bundle Suwayomi Server and communicate through its API.

Rationale:

- Existing APK extension execution.
- Existing Android compatibility implementation.
- Existing source infrastructure.
- Existing networking and download management.
- Existing metadata and chapter models.
- Existing library and tracker functionality.

The backend should be treated as an independently replaceable service.

## ADR-003: Rust for the desktop application

**Decision:** Use Rust for the primary application.

Rationale:

- Predictable memory usage.
- Native binary distribution.
- Strong type safety.
- Good asynchronous networking.
- Efficient image processing.
- Suitable for GTK integration.
- No Python runtime dependency.

Python remains an acceptable prototyping alternative, but is not the preferred production implementation.

## ADR-004: GTK4 and Libadwaita

**Decision:** Use GTK4 + Libadwaita.

Rationale:

- Native GNOME integration.
- Good desktop accessibility.
- Mature application conventions.
- Good filesystem and window integration.
- Suitable for a focused reading interface.

~~Use Relm4 as the primary Rust UI framework.~~ **Revised 2026-11-26:** the app uses plain gtk-rs + libadwaita-rs, with no Relm4 layer. Screens are small functions over a shared `Ctx`, and async work goes through `gio::spawn_blocking`. Revisit if state handling gets tangled.

The UI should not depend on WebKit for the entire application.

## ADR-005: Native manga renderer

**Decision:** Implement manga rendering in Rust.

Rationale:

- Full control over manga navigation.
- No dependency on EPUB-specific page abstractions.
- Custom RTL/LTR behavior.
- Double-page support.
- Webtoon scrolling.
- Predictable image caching.
- Native integration with application state.

## ADR-006: Foliate rendering integration

**Decision:** Investigate foliate-js for EPUB rendering and optional CBZ support.

Use a separate rendering surface and adapter.

Do not fork Foliate unnecessarily.

Do not assume that the complete Foliate application can be embedded without additional dependencies.

## ADR-007: Zathura integration

**Decision:** Provide an optional external reader integration.

Use desktop application launching to open supported chapter files.

Zathura must not be a required dependency.

## ADR-008: Suwayomi is the primary store; SQLite only for gaps

**Decision (revised 2026-11-26):** Store library, chapter, progress, bookmark, category and history data in Suwayomi, accessed through its GraphQL API. Do not duplicate it locally.

Verified in v2.4.2373: `ChapterType` has `isRead`, `lastPageRead`, `lastReadAt`, `isBookmarked`, `isDownloaded`. `MangaType` has `inLibrary`, `categories`, `unreadCount`, `downloadCount`. Manga, chapters, categories and sources all have a `meta` key–value store (`setMangaMeta` / `setChapterMeta`), which can hold reader mode, direction, zoom and scroll position.

Add a frontend SQLite database only for data the backend cannot hold, such as EPUB positions for books outside Suwayomi. Plain settings go in `config.toml`.

Still access Suwayomi only through its API, never through its database files.

## ADR-009: AppImage

**Decision:** Use Type 2 AppImage.

Bundle:

- Native application.
- Required native libraries.
- JVM runtime.
- Suwayomi Server.
- Application resources.
- Rendering assets.
- Required configuration defaults.

Persistent user data must never live inside the AppImage.

---

# 4. High-Level System Architecture

```text
                            TSUKIYO   
                       Native Linux Client
                       Rust + GTK4 + Libadwaita
                                |
             +------------------+------------------+
             |                  |                  |
             v                  v                  v
        Library UI         Reader UI          Settings
             |                  |                  |
             +------------------+------------------+
                                |
                         Application Core
                                |
                +---------------+---------------+
                |               |               |
                v               v               v
           Manga Domain    Reader Manager   Persistence
                |               |               |
                |               |               v
                |               |      Suwayomi meta +
                |               |       config.toml
                |               |
                |        +------+------+
                |        |             |
                |        v             v
                |    Manga Engine   Ebook Engine
                |        |             |
                |        v             v
                |     Rust Image    foliate-js
                |     Renderer      / WebKit
                |        |
                |        +----> Optional Zathura
                |
                v
         Backend Adapter
                |
          HTTP / GraphQL
                |
                v
        SUWAYOMI SERVER
         JVM + AndroidCompat
                |
         +------+------+
         |             |
         v             v
   APK Extensions   Local Sources
         |
         v
   Manga Websites
```

## 4.1 Application boundaries

The native application owns:

- User interface.
- Local application preferences.
- Reader state.
- Reading history.
- Display settings.
- Local filesystem organization.
- Backend lifecycle.
- Backend communication.
- User-facing errors.
- Application backups.

Suwayomi owns:

- Extension installation.
- Extension execution.
- Source discovery.
- Remote source requests.
- Manga source metadata.
- Source-specific networking.
- Remote chapter retrieval.
- Download execution.
- Source-specific cookies and headers.

The frontend must not implement individual manga websites.

---

# 5. Technology Stack

| Layer | Technology | Responsibility |
|---|---|---|
| Language | Rust | Main application |
| UI | GTK4 | Desktop interface |
| UI framework | ~~Relm4~~ plain gtk-rs + libadwaita-rs | GTK application architecture |
| Styling | GTK CSS | Themes and presentation |
| Async | GLib (`gio::spawn_blocking`), no Tokio | Background operations |
| HTTP | ureq (rustls only for AniList) | Backend communication |
| GraphQL | Hand-written queries, results as `serde_json::Value` | Suwayomi API |
| Database | None in the frontend (Suwayomi + `config.toml`, ADR-008) | Frontend persistence |
| Serialization | serde | Data conversion |
| Logging | stderr + backend log, redacted diagnostics export | Application logs |
| Manga archives | zip + libarchive (compress-tools) | Archive reading |
| Images | gdk::Texture (GdkPixbuf loaders), imagesize for header checks | Decoding and rendering |
| Image cache | Custom LRU cache | Memory management |
| Ebook | foliate-js in WebKitGTK 6 (webkit6) | Ebook rendering |
| External reader | Zathura | Optional document viewer |
| Backend | Suwayomi Server | Manga sources |
| JVM | Bundled JRE | Backend runtime |
| Packaging | AppImage | Distribution |

Dependency versions must be pinned in the implementation repository.

The exact versions should be selected during the initial technical spike rather than guessed in this specification.

---

# 6. Backend Integration

## 6.1 Backend process management

The application must manage Suwayomi as a child process.

Expected lifecycle:

1. Application starts.
2. Resolve application data directory.
3. Check whether an existing backend instance is available.
4. Start the bundled backend if necessary.
5. Wait for backend readiness.
6. Verify API availability.
7. Initialize the frontend adapter.
8. Load library and source information.
9. Continue normal application operation.

On application shutdown:

1. Stop background frontend operations.
2. Allow pending downloads to finish or persist their state.
3. Request graceful backend shutdown.
4. Wait for process termination.
5. Force termination only after a configurable timeout.

The backend must not be started multiple times accidentally.

Implement a lock or process-ownership mechanism.

## 6.2 Backend configuration

The backend should use a dedicated application data directory.

Example:

```text
~/.local/share/tsukiyo/
    backend/
        config/
        database/
        extensions/
        logs/
        downloads/
        backups/
```

Configuration should be generated on first launch.

The application should configure:

- Backend host.
- Backend port.
- Backend data directory.
- Extension repositories.
- Download location.
- Logging level.
- JVM memory limits.

Use loopback networking only.

The backend should not bind to all network interfaces unless the user explicitly enables remote access.

## 6.3 API integration

Primary integration method: Suwayomi GraphQL API.

Do not hardcode assumptions about its internal GraphQL schema.

At implementation time:

1. Retrieve the backend's current GraphQL schema or introspection data.
2. Identify the required queries and mutations.
3. Generate or define typed Rust models.
4. Implement the backend adapter.
5. Add integration tests against the pinned backend release.

Required operations:

| Operation | Purpose |
|---|---|
| Health/readiness | Backend initialization |
| Fetch installed extensions | Source management |
| Fetch source list | Browse sources |
| Search source | Manga discovery |
| Fetch manga details | Manga details |
| Fetch chapter list | Chapter selection |
| Fetch page list | Reading |
| Download chapter | Offline access |
| Fetch library | User library |
| Add to library | Favorite manga |
| Remove from library | Unfavorite manga |
| Update chapter state | Reading progress |
| Fetch categories | Library organization |
| Install extension | Extension management |
| Update extension | Extension management |
| Backend settings | Configuration |

The exact operation names and parameters must be taken from the pinned Suwayomi schema.

## 6.4 Backend adapter

Create a dedicated abstraction:

```rust
trait MangaBackend {
    async fn health(&self) -> Result<BackendStatus>;

    async fn get_sources(&self) -> Result<Vec<Source>>;

    async fn search(
        &self,
        source_id: SourceId,
        query: SearchQuery,
    ) -> Result<Vec<Manga>>;

    async fn get_manga(
        &self,
        manga_id: MangaId,
    ) -> Result<MangaDetails>;

    async fn get_chapters(
        &self,
        manga_id: MangaId,
    ) -> Result<Vec<Chapter>>;

    async fn download_chapter(
        &self,
        chapter_id: ChapterId,
    ) -> Result<DownloadTask>;

    async fn get_pages(
        &self,
        chapter_id: ChapterId,
    ) -> Result<Vec<Page>>;
}
```

This is an application-level interface, not a claim that Suwayomi exposes these exact method names.

The concrete implementation must map these methods to the actual backend API.

The frontend must remain independent of backend-specific identifiers.

## 6.5 Model conversion

Implement explicit conversion between backend models and application models.

Important cases:

- Source identifiers.
- Manga identifiers.
- Chapter identifiers.
- Relative versus absolute URLs.
- Reading order.
- Chapter numbering.
- Scanlator information.
- Manga status.
- Language.
- Genres.
- Filters.
- Pagination.
- Thumbnail URLs.

Never assume that chapter order is identical across sources.

Preserve source ordering where possible and provide explicit reading-order normalization.

---

# 7. APK Extension Compatibility

## 7.1 Compatibility objective

The primary objective is to execute existing Mihon/Tachiyomi extension APKs without modifying their bytecode.

The secondary objective is to support Komikku-specific extension behavior.

The project should not create a new extension format until the existing ecosystem has been evaluated.

## 7.2 Runtime architecture

Suwayomi provides the existing Android compatibility and JVM infrastructure.

The proposed application does not directly load APKs into Rust.

Instead:

```text
Extension Repository
        |
        v
   Extension APK
        |
        v
 Suwayomi Extension Manager
        |
        v
   AndroidCompat
        |
        v
 JVM Class Loading
        |
        v
 Mihon Source Interfaces
        |
        v
 Manga Source Execution
        |
        v
    GraphQL API
        |
        v
  Rust Application
```

## 7.3 Extension installation

The application should expose an extension manager.

Features:

- Add extension repository.
- Remove repository.
- Browse available extensions.
- Install extension.
- Update extension.
- Uninstall extension.
- Display installed version.
- Display extension language.
- Display extension package name.
- Display compatibility status.
- Display installation errors.

Use Suwayomi's existing extension repository functionality.

Do not independently implement APK installation until a backend limitation is identified.

## 7.4 Compatibility categories

Compatibility should be classified rather than treated as binary.

| Category | Description | Target |
|---|---|---|
| Standard Mihon | Standard source interfaces | Required |
| Tachiyomi legacy | Older source interfaces | Investigate |
| Community repositories | Common extension repository packages | Required where supported |
| TachiyomiX | Newer source API variations | Investigate |
| Komikku-specific | Delegated/custom sources | Separate milestone |
| Custom Android APIs | Non-standard dependencies | Best effort |
| WebView-dependent | Browser challenge behavior | Investigate |
| Cloudflare-dependent | Cookie/challenge handling | Best effort |

## 7.5 Mandatory compatibility proof-of-concept

Before implementing the complete frontend, test actual APKs.

Test at least:

1. A conventional HTTP source.
2. A source with search filters.
3. A source using pagination.
4. A source using relative image URLs.
5. A source with custom headers.
6. A source requiring cookies.
7. A Cloudflare-protected source.
8. A source using a newer extension API.
9. A Komikku-compatible source package.
10. A source with delegated or custom functionality.

For every extension, record:

- APK package name.
- Version.
- Repository origin.
- Source API version.
- Installation result.
- Class-loading result.
- Search result.
- Manga details result.
- Chapter retrieval result.
- Image retrieval result.
- Download result.
- Known limitations.

## 7.6 Compatibility acceptance criteria

The compatibility spike passes when:

- APK installation succeeds.
- Extension classes load.
- Source search works.
- Manga details can be retrieved.
- Chapter lists can be retrieved.
- Page lists can be retrieved.
- Chapter images can be downloaded.
- The downloaded chapter opens in the native reader.
- No APK repackaging is required.

The initial goal is successful execution of representative standard Mihon extensions.

Full Komikku-specific compatibility is a separate acceptance criterion.

## 7.7 Compatibility failure strategy

If a Komikku-specific extension cannot run through Suwayomi:

1. Identify the missing API or interface.
2. Determine whether the missing behavior belongs to the source API or AndroidCompat.
3. Check whether upstream Suwayomi already has an implementation.
4. Consider a small compatibility patch or adapter.
5. Avoid maintaining a permanent fork unless absolutely necessary.

A separate source plugin format should only be considered if existing APK compatibility proves insufficient.

---

# 8. Manga Library

## 8.1 Library functionality

The library should provide:

- Grid view.
- List view.
- Cover thumbnails.
- Manga title.
- Source.
- Language.
- Author.
- Artist.
- Status.
- Genres.
- Description.
- Favorite status.
- Last read chapter.
- Latest available chapter.
- Unread count.
- Downloaded chapter count.

## 8.2 Library organization

Support:

- Categories.
- Tags.
- Filters.
- Sorting.
- Search.
- Hidden manga.
- Read/unread filters.
- Downloaded-only filters.
- Source filters.
- Language filters.

## 8.3 Manga details

Manga detail screen:

- Cover.
- Title.
- Alternative titles.
- Author.
- Artist.
- Description.
- Genres.
- Source.
- Status.
- Chapter list.
- Reading progress.
- Download status.
- Favorite action.
- Tracker information.

## 8.4 Source discovery

Provide a source browser.

Features:

- Source list.
- Search sources.
- Language filters.
- Installed extension indicators.
- Source availability.
- Source-specific search filters.
- Recent source searches.

---

# 9. Manga Reader

## 9.1 Primary requirement

The manga reader is a first-class application component.

It must not depend on an external reader to function.

## 9.2 Supported formats

Initial:

- CBZ.
- ZIP.
- Image directories.
- JPEG.
- PNG.
- WebP.

Later:

- CBR.
- RAR.
- AVIF.
- Other formats as appropriate.

RAR5 support must be investigated separately.

## 9.3 Reading modes

### Single-page mode

Display one image at a time.

### Double-page mode

Display two pages simultaneously.

Requirements:

- Correct page pairing.
- Cover-page handling.
- Reading direction.
- Fullscreen presentation.

### Right-to-left mode

For traditional manga reading.

Navigation must respect the selected reading direction.

### Left-to-right mode

For western comics and other content.

### Vertical scrolling mode

Continuous vertical image presentation.

This mode is particularly important for webtoons.

Requirements:

- Lazy loading.
- Image prefetching.
- Scroll-position persistence.
- Efficient large-image handling.
- Avoid unnecessary full-resolution decoding.

## 9.4 Image scaling

Implement:

- Fit width.
- Fit height.
- Fit page.
- Original size.
- Custom zoom.
- Pan.
- Reset zoom.

## 9.5 Image pipeline

Recommended flow:

```text
Chapter Source
     |
     v
Archive / Image Reader
     |
     v
Page Enumeration
     |
     v
Natural Sorting
     |
     v
Image Metadata
     |
     v
Decode
     |
     v
Downscale / Texture Upload
     |
     v
GTK Rendering Surface
```

Do not decode every chapter page simultaneously.

Use a bounded cache.

## 9.6 Preloading

Support configurable:

- Previous-page preload.
- Next-page preload.
- Number of cached pages.
- Memory budget.
- Thumbnail resolution.

Prioritize the next page.

## 9.7 Reading controls

Keyboard:

| Key | Action |
|---|---|
| Right | Next page, direction-aware |
| Left | Previous page, direction-aware |
| Space | Next page |
| Backspace | Previous page |
| Home | First page |
| End | Last page |
| F | Fullscreen |
| + | Zoom in |
| - | Zoom out |
| 0 | Reset zoom |
| Esc | Exit fullscreen / reader |

All controls should be configurable.

**Implemented defaults** (`config::ACTIONS`; override per action in `~/.config/tsukiyo/shortcuts.toml`, e.g. `next = space Page_Down`):

| Key | Action |
|---|---|
| → / ← | Turn page, direction-aware |
| Space · Page Down / Backspace · Page Up | Next / previous screen, then page |
| ↓ · j / ↑ · k | Smooth scroll (~1/6 screen), turning at a page edge |
| Home / End | First / last page |
| F · F11 | Fullscreen |
| + · = / − / 0 | Zoom in / out / reset (webtoon width cap in vertical mode) |
| Esc | Exit fullscreen / reader |
| ] · N / [ | Next / previous chapter |
| M | Cycle reading mode |
| D | Flip reading direction |
| O · Return | Show / hide bars |
| A · P | Play / pause autoscroll; `,` / `.` slower / faster |
| C | Display menu |

## 9.8 Reader state

Persist:

- Manga ID.
- Chapter ID.
- Page index.
- Reading direction.
- Reading mode.
- Zoom level.
- Scroll position.
- Last opened timestamp.

The reader should restore the last reading position when reopening a chapter.

## 9.9 Progress synchronization

The application should maintain local reading progress.

Where supported, synchronize chapter read state with Suwayomi.

Do not assume the backend supports precise per-page progress synchronization.

Chapter-level synchronization is the initial target.

Page-level progress remains frontend-owned unless the backend offers an appropriate extension.

---

# 10. Ebook Rendering

## 10.1 Objective

Support ebook reading within the same application.

Initial format:

- EPUB.

Future formats:

- MOBI.
- AZW3.
- FB2.

## 10.2 Rendering strategy

Investigate foliate-js.

It provides a modular JavaScript book-rendering interface and supports EPUB and CBZ.

Possible implementation:

- Rust application shell.
- WebKitGTK rendering surface.
- foliate-js inside an isolated reader view.
- Rust-to-JavaScript bridge for navigation and preferences.

Do not load the entire Foliate application.

Do not force EPUB navigation models into the manga reader.

## 10.3 Ebook functionality

- Bookmarks.
- Reading position.
- Font settings.
- Font size.
- Line spacing.
- Themes.
- Text selection.
- Table of contents.
- Chapter navigation.

## 10.4 Separation

The ebook reader and manga reader must use independent rendering implementations.

They may share:

- Application shell.
- Library.
- Reading history.
- Preferences.
- Bookmarks infrastructure.
- Navigation conventions.

---

# 11. Zathura Integration

Zathura is optional.

The application should detect whether Zathura is installed.

Provide an action:

Open with Zathura.

Implementation:

- Resolve the downloaded chapter file.
- Validate the file type.
- Launch Zathura using the desktop process launcher.
- Do not block the frontend.
- Preserve the user's current application state.

Example:

```bash
zathura "/path/to/chapter.cbz"
```

Do not require Zathura for the primary reading experience.

Do not bundle a separate Zathura installation in the initial AppImage.

---

# 12. Local Storage and Database

## 12.1 Storage principles

Keep application-owned state separate from backend-owned state.

Do not directly manipulate Suwayomi's database.

## 12.2 Suggested directory structure

```text
~/.local/share/tsukiyo/
├── app.db
├── backend/
│   ├── config/
│   ├── database/
│   ├── extensions/
│   ├── logs/
│   ├── backups/
│   └── downloads/
├── cache/
│   ├── covers/
│   ├── pages/
│   └── thumbnails/
└── backups/
```

Configuration:

```text
~/.config/tsukiyo/
├── config.toml
├── reader.toml
└── shortcuts.toml
```

## 12.3 Frontend database

> **Superseded by ADR-008 (revised):** the tables below map onto Suwayomi's data model and are not to be created. They are kept only as a checklist of the data the app needs to reach through the API.

Original suggested tables:

### manga

- id
- backend_id
- source_id
- title
- description
- cover_path
- author
- artist
- status
- created_at
- updated_at

### chapters

- id
- backend_id
- manga_id
- title
- chapter_number
- scanlator
- is_read
- is_downloaded
- local_path
- created_at

### reading_progress

- id
- manga_id
- chapter_id
- page_index
- scroll_position
- reading_mode
- reading_direction
- last_read_at

### categories

- id
- name
- position

### manga_categories

- manga_id
- category_id

### bookmarks

- id
- manga_id
- chapter_id
- page_index
- note
- created_at

### reading_history

- id
- manga_id
- chapter_id
- opened_at
- completed_at

### source_cache

- id
- source_id
- payload
- expires_at

### application_settings

- key
- value

Use migrations.

Do not use backend database identifiers as the only permanent frontend identifiers.

Use stable internal IDs and retain backend identifiers as external references.

---

# 13. Downloads and Offline Reading

## 13.1 Download management

The initial implementation should delegate source downloads to Suwayomi.

The frontend should provide:

- Download chapter.
- Download multiple chapters.
- Cancel download.
- Download queue.
- Download progress.
- Download errors.
- Retry.
- Remove downloaded chapter.

## 13.2 Offline availability

The frontend must be able to open downloaded chapters without network access.

The reader should use local files whenever available.

## 13.3 File management

Downloaded chapters should have predictable paths.

Example:

```text
downloads/
└── Source/
    └── Manga/
        ├── Chapter 001.cbz
        ├── Chapter 002.cbz
        └── Chapter 003.cbz
```

Do not assume Suwayomi uses this exact naming convention.

The frontend should obtain the real local file location from the backend or its configured storage layout.

## 13.4 Chapter export

Provide:

- Open locally.
- Open with Zathura.
- Export CBZ.
- Reveal in file manager.
- Copy chapter path.

Avoid modifying the original downloaded archive.

---

# 14. Application UI

## 14.1 Main navigation

Proposed sections:

- Library.
- Browse.
- Downloads.
- History.
- Extensions.
- Settings.

## 14.2 Library screen

Requirements:

- Cover grid.
- Configurable columns.
- Sorting.
- Categories.
- Unread indicators.
- Search.
- Context menu.

## 14.3 Browse screen

Requirements:

- Source selection.
- Source search.
- Search filters.
- Manga results.
- Manga detail navigation.

## 14.4 Downloads screen

Requirements:

- Active downloads.
- Completed downloads.
- Failed downloads.
- Queue controls.
- Disk usage.

## 14.5 Extensions screen

Requirements:

- Installed extensions.
- Extension repositories.
- Available extensions.
- Updates.
- Installation errors.
- Compatibility warnings.

## 14.6 Reader interface

The reader should prioritize content.

Hide application chrome when appropriate.

Provide a configurable overlay for:

- Chapter title.
- Page position.
- Navigation.
- Reading mode.
- Zoom.
- Chapter switching.

Support a completely fullscreen reading experience.

## 14.7 Visual direction

Suggested design direction:

- Minimalist.
- Content-first.
- Desktop-native.
- Keyboard-friendly.
- Low visual noise.
- Dark and light themes.
- Compact navigation.
- Configurable reading controls.

Zathura's minimalist philosophy should influence the reader.

Foliate's polished reading controls should influence the ebook experience.

---

# 15. AppImage Packaging

## 15.1 Objective

Deliver the complete application as a Type 2 AppImage.

The user should not need:

- Docker.
- Waydroid.
- A system Java installation.
- Python.
- Manual backend installation.
- Manual GTK development packages.

## 15.2 Proposed structure

```text
Tsukiyo.AppImage
│
├── AppRun
├── tsukiyo.desktop
├── tsukiyo.png
│
├── usr/
│   ├── bin/
│   │   └── tsukiyo
│   │
│   ├── lib/
│   │   ├── GTK dependencies
│   │   ├── image dependencies
│   │   └── required shared libraries
│   │
│   └── share/
│       ├── applications/
│       └── icons/
│
├── runtime/
│   ├── jre/
│   └── suwayomi/
│       └── Suwayomi-Server.jar
│
└── resources/
    ├── migrations/
    ├── defaults/
    └── assets/
```

This is a conceptual structure. Actual backend runtime files and configuration should follow the selected Suwayomi distribution's requirements.

## 15.3 JVM

Bundle a compatible JRE.

The exact Java version must match the pinned Suwayomi release.

The launcher should use the bundled runtime.

Do not depend on JAVA_HOME or the system Java installation.

## 15.4 Backend startup

AppRun should:

1. Resolve APPDIR.
2. Resolve user data directories.
3. Create required directories.
4. Verify backend files.
5. Start the JVM.
6. Wait for readiness.
7. Start the frontend.
8. Monitor the backend process.
9. Shut down child processes cleanly.

## 15.5 Persistent data

Never write persistent data into APPDIR.

AppImage contents are effectively read-only during normal operation.

Use XDG directories:

- XDG_DATA_HOME.
- XDG_CONFIG_HOME.
- XDG_CACHE_HOME.

## 15.6 Dependencies

GTK4 and Libadwaita packaging must be tested carefully.

The same applies to WebKitGTK if used by foliate-js.

Do not assume every target distribution has compatible versions installed.

Use a defined minimum supported Linux baseline.

Test the final artifact on clean environments.

## 15.7 Build tooling

Investigate:

- linuxdeploy.
- linuxdeploy GTK plugin.
- appimagetool.
- AppImage Type 2 runtime.
- CI-based artifact generation.

Official documentation:

https://docs.appimage.org/packaging-guide/

---

# 16. Security

## 16.1 Extension trust

APK extensions are executable third-party code.

They must not be treated as harmless data files.

Display:

- Extension name.
- Package identifier.
- Version.
- Repository.
- Installation status.
- Compatibility information.

## 16.2 Process isolation

Suwayomi runs in a separate JVM process.

However, this is not a strong security sandbox.

Extensions may execute code with the same operating-system permissions as the backend process.

Future improvements may include:

- Separate operating-system user.
- Filesystem restrictions.
- Network restrictions.
- Resource limits.
- Sandboxed backend execution.

## 16.3 Network security

Bind the backend to loopback.

Avoid exposing its API to the local network by default.

Do not disable TLS verification.

Respect extension-provided headers and cookies.

Do not log authentication tokens, cookies or sensitive request headers.

## 16.4 Filesystem security

Validate archive entries.

Prevent path traversal.

Reject archive entries that attempt to write outside their intended destination.

Apply configurable maximum archive sizes.

Protect against decompression bombs.

Validate image dimensions before allocating large buffers.

## 16.5 Logging

Separate:

- Application logs.
- Backend logs.
- Extension errors.
- Reader errors.
- Packaging diagnostics.

Provide an option to export diagnostic logs with sensitive information removed.

---

# 17. Performance Requirements

These are initial engineering targets, not measured results.

## 17.1 Startup

- Native frontend should launch quickly.
- Backend should initialize asynchronously.
- Library UI should not block waiting for every source.
- Display backend initialization status.

## 17.2 Memory

Initial profiling targets:

| Component | Initial budget |
|---|---:|
| Rust frontend | 30–100 MB |
| JVM backend idle | 250–600 MB |
| JVM active | 400 MB–1.2 GB |
| Image cache | Configurable |

These are rough planning estimates. Actual consumption must be measured against the pinned backend version, extension count and workload.

## 17.3 Image performance

- Decode only visible and nearby pages.
- Limit concurrent image decoding.
- Reuse decoded textures where possible.
- Avoid repeated archive extraction.
- Support high-resolution pages.
- Use configurable cache limits.

## 17.4 Backend performance

- Reuse a single JVM process.
- Avoid starting separate JVM instances per extension.
- Reuse backend connections.
- Avoid unnecessary GraphQL polling.
- Use incremental library refreshes.
- Avoid loading every manga source simultaneously if not required.

---

# 18. AI-Assisted Development Budget

The following estimates are planning ranges for cumulative input and output tokens consumed by AI coding agents.

They are not model-specific prices or guaranteed usage.

| Workstream | Estimated tokens |
|---|---:|
| Repository analysis | 15k–30k |
| Suwayomi integration | 20k–45k |
| Rust application shell | 20k–40k |
| Library and database | 15k–35k |
| Manga renderer | 25k–50k |
| Ebook integration | 10k–25k |
| AppImage packaging | 10k–20k |
| Testing and debugging | 25k–55k |
| **Total** | **140k–300k** |

Additional cost if implementing a new APK compatibility runtime:

**Estimated additional 250k–700k tokens**, potentially more.

This is deliberately excluded from the proposed architecture.

## 18.1 Ongoing maintenance

Planning allowance:

| Maintenance | Monthly tokens |
|---|---:|
| Backend integration | 2k–8k |
| Extension compatibility | 2k–10k |
| UI and reader | 3k–8k |
| Regression testing | 2k–8k |
| Total | 9k–34k |

This is an active-development budget, not a recurring operational requirement.

---

# 19. Development Roadmap

## Phase 0 — Technical feasibility

**Estimated duration: 1–2 weeks**

This phase must be completed before significant UI development.

Tasks:

- Clone Suwayomi Server.
- Build and run it on Linux.
- Identify the bundled JVM requirements.
- Inspect AndroidCompat.
- Inspect the GraphQL schema.
- Add an extension repository.
- Install representative APK extensions.
- Test source execution.
- Test search.
- Test manga details.
- Test chapter retrieval.
- Test image retrieval.
- Test chapter downloads.
- Test Komikku-specific extensions.

Deliverable:

A local compatibility report (`*-report.md`, git-ignored: it names the sources tested).

Acceptance:

At least three representative extensions successfully complete search, chapter retrieval and image downloading, including a standard HTTP source and a source using more complex networking behavior.

At least one target Komikku-compatible extension must be tested.

## Phase 1 — Backend integration prototype

**Estimated duration: 1–2 weeks**

Tasks:

- Create Rust project.
- Implement backend process launcher.
- Implement readiness checks.
- Implement GraphQL client.
- Fetch sources.
- Search manga.
- Retrieve manga details.
- Retrieve chapters.
- Download chapter.
- Open downloaded CBZ.

Deliverable:

A minimal working desktop prototype.

Acceptance:

A manga can be searched, selected, downloaded and opened without manual backend interaction.

## Phase 2 — Native desktop shell

**Estimated duration: 1–2 weeks**

Tasks:

- GTK4 application.
- Relm4 architecture.
- Main navigation.
- Library screen.
- Browse screen.
- Manga details.
- Downloads screen.
- Settings.
- Error handling.

Deliverable:

Usable desktop interface.

## Phase 3 — Manga reader

**Estimated duration: 2–4 weeks**

Tasks:

- CBZ reader.
- ZIP reader.
- Image directories.
- Natural page sorting.
- Single-page mode.
- Double-page mode.
- RTL/LTR.
- Vertical scrolling.
- Zoom.
- Preloading.
- Reading history.
- Progress persistence.

Deliverable:

Complete first manga-reading implementation.

## Phase 4 — Ebook integration

**Estimated duration: 1–3 weeks**

Tasks:

- Evaluate foliate-js.
- Integrate rendering surface.
- EPUB loading.
- Navigation.
- Reading position.
- Bookmarks.
- Theme settings.

Deliverable:

Basic ebook support.

## Phase 5 — Extensions and synchronization

**Estimated duration: 1–2 weeks**

Tasks:

- Extension management UI.
- Repository configuration.
- Installation and updates.
- Compatibility warnings.
- Library synchronization.
- Chapter state synchronization.
- Download queue integration.

Deliverable:

Integrated manga-source management.

## Phase 6 — AppImage distribution

**Estimated duration: 1–2 weeks**

Tasks:

- Bundle JVM.
- Bundle Suwayomi.
- Bundle native dependencies.
- Create AppRun.
- Implement backend lifecycle.
- Persistent configuration.
- AppImage generation.
- Clean-environment testing.
- Upgrade testing.

Deliverable:

First distributable AppImage.

## Phase 7 — Polish

**Estimated duration: 2–3 weeks**

Tasks:

- Keyboard shortcuts.
- Reader customization.
- Backup and restore.
- Better search.
- Performance optimization.
- Error reporting.
- Accessibility.
- UI refinement.

Deliverable:

First polished release.

### Overall schedule

For one experienced developer using AI assistance:

**Approximately 7–12 weeks for a reasonably complete first release**, assuming the compatibility proof-of-concept succeeds and there are no major upstream blockers.

---

# 20. Testing Strategy

## 20.1 Backend tests

- Backend starts.
- Backend shuts down.
- API becomes available.
- Extensions install.
- Extensions update.
- Sources load.
- Search works.
- Chapter retrieval works.
- Downloads complete.
- Offline files are accessible.

## 20.2 Extension tests

Maintain a versioned test matrix.

Each test should record:

- APK checksum.
- Extension version.
- Source API version.
- Backend version.
- Test result.
- Known issues.

Do not rely exclusively on a single popular source.

## 20.3 Reader tests

- CBZ with numeric filenames.
- CBZ with non-numeric filenames.
- ZIP with nested directories.
- Large image files.
- Corrupt images.
- Missing images.
- Very long chapters.
- RTL reading.
- LTR reading.
- Double-page mode.
- Cover-page handling.
- Webtoon scrolling.
- Progress restoration.

## 20.4 AppImage tests

Test on clean installations.

At minimum:

- Ubuntu LTS.
- Fedora.
- Arch Linux.
- One additional GTK-based distribution.

Test:

- First launch.
- Backend startup.
- JVM availability.
- File access.
- Image rendering.
- Desktop integration.
- Shutdown.
- Persistent data.
- AppImage replacement/update.
- Running without system Java.

---

# 21. Acceptance Criteria for Version 1.0

The application is ready for an initial stable release when:

- [ ] Runs as a native Linux application.
- [ ] Distributed as a Type 2 AppImage.
- [ ] Does not require Docker.
- [ ] Does not require Waydroid.
- [ ] Does not require system Java.
- [ ] Bundles and manages Suwayomi.
- [ ] Supports representative Mihon/Tachiyomi APK extensions.
- [ ] Has a documented Komikku compatibility matrix.
- [ ] Supports source browsing.
- [ ] Supports manga search.
- [ ] Supports manga details.
- [ ] Supports chapter listings.
- [ ] Supports chapter downloads.
- [ ] Supports offline reading.
- [ ] Supports CBZ and ZIP.
- [ ] Has a native manga reader.
- [ ] Supports RTL/LTR.
- [ ] Supports single and double-page reading.
- [ ] Supports vertical scrolling.
- [ ] Preserves reading progress.
- [ ] Supports EPUB.
- [ ] Has a unified library.
- [ ] Has a functioning extension manager.
- [ ] Stores data outside the AppImage.
- [ ] Handles backend failures gracefully.
- [ ] Passes clean-environment packaging tests.

---

# 22. Risks and Mitigations

| Risk | Severity | Mitigation |
|---|---|---|
| Komikku APK incompatibility | High | Early compatibility spike |
| Suwayomi API changes | Medium | Isolated adapter |
| Extension API changes | High | Compatibility matrix |
| Cloudflare challenges | High | Reuse backend handling |
| JVM memory usage | Medium | Profiling and heap limits |
| GTK/WebKit packaging | High | Early AppImage prototype |
| Ebook integration complexity | Medium | Separate rendering adapter |
| Archive security | High | Safe extraction and validation |
| Backend lifecycle failures | Medium | Supervised process manager |
| Backend license obligations | High | License audit before distribution |

---

# 23. Licensing and Distribution Considerations

Before shipping, audit the licenses of:

- Komikku.
- Suwayomi Server.
- foliate-js.
- Foliate, if any application code is reused.
- GTK and Libadwaita dependencies.
- Rust crates.
- Bundled JVM.
- Archive and image libraries.
- Any redistributed extensions.

Important distinctions:

- Foliate is GPL-3.0.
- foliate-js has its own license and should be evaluated independently.
- Suwayomi uses MPL-2.0.
- The exact licenses of bundled dependencies must be inventoried.

Do not assume that using an API creates the same licensing obligations as incorporating application source code.

Preserve required notices and provide corresponding source or modifications where applicable.

Extension APK redistribution must be handled separately. The application should not automatically redistribute third-party extension APKs without verifying their licenses and distribution permissions.

The preferred approach is to let users configure extension repositories and install extensions through the backend.

---

# 24. Repository Structure

Suggested project layout:

```text
tsukiyo/
│
├── Cargo.toml
├── Cargo.lock
├── README.md
├── SPEC.md
│
├── crates/
│   ├── app/
│   │   ├── src/
│   │   └── Cargo.toml
│   │
│   ├── domain/
│   │   ├── src/
│   │   └── Cargo.toml
│   │
│   ├── backend/
│   │   ├── src/
│   │   └── Cargo.toml
│   │
│   ├── backend-suwayomi/
│   │   ├── src/
│   │   └── Cargo.toml
│   │
│   ├── reader-manga/
│   │   ├── src/
│   │   └── Cargo.toml
│   │
│   ├── reader-ebook/
│   │   ├── src/
│   │   └── Cargo.toml
│   │
│   ├── archive/
│   │   ├── src/
│   │   └── Cargo.toml
│   │
│   ├── persistence/
│   │   ├── migrations/
│   │   ├── src/
│   │   └── Cargo.toml
│   │
│   └── process-manager/
│       ├── src/
│       └── Cargo.toml
│
├── resources/
│   ├── icons/
│   ├── styles/
│   └── defaults/
│
├── packaging/
│   ├── appimage/
│   │   ├── AppRun
│   │   ├── desktop-entry.desktop
│   │   └── build.sh
│   │
│   └── runtime/
│
├── scripts/
│   ├── download-backend.sh
│   ├── build-appimage.sh
│   └── test-backend.sh
│
├── tests/
│   ├── backend/
│   ├── extensions/
│   ├── reader/
│   └── packaging/
│
└── docs/
    ├── architecture.md
    ├── backend-api.md
    ├── appimage.md
    └── decisions/
```

---

# 25. Mandatory First Tasks

Do not start by implementing the complete UI.

The first implementation sprint should answer the architectural questions that could invalidate the project.

## Task 1 — Build Suwayomi independently

- Clone the upstream repository.
- Build it on Linux.
- Run it without Docker.
- Identify the correct JVM requirements.
- Verify AndroidCompat functionality.
- Inspect the backend API.

## Task 2 — Test APK compatibility

- Configure a compatible extension repository.
- Install an existing APK.
- Verify class loading.
- Search manga.
- Retrieve chapter metadata.
- Retrieve page lists.
- Download a chapter.

## Task 3 — Test Komikku compatibility

- Identify the exact extension repository format.
- Compare source API versions.
- Test representative Komikku-compatible APKs.
- Identify delegated-source differences.
- Document missing APIs.

## Task 4 — Test rendering independently

Create a tiny Rust prototype that:

- Opens CBZ.
- Lists pages.
- Decodes images.
- Displays a page.
- Navigates between pages.
- Supports RTL.
- Opens an EPUB through foliate-js as a separate experiment.

## Task 5 — Test AppImage packaging

Build a minimal AppImage containing:

- A Rust executable.
- A bundled JVM.
- Suwayomi Server.
- A launcher script.

Verify startup, shutdown and persistent storage.

## Task 6 — Approve the architecture

Only after the previous tasks succeed should the complete desktop application be implemented.

---

# 26. Final Architecture Decision

The project should be implemented as:

**A native Rust Linux reading platform with Suwayomi providing the original APK extension ecosystem.**

The core application should own the desktop experience and rendering.

Suwayomi should own the Android extension compatibility and manga-source execution.

Foliate should provide the reference and potential reusable rendering components for ebooks.

Zathura should remain an optional external viewer.

The application should be distributed as a self-contained Type 2 AppImage with a bundled JVM and backend.

The most important engineering principle is separation of concerns:

- Never make the frontend depend on Suwayomi internals.
- Never make the manga renderer depend on EPUB-specific behavior.
- Never make the application depend on Zathura.
- Never reimplement Android compatibility without first exhausting existing solutions.
- Never assume Komikku-specific APK compatibility without testing actual extensions.

The first milestone is not a beautiful reader interface.

It is proving that an existing extension APK can run through Suwayomi on Linux, retrieve a manga chapter, download its pages and deliver them to a native Rust reader.

Once that works, the rest of the project becomes a conventional desktop application development effort rather than an Android compatibility research project.

---

# 27. Research References

## Primary repositories

- Komikku: https://github.com/komikku-app/komikku
- Suwayomi Server: https://github.com/Suwayomi/Suwayomi-Server
- Suwayomi AndroidCompat: https://github.com/Suwayomi/Suwayomi-Server/tree/master/AndroidCompat
- Kototoro: https://github.com/Kototoro-app/Kototoro
- Foliate: https://github.com/johnfactotum/foliate
- foliate-js: https://github.com/johnfactotum/foliate-js
- Zathura: https://pwmt.org/projects/zathura/
- Zathura comic plugin: https://pwmt.org/projects/zathura-cb/

## Technical documentation

- Kototoro extension integration: https://kototoro-app.github.io/Kototoro/architecture/external-extension-integration-guide
- Suwayomi extension installation: https://github.com/Suwayomi/Suwayomi-Server/blob/master/docs/Getting-Extensions.md
- Suwayomi local source: https://github.com/Suwayomi/Suwayomi-Server/blob/master/docs/Local-Source.md
- AppImage packaging: https://docs.appimage.org/packaging-guide/
- AppImage architecture: https://docs.appimage.org/reference/architecture.html

---

# 28. Current capabilities (2026-11-29)

A one-place summary of what the app does today. Details, verification notes and dates are in the implementation-status log below.

## 28.1 Shell and backend

- One GTK4/libadwaita window with tabs: Library, Updates, Browse, Downloads, History, Extensions, Settings, plus a "More" menu (Downloaded only, Incognito mode, Statistics). App ID `io.github.tsukiyo.Tsukiyo`.
- Spawns or reuses the bundled Suwayomi Server (v2.4.2373) on loopback, single-instance lock, readiness wait, SIGTERM → SIGKILL shutdown, stops it on TERM/INT/HUP. Optional basic-auth password and remote access.
- Responsive from 360 px wide upward; one shared narrow breakpoint; toolbars wrap instead of forcing a minimum width.
- Quiet Atelier visual design: Paper (light) and Charcoal (dark) themes following the system, custom accent colour, bundled Geist, Geist Mono and Literata fonts.
- Opens local files passed on the command line (and remembers recent files).

## 28.2 Library, updates and history

- Grid (auto columns, optional cap, cover-only) or list view; unread, downloaded and language badges; continue button (left or right).
- Categories (create, rename, reorder, delete, hide from library, include in updates/downloads, default), hidden entries, merged entries (`md.merged`).
- "Filter & sort" popover: read state, downloaded, source, language, status, tracked/not tracked, SFW/NSFW; sorts by title, unread, recently added, recently read, total/latest chapter, update check, fetch date, random and custom drag-and-drop order, either direction.
- Search syntax with quotes and exclusions; Ctrl+F; selection mode with bulk actions; duplicate check when adding.
- Library update (all, per category, cancel), Updates tab grouped by day and series, "To be updated" list, an inline alert for failed series (retry just those, or migrate), notifications with cover.
- History: one entry per series, grouped by day, search, remove and clear.
- Reading activity (`heatmap.rs`): a year of chapters read by day above the grid. Each day is the higher of the library's own count and the average of the trackers' public logs (AniList, Shikimori; the user is found from a list entry, no token). Logs are cached and refreshed at most every 30 minutes. `md.library.heatmap` turns it off.
- Long jobs report through promise toasts (`toast.rs`, `Ctx::task`): progress, then Retry on failure, Undo after removing series.
- Covers are decoded at display size and shared through a 48 MB cache (`load_cover`); `forget_covers` clears it after an update or a source refresh, because cover URLs don't change when the cover does.
- Statistics page; Downloaded-only mode; Incognito mode (no progress or history writes).

## 28.3 Browse, search and extensions

- Per-source popular / latest / search with dynamic source filters, paging, recent and saved searches, pinned sources, source preferences, bulk add to library.
- Global search across all installed sources (6 requests in flight) and a Feed of latest updates from chosen sources.
- AniList recommendations.
- Extensions: repositories (add, remove, enable/disable), install, update, "Update all", uninstall, install from APK file, 18+ toggle, search, trust and compatibility warnings.
- Migration: search every source in a language, choose what transfers (chapters, categories, tracking, settings), Migrate or Copy, range selection.

## 28.4 Series details

- Cover (viewer, save, copy, panorama covers shown whole), cover-tinted primary button, collapsible description, tag links that open a search, Copy link, Edit info (`md.edit.*`).
- Chapter list with per-series Filter / Sort / Display dialog, scanlator filter, chapter-order toggle, "Continue ch.N" (resumes the saved scroll position), selection mode (read, bookmark, download, delete, mark previous), Download next 1/5/10/25.
- Per-chapter download, bookmark, open with Zathura, export CBZ, reveal in file manager, copy path.
- Per-series reading-mode override; tracking panel (status, score, chapters, start/finish dates, private, refresh, bind); two-way tracker sync.
- Banner + spinner while chapters load from the source, Retry on failure or timeout.

## 28.5 Manga reader

- Modes: Auto (vertical for webtoon strips, remembered per series), single page, double page (cover and spread aware), vertical scroll that appends the next chapter.
- RTL/LTR; fit page (default for single and double page: the whole page or spread fits both width and height), width, height, original; zoom and pan; webtoon width cap; mode, direction and scaling remembered per series.
- **Page flip** (double page, opt-in): spreads turn like book pages with a lifting corner, hover near an outer corner peeks at the next spread, drag a page to turn it by hand (past the spine turns, before it drops back); adjustable duration (150–2000 ms, default 600).
- **Enhance pages** (opt-in, CPU, at decode time): contrast adaptive sharpening (CAS) and Anime4K-style line darkening, each with a strength.
- Display menu: brightness, grayscale, sepia, invert, background (theme, smart page-edge colour, black, gray, white), crop borders, rotate wide pages, split wide pages, keep screen on, save page, copy page.
- Input: tap zones (thirds, L-shape, Kindle-ish, edges, disabled; invertable), middle click hides the bars (remembered), edge hover brings them back, double-click fullscreen, drag/swipe, smooth keyboard scrolling, autoscroll with speed slider, configurable keys (§9.7).
- Chapter navigation can skip read, filtered or duplicate chapters. Animated page transitions (toggle).
- LRU decoded-page cache (default 12) with configurable next/previous preload (default 3/1).
- Progress stored in Suwayomi (page and scroll position); tracker progress pushed after read-state changes; KOReader progress pulled on open and pushed on close.
- Local files: CBZ, ZIP, CBR/RAR (incl. RAR5), CB7, CBT and image directories, natural sort, archive-bomb and dimension guards.

## 28.6 Ebook reader

- EPUB, MOBI, AZW3 and FB2 through vendored foliate-js in WebKitGTK over a private `md://` scheme; book scripts and remote loads blocked by CSP.
- TOC, bookmarks, saved position, font, font size, line height, width, theme, paginated or scrolled flow.

## 28.7 Settings and sync

- Sections: General (appearance), Library, Reader, Tracking, Data, Server.
- Trackers (MyAnimeList, AniList, Kitsu, MangaUpdates and others Suwayomi offers), picked and connected in place (`picker.rs`), with OAuth via a loopback callback or username/password.
- SyncYomi sync with "Sync now"; KOReader sync (account, conflict strategy); OPDS.
- Backup and restore (validated first, lists missing sources and trackers; restores Komikku/Mihon backups), automatic backups.
- Server settings table: library update restrictions and metadata refresh, download options (CBZ, auto-download limit, re-uploads), network (KCEF, FlareSolverr, SOCKS proxy), local source folder, debug logs, clear cookies, optional server update check, reset, password protection.
- Cache clearing and a redacted diagnostics export.

## 28.8 Packaging and tooling

- `packaging/appimage/build.sh` builds a ~294 MB Type 2 AppImage with the bundled JRE and Suwayomi; `docker-build.sh` for an Ubuntu 24.04 baseline (not yet run).
- `scripts/download-backend.sh` (pinned backend + JRE), `scripts/run-backend.sh` (backend alone), `scripts/install-desktop.sh` (build the AppImage and install a per-user launcher).
- Unit tests across 12 modules (`cargo test`); `tests/backend/compat.py` extension compatibility check (results stay local in a git-ignored `*-report.md`). Dev hooks: `MD_SIZE=WxH`, `MD_MEASURE=1`, reader dev actions `key:<name>` / `drag:<dx>:<dy>`.

## 28.9 Actual repository layout

```text
src/         main (shell, tabs, More menu), backend (process + GraphQL), config (config.toml, prefs, keymap),
             library, updates, browse, search (global search, feed), details, chapters (filter/sort/display),
             migrate, downloads, history, extensions, settings, stats, oauth, reader (manga), pages (archives),
             ebook (foliate-js bridge), theme
resources/   style.css, fonts/, foliate-js/ (vendored), reader/ (reader.html, bridge.js)
packaging/   appimage/ (AppRun, build.sh, docker-build.sh, desktop entry, icon)
scripts/     download-backend.sh, run-backend.sh, install-desktop.sh
tests/       backend/compat.py
docs/        SPEC.md, TODO.md (planned AI upscaling)
```

## 28.10 Planned

- AI super-resolution upscaling for manga and manhwa (ncnn-vulkan Real-CUGAN / Real-ESRGAN / waifu2x first). Design in `docs/TODO.md`.

---

## Implementation status (2026-11-26, updated through 2026-11-29)

Implemented in `src/` (single crate, about 3.9k lines at first, ~12.6k now) and verified against Suwayomi v2.4.2373:

- **Backend.** Spawn or reuse the backend, flock single instance, loopback bind, readiness wait, SIGTERM shutdown with a SIGKILL fallback, and the backend is stopped when the app gets TERM/INT/HUP (§6.1). `config.toml` sets port, `remote_access` and `jvm_max_heap` (§6.2).
- **Library.** Grid and list views, categories, source, language and read-state filters, hidden manga, sorting, search, library update (§8).
- **Browse.** Per-source popular/latest/search, dynamic source filters, paging, recent searches (§8.4).
- **Details.** Library toggle, categories, trackers, bulk download and mark actions, chapter list with download, bookmark, Zathura, export CBZ, reveal and copy-path actions (§8.3, §11, §13).
- **Manga reader.** Single, double (cover and spread aware) and vertical webtoon modes; RTL/LTR; fit page/width/height/original with zoom and pan; LRU cache plus preloading; click zones; configurable keys (`shortcuts.toml`); progress stored in the backend (§9).
- **Local files.** CBZ, ZIP, CBR/RAR (incl. RAR5), CB7 and CBT (via the system libarchive), and image directories with natural sort and archive-bomb and dimension guards (§9.2, §16.4).
- **Ebooks.** EPUB, MOBI, AZW3 and FB2 via vendored foliate-js in WebKitGTK over a private `md://` scheme. Book scripts and remote loads are blocked by CSP. TOC, bookmarks, position, font, spacing, theme and layout (§10).
- **Other screens.** Downloads (queue, retry, reorder, disk usage), History, Extensions (repositories, install/update/uninstall, warnings), and Settings (reader defaults, categories, trackers, backend settings, backup/restore, cache, redacted diagnostics export) (§13, §14, §16.5).
- **Trackers.** OAuth login completes automatically through a loopback callback, and progress is pushed with `trackProgress` after read-state changes. Verified with a real AniList account (§9.9, OBJ-11).
- **UX pass (2026-11-26).**
  - Reader: continuous vertical reading appends the next chapter, with "End of the series · no next chapter" at the end of the series. Autoscroll (A; `,`/`.` change speed) has a speed slider. "Auto" reading mode switches to vertical for webtoon strips and remembers it per series. Fit and direction controls hide in vertical mode. Chapter navigation moved to labeled bottom-bar buttons, so Back stands alone.
  - Details: a Tracking panel edits tracker status, score and chapters read, or binds a tracker. There is a per-series reading-mode override, a chapter-order toggle, "Continue ch.N", and Esc for back.
  - Library: sort direction toggle and Ctrl+F.
- **Komikku chapter parity (2026-11-27).** `src/chapters.rs`: a per-series Filter / Sort / Display dialog with these parts:
  - Filters: downloaded, unread and bookmarked (any / only / exclude), plus a scanlator filter.
  - Sort: source, number, upload date or alphabetical, with a direction.
  - Display: source title or chapter number.
  - "Set as default" copies the settings to global prefs.

  The reader follows that order. Settings → Reader adds "Skip read", "Skip filtered" (on by default) and "Skip duplicate chapters". The details page adds chapter selection mode (bulk read, bookmark, download, delete, mark previous), Download next 1/5/10/25, and "Mark previous as read". Migration searches every source in a language, lets the user choose what to transfer (chapters, categories, tracking, settings), and offers Migrate or Copy.
- **Komikku / backend parity (2026-11-27, second pass).** Every Suwayomi capability that has a Komikku counterpart now has UI:
  - Settings: a table of server settings in `settings.rs`, covering library update restrictions and metadata refresh, download options (CBZ, auto-download limit, re-uploads), automatic backups, network (KCEF, FlareSolverr, SOCKS proxy), SyncYomi sync with "Sync now", KOReader sync (account and conflict strategies), OPDS, local source folder, debug logs, clear cookies, server update check and reset. Categories can be reordered and set to be included in updates or downloads, or as the default. A restore first validates the backup and lists missing sources and trackers.
  - Library: new sorts (total chapters, latest chapter, last update check, chapter fetch date, random). Also "Update this category", "Cancel library update", "Open random entry", unread/downloaded/language badges, a cover-only grid and a continue-button toggle.
  - Main menu (Komikku "More"): Downloaded-only mode (library and chapter lists), Incognito mode (no progress or history writes), and Statistics (`stats.rs`).
  - Details: Edit info (title, author, artist, genres, status and description, stored as `md.edit.*` manga meta), a cover viewer with save and copy, genre tags that open a search, and Copy link. Tracking adds start and finish dates, a private flag and refresh from the tracker (`fetchTrack`).
  - Reader: a display popover with brightness, grayscale, sepia, invert and background color, plus save page, copy page and keep screen on (idle inhibit). KOReader progress is pulled when a chapter opens (the "Ask" strategy prompts) and pushed when the reader closes.
  - History: one entry per series, grouped by day, with search, remove and clear. Suwayomi can't reset `lastReadAt`, so these hide entries up to a timestamp instead.
  - Extensions: "Update all" and installing from an APK file.

  - Server password protection (basic auth): enabled from Settings → Advanced. The app keeps the credentials in `config.toml` (mode 600) and sends them on every backend request, including covers and pages, but never to an extension's own URLs. Verified live: without the header the backend refuses requests, and with it everything works.
  - Duplicate check: adding an entry warns when the library already holds one with the same title, offering Cancel, Show existing or Add anyway.

  Komikku README checklist (all 71 bullets, checked 2026-11-27). ✓ = done, ≈ = done as an equivalent, ✗ = not possible, — = Android-only or not applicable.

  | # | Komikku feature | Tsukiyo |
  |---|---|---|
  | K1 | Suggestions (source's related entries) | ≈ AniList recommendations (Suwayomi doesn't expose source "related" lists) |
  | K2 | Hidden categories | ✓ category option "Hide from library" |
  | K3 | Theme colour from cover | ✓ the details page's primary button takes the cover's dominant colour |
  | K4 | Custom app theme palettes | ✓ two themes plus a custom accent colour (Settings → Appearance) |
  | K5 | Bulk favourite | ✓ Browse selection mode |
  | K6 | Source and language indicators in library | ✓ language badge, source in list view and filters |
  | K7 | Feed from all sources | ✓ |
  | K8 | Fast browsing for big libraries | — (desktop, data already local) |
  | K9 | Grouped Updates tab | ✓ grouped by day and series |
  | K10 | Update notification with cover | ✓ |
  | K11 | Two-way tracker sync | ✓ refreshing a series pulls tracker progress and marks chapters read; when a library update finishes (Update all, or the backend's schedule), every tracked library series does the same, one per second for rate limits. The tracker is the source of truth for progress: chapters up to its last read number are marked read (a tracker at 0 marks nothing); chapters read locally beyond it are left alone. |
  | K12 | Saved-search chips | ✓ |
  | K13 | Panorama cover | ✓ wide covers shown whole |
  | K14 | Merge several library entries | ✓ client-side (`md.merged` meta, combined chapter list) |
  | K15 | Range selection in migration | ✓ selection mode (range select) feeds migration |
  | K16 | Enable/disable repos | ✓ client-side switch per repository |
  | K17 | Update error screen + migrate | ✓ |
  | K18 | To-be-updated screen | ✓ Updates → "To be updated" |
  | K19 | Source search and NSFW filter | ✓ Extensions 18+ toggle and search; library SFW/NSFW filter |
  | K20 | Feed backup/sync/reorder | ≈ feed lives in app prefs, so it's in backups and sync; no reordering |
  | K21 | Long-press add/remove everywhere | ✓ |
  | K22 | Dock resume button left/right | ✓ |
  | K23 | Progress banner (sync/restore/update) | ✓ |
  | K24 | Auto-install app updates | — (the AppImage is updated by the user or AppImageLauncher) |
  | K25 | Refresh interval for downloaded storage | — (the backend owns storage) |
  | K26–28 | Includes SY, kept up to date, more themes and UI | see the SY rows |
  | M1–M9 | Mihon: online and local reading, configurable reader, trackers, categories, light/dark themes, scheduled updates, backups, continue button | ✓ all |
  | SY1 | Feed tab | ✓ |
  | SY2 | Automatic webtoon detection | ✓ "Auto" mode |
  | SY3 | Recommendations (MAL/AniList) | ✓ AniList |
  | SY4 | Lewd filter | ✓ |
  | SY5–6 | Tracking filter / search by tracking | ✓ Tracked / Not tracked filters |
  | SY7 | Custom source categories | ≈ pinned sources |
  | SY8–9 | Edit info; cover view, save and share | ✓ |
  | SY10 | Dynamic categories | ≈ source, language and status filters |
  | SY11 | Smart background | ✓ |
  | SY12 | Force-disable webtoon zoom | — (zoom is keyboard-only here) |
  | SY13, SY26, CS1 | E-Hentai/ExHentai features and custom source | ✗ Suwayomi runs only standard extensions |
  | SY14 | Quick clean titles | ≈ Edit info |
  | SY15–19 | Migration, saved searches, autoscroll, preloading, cache size | ✓ |
  | SY20 | Batch import of sources | ≈ repositories and bulk "Update all" |
  | SY21 | Advanced source settings | ✓ source preferences |
  | SY22 | Tag click → search | ✓ (global search) |
  | SY23 | Merge copies of a manga | ✓ (see K14) |
  | SY24 | Drag-and-drop library order | ✓ "Custom" sort: drag a cover onto another |
  | SY25 | Library search engine (exclude, quotes) | ✓ |
  | SY27–28, X1–5 | Extension-specific enhancements (MangaDex, NHentai…) | ✗ need Komikku's in-app source code, which Suwayomi doesn't run |

  KOReader sync, tested against a stand-in kosync server: login, logout and push work. On pull, the bundled backend (v2.4.2373) fetches the remote progress but never reports a conflict or applies remote progress ("Ask" or "Use remote progress"), even when upstream master's rules say it should. The app's prompt is wired to the `syncConflict` field and will work once a backend version returns it.

  Also beyond Komikku, because the backend supports it: SyncYomi, KOReader sync, OPDS settings, server password, SOCKS proxy, FlareSolverr.

- **UX declutter (2026-11-27).**
  - Details: the description collapses to a 3-line preview with More/Less. Markdown links and runs of blank lines are tidied. Tags are one wrapping line of links (`theme:magic` → "Magic", duplicates dropped), showing the first 8 then "+N more". Tracker panels start folded. Together these put the chapter list on the first screen.
  - Library: one toolbar row. Filters, source, language and sort moved into a "Filter & sort" popover whose label counts the active filters. The search syntax moved to a tooltip.
  - Settings: split into sections (General, Library, Reader, Tracking, Data, Server) instead of one long scroll.
  - Fixes:
    - Thumbnails in Updates, migration, recommendations and extensions use a fixed-size helper (`thumb`). A bare Picture grew to full cover size whenever its row had room.
    - The hidden library selection bar no longer sets the window's minimum width.
- **Responsiveness and reader input (2026-11-27).** Every screen was checked from 360 px wide up to 2560×1000. Narrow widths were tested on Broadway; wide and tall shapes used real Hyprland windows, floated and resized by PID. No screen forces a minimum window width or panics. The dev hooks `MD_SIZE=WxH` and `MD_MEASURE=1` print the widgets wider than the window.
  - Toolbars wrap (`wrap_bar`) instead of setting a minimum width. Hidden bulk-action bars scroll.
  - One shared narrow breakpoint (`narrow()`) exists because a window applies only one breakpoint at a time. Library stacks its search above the controls, and Settings switches to icon tabs.
  - Pages that are rebuilt (details, reader) use a breakpoint bin around the whole page (`narrow_bin`). Details then puts the cover above the info, and the reader shortens its chapter buttons.
  - The reader's mode, scaling and direction controls moved into the display popover, so the header fits any width.
  - Reader scaling defaulted to **Fit width** here; since 2026-11-29 the default is **Fit page**, so single and double pages are never cut off (selectable in the reader and Settings). Webtoon mode fills the window width by default; Settings → Reader has an optional cap, and +/− adjust it.
  - Webtoon page heights follow the column's real width, re-checked every frame, so tiling resizes never letterbox the strip.
  - Input: ↓/↑ (or j/k) scroll smoothly by about a sixth of the screen and turn the page at a page's edge. Space and Page Up/Down move a full screen. ←/→ and a horizontal swipe turn the page straight away. A mouse drag scrolls webtoon chapters, and in paged modes it pans a zoomed page. Scroll steps are ignored while a chapter's saved position is still being restored, so an early key press can no longer pull in the next chapter.
  - Verified on real windows. The test page had a red frame, and each mode was measured at 360×900, 700×1000, 1600×1000, 2560×600 and 1000×400:
    - Fit width spans the full window width at every shape.
    - Fit page shows the whole page, centred.
    - Fit height fills the view height exactly.
    - A saved per-series scaling choice still overrides the Fit width default.
  - Drag and swipe were checked by emitting real gesture signals (dev action `drag:<dx>:<dy>`). The default key bindings have a unit test.
  - Real input, checked on a floated test window with a uinput absolute pointer and `wtype`. A physical drag scrolls the webtoon strip 1:1 with the offsets GTK delivers, and real ↓/↑ presses step about 118 px. Both drag handlers now also apply the final offset on drag-end. A saved per-series scaling choice is honoured for every mode (width, page, height, original). Paged-mode keys and swipes were run through the reader's real key controller and drag gesture (dev actions `key:<name>` and `drag:<dx>:<dy>`) in a real window: →/← turn one page immediately even on a tall Fit width page, ↓ scrolls within it, and swipes turn the page.
  - The webtoon strip spans the full window width at all five shapes, measured at 30%, 50% and 70% of the height. Every tab and the details page were reviewed visually at 360×900, 1000×400 and 2560×600 on real windows.
  - Cover grids default to as many columns as fit: 14 at 2560 px instead of GTK's default 7 (Browse) or the old fixed 10 (Library). Settings → Library still caps them, with 0 meaning auto.
  - Icon buttons in wrapping toolbars are grouped (`icon_group`), so narrow tiles use fewer rows. Search fields keep a usable minimum width.
  - The Settings server-update check asks GitHub, which rate-limits it (HTTP 403). It's now optional; before, it failed the whole request and showed an error toast at startup. Debug builds also print every error toast to stderr.
- **Page flip, page enhancement and key changes (2026-11-29).**
  - Double-page "Page flip" (Settings → Reader or display menu): a `Fold` sheet over the spine animated with `adw::TimedAnimation`, the corner rising mid-turn and the new facing page printed on its back. Hovering within 64 px of an outer corner peeks (lift up to 34 px). Dragging a page turns it when released past the spine, otherwise it settles back. Only used when both spreads are two pages that fit the view; otherwise a plain swap. Duration `md.reader.page_flip_ms` (default 600).
  - "Enhance pages": CPU CAS sharpening plus Anime4K-style line darkening applied in the decode worker after crop/rotate (`md.reader.enhance`, `_sharpen` default 50%, `_darken` default 30%).
  - Resizing rescales the pan offset so a zoomed page keeps its position.
  - `P` now plays/pauses autoscroll (with `A`); previous chapter is `[` only.
- **AppImage.** `packaging/appimage/build.sh` produces a 294 MB Type 2 AppImage. Verified on the host (Arch, glibc 2.44):
  - The backend starts from the bundled JRE inside the image mount, with no system Java.
  - Data goes to `~/.local/share/tsukiyo`.
  - A file argument opens the EPUB in the bundled WebKitGTK (the helper-path patch works) with book scripts blocked.
  - Quitting stops the backend and unmounts the image.

  linuxdeploy-plugin-gtk is replaced by a direct schema install, because it breaks on GTK ≥ 4.20. The build finishes with no appimagetool warnings (permissions, `.DirIcon`). The Ubuntu 24.04 baseline build (`docker-build.sh`) has not been run.

- **Visual design (redesign started 2026-11-29).** The app follows the Quiet Atelier design system (claude.ai artifact `TUXv5d9jQ4Pzro4cutgafG`), replacing Inkwright. `src/theme.rs` holds both themes, Paper (light) and Charcoal (dark), which follow the system by default. They are generated from the Color board's tokens and exposed as libadwaita CSS variables and `@define-color` names (`qa_*`). `resources/style.css` applies the component rules:
  - Paper, not glass: warm matte grounds, no pure white or black.
  - One quiet accent (Prussian blue) for the primary action, progress and focus (2 px ring, keyboard only).
  - Hairline rules instead of boxes; shadows (rule + soft shade) only on popovers, menus, toasts and the reader's floating bars.
  - 8 px buttons and fields (36 px high), 12 px cards and popovers, 6 px chips and badges, 3 px covers with a faint inner edge.
  - 120–200 ms cross-fades, no slides.
  - Literata for titles, folios and chapter numbers; Geist for the interface; Geist Mono for code. All three are bundled and registered with fontconfig, with no network use.

  Done (checked against every board of the canvas: Overview, Color, Typography, Space/shape/motion, Components, GTK tokens, Library, Reader):
  - Header: brand mark, text section tabs (34 px, current one in the well) with an unread-updates count pill after "Updates"; Settings is a gear that opens its own page. Below 780 sp the tabs move to the bottom bar (which shows the same count as a badge).
  - Library: "Continue reading" cards; category chips with counts (shown when the library has categories); cover tiles with monogram placeholder, progress rule, title and "Ch. 48 · 12 unread"; hover puts the tile in the well; 32 px page margin (16 when narrow), 24 / 20 px cover gaps; a segmented Grid / List control and a "Ctrl F" hint in the search field, as on the Library board.
  - Details: status pill tinted by meaning (Ongoing sage, On hiatus ochre, Cancelled brick), outlined tag chips that open a search, the cover-tinted primary button pulled toward the Prussian accent and muted.
  - Chapter rows: 56 px, Geist 13/600 number column, read rows in Text 2, the chapter in progress in accent-soft with an accent number and italic folio, a sage downloaded mark.
  - Reader: floating raised bars capped at 920 px and centred, a mode chip ("Double · Right to left"), an italic folio page count. Surfaces Paper, Lamp, Charcoal, Blackout: the bars take Charcoal materials over dark surfaces and Paper over light ones, dark surfaces dim the page to 86% and Lamp warms it.
  - Motion: page settle is a 200 ms ease-out fade (--t-page). Adw animations jump to their end when the desktop turns animations off, so reduced motion gets a plain swap, and so does page flip. Measured on a downloaded chapter: opacity 0.73 at 60 ms and 1.00 by 300 ms with animations on, 1.00 throughout with them off (`MD_NO_ANIM=1`, the same `gtk-enable-animations` setting the desktop changes); the page-flip fold is still running at 300 ms of its 600 ms turn with animations on and never appears with them off.
  - Settings: a section sidebar beside the page on wide windows (hairline between), compact icon tabs when narrow; "Tracking & sync" is now "Tracking" so no tab label truncates. The page is rebuilt on each open, so it uses a breakpoint bin rather than the shared window breakpoint.
  - Extensions: 18+, obsolete and update status as tinted pills instead of subtitle text; "Update all (N)" is the view's one primary action (disabled when nothing is pending), row actions are compact secondary buttons, Uninstall is flat.
  - Browse: segmented Sources / Global search / Feed control at the page's left margin, 32 px margins (16 narrow), tiles say "In library" as their meta line instead of a heart badge.
  - Downloads, History: 32×48 covers on rows, failures in brick with a text Retry, an empty-queue row. Updates, History, Downloads, Extensions and Settings group headings use the caps section label.
  - Terminal-style stamps from Inkwright (`[OK]`, `[ERR]`, `[IDLE]`, `[WARN]`, `[END]`) replaced with plain words, including the OAuth callback page.
  - Segmented controls (stack switchers), banners (well), toasts (10 px, accent action), menus and popovers follow the Components board.
  - Ebook themes recoloured to Paper, Charcoal and Lamp.
  - Narrow widths: every tab checked at 400 px on Broadway (`MD_MEASURE=1` reports nothing wider than the window), and the header checked at 790 px on a floating window.
  - Second pass (2026-12-11), against the Components, Layout and Library boards: buttons pad 16 px (large `.pill` 44 px / 22 px), flat text buttons read in Text, chips and segmented options pad 12 px, menu rows take 8 px corners, fields pad 12 px with an accent border plus a 2 px accent-soft ring on focus, dropdowns are drawn as fields (view fill, edge hairline), switches are 40×22 with an edge-coloured off track, toasts pad 16/8. Page margin is 32 px (16 when narrow) everywhere through `page_margins()`: list columns, Library, Browse, Global search and Feed. Below the narrow breakpoint the window gets a `narrow` class and controls grow to 44 px touch targets. The hidden category dropdown no longer holds a toolbar slot. Checked with the ui-ux-pro-max UX rules (touch spacing, focus, icon labels, destructive confirmation, empty states): toolbar icon clusters are separate targets 4 px apart (8 when narrow) instead of a linked strip; every destructive action now confirms through `confirm()` (Uninstall extension, Clear queue, Delete download from Details or Downloads, bulk Delete downloads); the remaining icon-only buttons got tooltips. Screens checked with screenshots: Library (wide and 420 px), Browse (Sources, Global search, Feed), Details, Updates, Downloads, History, Extensions, every Settings section (General, Library, Reader, Tracking, Data, Server; also at about 620 px), the manga reader in single, double (right-to-left spread) and vertical modes, and the ebook reader. Fixes from that pass: empty-state titles now use Title 1 (the old selector no longer matched libadwaita 1.10); the Feed bar no longer reserves a slot for its empty status label; the ebook position reads as a folio; a chapter or file that fails to open shows "Chapter couldn't open" with the reason and Retry instead of a spinner that never ends, and no placeholder says "Page 1 of 0". Dev hooks: `MD_SETTINGS=<n>` (Settings section), `MD_BROWSE=sources|global|feed`.

  - Ebooks read in Literata by default: the WebKit web process can't see fonts registered in the app process, so `md://app/fonts/` serves the two bundled Literata files (nothing else) and the book stylesheet loads them with `@font-face`. Checked with a test EPUB on a machine without Literata installed (system serif is Noto Serif): the text renders in Literata, including its "Th" ligature and italic.

Deviations from the original text, all chosen to cut code:

- No frontend SQLite. See ADR-008.
- No Relm4. See ADR-004.
- `ureq` instead of `reqwest`, because backend traffic is loopback (no tokio). TLS (rustls) is used only for the opt-in AniList recommendations.
- GraphQL results are kept as `serde_json::Value` rather than generated types.
- One crate instead of the §24 workspace.

Not done or not verified:

- Clean-distro tests (§20.4).
- AVIF beyond what GTK decodes, and PDF rendering, which is delegated to Zathura. RAR5 has no sample-file test (no RAR encoder here); it relies on libarchive 3.8 support.
- Cloudflare challenge solving: no tested source triggered one. WebView-dependent sources work through KCEF.
- Komikku-specific extensions: none exist yet. A real Komikku backup restores fully into Suwayomi, and 164/165 entries resolve to standard Mihon/Tachiyomi extensions.
- The download screen polls instead of using the GraphQL subscription.

## Research status

The general architecture is supported by existing upstream projects.

The following remain mandatory implementation-time verification items:

1. Exact compatibility between Komikku APKs and Suwayomi AndroidCompat.
2. Current GraphQL schema and operation mapping.
3. Exact backend process lifecycle and shutdown behavior.
4. foliate-js integration inside the selected GTK/WebKit architecture.
5. AppImage portability across the target distribution baseline.
6. Actual runtime RAM, startup and image-rendering benchmarks.

These should be resolved in Phase 0 before committing to the full implementation.
