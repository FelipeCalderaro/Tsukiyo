# TODO

## AI-style upscaling (manga and manhwa)

Status: not started. The reader already has CPU page enhancement (CAS sharpening + Anime4K-style line darkening,
`Enhance` in `src/reader.rs`). It improves edges but adds no detail. This item is the missing piece: real
super-resolution of pages that are shown larger than their source resolution.

### Goal

Pages that are displayed bigger than they were scanned should look clean at the displayed size instead of blurry or blocky:

- **Manga**: black-and-white, screentone-heavy, often low-resolution scans (~800–1100 px wide), read in single or
  double page. Needs line-preserving upscaling with mild denoising/deblocking. Screentones must not turn into mush or
  moiré.
- **Manhwa / webtoons**: colour, delivered as long vertical strips (typically ~690–800 px wide, often
  sliced into chunks several thousand px tall), read in vertical scroll mode at full window width. They are almost
  always upscaled on screen (a 720 px strip on a 1440 px wide or HiDPI window). Needs colour-faithful upscaling with no
  seams where the strip's slices meet.

### When to upscale (don't do it blindly)

Upscale only when it helps, and only as far as needed:

- Target width = the width the page actually gets on screen × the monitor's scale factor (`widget.scale_factor()`).
  - Paged modes: scale from `PageView::layout()`.
  - Vertical mode: `R::column_width()`.
- If source width ≥ target width, skip. Most pages in fit-page on a 1080p screen get downscaled, and upscaling them
  is wasted work.
- Pick the model's integer scale (2× or 4×) as the smallest one that reaches the target, then let the renderer
  downscale the rest. Never go past 4×.
- Re-evaluate on resize only when the needed scale *step* changes (e.g. 2× → 4×), not on every pixel of resize.

This also keeps memory sane. Unbounded 2× of a manhwa slice is 1440×24000×4 B ≈ 138 MB, and the reader's decoded-page
cache holds `md.reader.cache_pages` (default 12) entries.

### Backend options

| Option | What it is | Pros | Cons |
|---|---|---|---|
| **A. ncnn-vulkan CLIs** (recommended first step) | `realcugan-ncnn-vulkan`, `realesrgan-ncnn-vulkan`, `waifu2x-ncnn-vulkan`: standalone binaries + model files, run as subprocesses | Proven anime/manga models; Vulkan on any vendor GPU (incl. AMD/Intel); no Rust ML deps; easy to bundle in the AppImage | Process spawn + file round-trip per page; one more set of binaries to ship and update |
| B. ONNX Runtime in-process (`ort` crate) | Same models exported to ONNX | No temp files, can keep a session warm; tiling under our control | Large native dependency; GPU needs CUDA/ROCm/DirectML-style providers (Vulkan support is weak); AppImage size |
| C. MPV-style GLSL shaders (Anime4K) on the GPU | Port the mpv `//!HOOK` shader runtime: parse passes, `//!BIND`/`//!SAVE`/`//!WIDTH` expressions, run in an offscreen GL context (`gdk::GLContext` → FBO → `gdk::GLTexture`) | Real-time; users could drop in any mpv shader pack | Must build the multi-pass hook runtime ourselves. GTK's own shader node (`GskGLShader`) is deprecated and not run by current renderers, so this would be a separate GL pipeline. Anime4K's CNN shaders are tuned for video, not static scans |

Recommendation: **A first** (best quality per effort, works offline on downloaded chapters). Keep **C** as a later
"real-time" mode if the subprocess latency proves annoying.

### Models (all permissively licensed: MIT/BSD-3)

- **Real-CUGAN** (MIT): best default for both manga and manhwa. Has 2×/3×/4× and denoise levels (-1…3, "conservative"
  mode). Good on colour webtoon art; with low denoise it respects screentones.
- **Real-ESRGAN `realesr-animevideov3` / `RealESRGAN_x4plus_anime_6B`** (BSD-3): strong on colour manhwa. Can
  over-smooth screentones in B/W manga.
- **waifu2x (cunet / upconv_7)** (MIT): conservative, fast, good for B/W manga denoise + 2×.

Suggested presets:
- "Manga (B/W)": Real-CUGAN 2× conservative, or waifu2x 2× with denoise 1.
- "Manhwa (colour)": Real-CUGAN 2× with denoise 1, or Real-ESRGAN anime 4×.
- "Off". This is the default.

Detect B/W vs colour per page cheaply (saturation histogram on a downsampled copy), so a series' colour pages
(covers, inserts) get the colour preset automatically.

### Long strips (manhwa) specifics

- **Tiling**: the ncnn tools tile internally (`-t` tile size). For in-process backends, process overlapping tiles
  (e.g. 512 px with 16–32 px overlap) and blend the overlap, so VRAM use is bounded regardless of strip height.
- **Seams between slices**: sources slice one long image into chunks. Upscaling each chunk alone can produce a visible
  line at the joins. Process with a context band: append the top ~32 px of the next slice (and the previous slice's
  bottom) before upscaling, then crop it back off.
- **GPU texture limits**: a 4× strip can exceed the GPU's maximum texture size (often 16384 px). Verify how GSK
  handles oversize textures on the current GTK. If needed, split the upscaled page into several textures stacked in the
  vertical column.
- **Scroll stability**: vertical mode sizes pages as column width × source aspect (`R::set_vpic`). Upscaling keeps the
  aspect, so swapping the upscaled texture in must not shift layout. Keep it that way: never change the aspect, e.g.
  by cropping, at this stage.

### Pipeline integration

- Stage order in `R::request()` (worker thread): decode → `process()` (crop/rotate) → **upscale** → `enhance()`
  (sharpen after upscaling, not before).
- Show the original first, then swap in the upscaled texture when ready, as with progressive loading. The reader must
  never block on the upscaler.
  - Priority: current page(s) first, then the preload window (`md.reader.preload_next/prev`).
  - Cancel jobs for pages scrolled far away (reuse the reader's `generation` counter).
- **Disk cache**: `cache_dir()/upscaled/<sha256(source bytes)>-<model>-<scale>-<denoise>.png` (or WebP/AVIF to save
  space). Size-capped with LRU eviction, and a setting to clear it.
  - Downloaded chapters could optionally be pre-upscaled in the background after download (Downloads screen action /
  per-series toggle).
- Concurrency: one upscale job at a time per GPU; a queue on its own worker. Don't hold one of the `gio` blocking-pool
  threads per job.
- Respect `texture()`'s dimension guard (SPEC §16.4) on the upscaler's *output* too.

### Settings / UI

- Settings → Reader: "AI upscaling": Off / Manga / Manhwa / Auto (B/W vs colour per page); model; max scale (2×/4×);
  denoise level; disk-cache size + "Clear".
- Display menu: quick toggle + preset, like "Enhance pages".
- Per-series override in series meta (`md.upscale`), same pattern as reading mode/direction.
- Status: a subtle indicator while the current page is being upscaled; a toast once if no Vulkan device is found
  (fall back to Off).

### Packaging

- Bundle the chosen ncnn binary + models under `runtime/upscale/` in the AppImage (fetched by a pinned, checksum-
  verified script like `scripts/download-backend.sh`). Models are tens of MB; consider downloading them on first enable
  instead of bundling, as is done for the WebView runtime.
- Check that the Vulkan loader + ICDs from the host are used (don't bundle `libvulkan` drivers).
- Update `LICENSE-THIRD-PARTY.md` with each model/binary's license.

### Acceptance criteria

- A typical 720 px manhwa strip in a 1440 px column looks visibly sharper than bilinear. No seams at slice joins, no
  scroll jumps when the upscaled texture swaps in.
- B/W manga screentones stay intact (no moiré/mush) with the Manga preset.
- Turning pages never waits on the upscaler. Pages appear immediately and are upgraded in place.
- With upscaling Off, there is zero added cost (no process spawned, no extra memory).
- Works without any GPU: detected up front, falls back to Off with one clear message.
- Memory stays bounded on 100+ slice webtoon chapters. Upscaled images live in the disk cache; the in-memory cache
  holds only what's on or near screen.

### Open questions

- Is subprocess latency per page acceptable? Measure realcugan-ncnn-vulkan 2× on a ~720×10000 slice on an iGPU and a
  discrete GPU before committing to option A.
- Bundle models vs download on demand (AppImage size vs offline first-run).
- Should upscaling also apply to the page-flip and double-page views (more pixels per frame) or only when the page is
  actually shown above its native size? The "when to upscale" rule suggests the latter covers it.
