mod alert;
mod backend;
#[cfg(test)]
mod bench;
mod browse;
mod config;
mod chapters;
mod details;
mod downloads;
mod ebook;
mod extensions;
mod heatmap;
mod history;
mod library;
mod migrate;
mod oauth;
mod pages;
mod picker;
mod reader;
mod search;
mod settings;
mod stats;
mod theme;
mod toast;
mod updates;

use adw::prelude::*;
use backend::{Backend, Client, Result};
use gtk::{gdk, gio, glib};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

pub const APP_ID: &str = "io.github.tsukiyo.Tsukiyo";
/// Komikku "More" toggles (global prefs).
pub const INCOGNITO: &str = "md.incognito";
pub const DOWNLOADED_ONLY: &str = "md.downloaded_only";

/// Shared handles every screen needs. Cheap to clone.
#[derive(Clone)]
pub struct Ctx {
    pub client: Client,
    pub window: adw::ApplicationWindow,
    pub nav: adw::NavigationView,
    toasts: adw::ToastOverlay,
    /// Promise toasts (`Ctx::task`).
    tasks: gtk::Box,
    /// App preferences, persisted in Suwayomi global meta (ADR-008).
    prefs: Rc<RefCell<HashMap<String, String>>>,
    pub keys: Rc<config::Keymap>,
}

impl Ctx {
    pub fn toast(&self, msg: impl AsRef<str>) {
        let t = adw::Toast::new(&glib::markup_escape_text(msg.as_ref()));
        t.set_timeout(5);
        self.toasts.add_toast(t);
    }

    /// Run `f` on a worker thread with a client, hand the result back on the GTK thread; errors become toasts.
    pub fn run<T: Send + 'static>(&self, f: impl FnOnce(Client) -> Result<T> + Send + 'static, ok: impl FnOnce(T) + 'static) {
        self.run_or(f, ok, |_| ());
    }

    /// Like `run`, plus `err` for cleanup after the error toast.
    pub fn run_or<T: Send + 'static>(&self, f: impl FnOnce(Client) -> Result<T> + Send + 'static, ok: impl FnOnce(T) + 'static, err: impl FnOnce(String) + 'static) {
        let (c, ctx) = (self.client.clone(), self.clone());
        glib::spawn_future_local(async move {
            let msg = match gio::spawn_blocking(move || f(c)).await {
                Ok(Ok(v)) => return ok(v),
                Ok(Err(e)) => e.to_string(),
                Err(_) => "internal error: worker panicked".to_string(),
            };
            #[cfg(debug_assertions)]
            eprintln!("toast error: {msg}");
            ctx.toast(&msg);
            err(msg);
        });
    }

    pub fn pref(&self, key: &str, default: &str) -> String {
        self.prefs.borrow().get(key).cloned().unwrap_or_else(|| default.to_string())
    }

    pub fn pref_n(&self, key: &str, default: usize) -> usize {
        self.pref(key, "").parse().unwrap_or(default)
    }

    pub fn set_pref(&self, key: &str, value: &str) {
        self.prefs.borrow_mut().insert(key.into(), value.into());
        let (k, v) = (key.to_string(), value.to_string());
        self.run(move |c| c.gql("mutation($k:String!,$v:String!){setGlobalMeta(input:{meta:{key:$k,value:$v}}){clientMutationId}}", json!({"k": k, "v": v})), |_| ());
    }
}

pub fn cache_dir() -> PathBuf {
    glib::user_cache_dir().join("tsukiyo")
}

/// Decode image bytes after checking dimensions (SPEC §16.4: validate before allocating).
pub fn texture(bytes: Vec<u8>) -> Result<gdk::Texture> {
    let size = imagesize::blob_size(&bytes).map_err(|e| format!("unrecognised image: {e}"))?;
    let (w, h) = (size.width as u64, size.height as u64);
    if w == 0 || h == 0 || w > 65535 || h > 65535 || w * h > 200_000_000 {
        return Err(format!("refusing {w}x{h} image").into());
    }
    Ok(gdk::Texture::from_bytes(&glib::Bytes::from_owned(bytes))?)
}

/// Decoded covers kept for reuse, least recently used first. Screens rebuild their tiles on every search keystroke and
/// visit; this is what makes that free.
/// ponytail: linear scan of a few hundred entries; a map if covers ever number in the thousands.
struct Covers(std::collections::VecDeque<(CoverKey, gdk::Texture)>, usize);
/// (url, the box it fills in device pixels, whether it is cropped to it)
type CoverKey = (String, (i32, i32), bool);
const COVERS_MAX: usize = 48 << 20;

thread_local! {
    static COVERS: RefCell<Covers> = const { RefCell::new(Covers(std::collections::VecDeque::new(), 0)) };
}

/// Cover URLs don't change when the cover does: call after anything that may have fetched new ones.
pub fn forget_covers() {
    COVERS.with_borrow_mut(|c| *c = Covers(Default::default(), 0));
}

/// Bytes of a texture: RGB from `shrink`, otherwise counted as 4 a pixel.
fn texture_bytes(t: &gdk::Texture) -> usize {
    t.width() as usize * t.height() as usize * if t.format() == gdk::MemoryFormat::R8g8b8 { 3 } else { 4 }
}

impl Covers {
    fn get(&mut self, key: &CoverKey) -> Option<gdk::Texture> {
        let e = self.0.remove(self.0.iter().position(|e| e.0 == *key)?)?;
        let t = e.1.clone();
        self.0.push_back(e);
        Some(t)
    }

    fn put(&mut self, key: CoverKey, t: gdk::Texture) {
        if self.get(&key).is_some() {
            return; // two tiles asked for the same cover at once
        }
        self.1 += texture_bytes(&t);
        self.0.push_back((key, t));
        while self.1 > COVERS_MAX {
            let Some((_, old)) = self.0.pop_front() else { break };
            self.1 -= texture_bytes(&old);
        }
    }
}

/// `t` scaled down to what a `w`×`h` box shows (`crop`: the image covers the box; otherwise it fits inside), so a
/// 2400×4000 cover doesn't hold 37 MB for a 150 px tile. Never scales up.
fn shrink(t: gdk::Texture, (w, h): (i32, i32), crop: bool) -> gdk::Texture {
    let (iw, ih) = (t.width() as f64, t.height() as f64);
    let (a, b) = (w as f64 / iw, h as f64 / ih);
    let k = if crop { a.max(b) } else { a.min(b) };
    if k >= 1.0 {
        return t;
    }
    let (ow, oh) = (((iw * k).round() as usize).max(1), ((ih * k).round() as usize).max(1));
    let mut d = gdk::TextureDownloader::new(&t);
    d.set_format(gdk::MemoryFormat::R8g8b8a8Premultiplied);
    let (px, stride) = d.download_bytes();
    let out = area_average(&px, stride, (iw as usize, ih as usize), (ow, oh));
    let (format, out, n) = if out.chunks_exact(4).all(|p| p[3] == 255) {
        (gdk::MemoryFormat::R8g8b8, out.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect(), 3)
    } else {
        (gdk::MemoryFormat::R8g8b8a8Premultiplied, out, 4)
    };
    gdk::MemoryTexture::new(ow as i32, oh as i32, format, &glib::Bytes::from_owned(out), ow * n).upcast()
}

/// Downscale RGBA by averaging the source area under each output pixel, edges weighted by how much they overlap.
fn area_average(px: &[u8], stride: usize, (iw, ih): (usize, usize), (ow, oh): (usize, usize)) -> Vec<u8> {
    let spans = |i: usize, o: usize| -> Vec<(usize, Vec<f32>)> {
        let k = i as f64 / o as f64;
        (0..o)
            .map(|x| {
                let (a, b) = (x as f64 * k, ((x + 1) as f64 * k).min(i as f64));
                let first = a as usize;
                (first, (first..(b.ceil() as usize).clamp(first + 1, i)).map(|s| ((b.min(s as f64 + 1.0) - a.max(s as f64)) / k) as f32).collect())
            })
            .collect()
    };
    let cols = spans(iw, ow);
    let mut out = Vec::with_capacity(ow * oh * 4);
    let mut acc = vec![0f32; ow * 4];
    for (y0, wy) in spans(ih, oh) {
        acc.fill(0.0);
        for (dy, wy) in wy.iter().enumerate() {
            let line = &px[(y0 + dy) * stride..][..iw * 4];
            for ((x0, wx), o) in cols.iter().zip(acc.chunks_exact_mut(4)) {
                for (p, wx) in line[x0 * 4..].chunks_exact(4).zip(wx) {
                    for c in 0..4 {
                        o[c] += p[c] as f32 * wx * wy;
                    }
                }
            }
        }
        out.extend(acc.iter().map(|v| v.round() as u8));
    }
    out
}

/// Fetch `url` from the backend and show it in `pic` (covers, thumbnails), decoded no larger than `size` (logical px)
/// needs; None keeps the original. Failures leave the placeholder.
pub fn load_cover(ctx: &Ctx, url: &str, pic: &gtk::Picture, size: Option<(i32, i32)>) {
    if url.is_empty() {
        return;
    }
    let scale = ctx.window.scale_factor();
    let crop = pic.content_fit() == gtk::ContentFit::Cover;
    let key = size.map(|(w, h)| (url.to_string(), (w * scale, h * scale), crop));
    if let Some(t) = key.as_ref().and_then(|k| COVERS.with_borrow_mut(|c| c.get(k))) {
        return pic.set_paintable(Some(&t));
    }
    // Weak: a tile rebuilt before its art arrived is gone, not waiting.
    let (url, pic, c) = (url.to_string(), pic.downgrade(), ctx.client.clone());
    glib::spawn_future_local(async move {
        let bounds = key.as_ref().map(|k| k.1);
        let t = gio::spawn_blocking(move || c.bytes(&url).and_then(texture).map(|t| match bounds { Some(b) => shrink(t, b, crop), None => t })).await;
        if let Ok(Ok(t)) = t {
            if let Some(p) = pic.upgrade() {
                p.set_paintable(Some(&t));
            }
            if let Some(k) = key {
                COVERS.with_borrow_mut(|c| c.put(k, t));
            }
        }
    });
}

pub fn row(title: &str, subtitle: &str) -> adw::ActionRow {
    adw::ActionRow::builder().title(title).subtitle(subtitle).use_markup(false).build()
}

pub fn scrolled(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder().child(child).hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build()
}

pub fn boxed_list() -> gtk::ListBox {
    let l = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).valign(gtk::Align::Start).build();
    l.add_css_class("boxed-list");
    l
}

/// Destructive actions confirm in a dialog (Quiet Atelier; soft destructive button, Cancel is the default).
pub fn confirm(ctx: &Ctx, heading: &str, body: &str, action: &str, f: impl Fn() + 'static) {
    let d = adw::AlertDialog::new(Some(heading), Some(body));
    d.add_responses(&[("cancel", "Cancel"), ("ok", action)]);
    d.set_response_appearance("ok", adw::ResponseAppearance::Destructive);
    d.set_default_response(Some("cancel"));
    d.set_close_response("cancel");
    d.connect_response(Some("ok"), move |_, _| f());
    d.present(Some(&ctx.window));
}

/// Quiet Atelier page margin: 32 px on desktop, 16 px once `bp` applies.
pub fn page_margins(bp: &adw::Breakpoint, widgets: &[&gtk::Widget]) {
    for w in widgets {
        w.set_margin_start(32);
        w.set_margin_end(32);
        bp.add_setter(*w, "margin-start", Some(&16.to_value()));
        bp.add_setter(*w, "margin-end", Some(&16.to_value()));
    }
}

/// Scrolling, centered, width-clamped column for list screens: 24 / 32 / 48 page padding, 16 sides below 600 px.
/// The breakpoint bin sits outside the scroller: inside it, the bin's tiny minimum height would be all the viewport
/// gives the content, so the page would be clipped instead of scrolling.
pub fn column(child: &impl IsA<gtk::Widget>) -> adw::BreakpointBin {
    let clamp = adw::Clamp::builder().maximum_size(900).child(child).margin_top(24).margin_bottom(48).build();
    let c = clamp.clone();
    narrow_bin(&scrolled(&clamp), 600.0, move |bp| page_margins(bp, &[c.upcast_ref()]))
}

pub fn s(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        v => v.to_string(),
    }
}

/// "page 3/20", or "page 3" when the backend doesn't know the page count yet (-1 after a restore).
pub fn page_progress(last_page_read: &Value, page_count: &Value) -> String {
    let p = last_page_read.as_i64().unwrap_or(0) + 1;
    match page_count.as_i64() {
        Some(n) if n > 0 => format!("page {p}/{n}"),
        _ => format!("page {p}"),
    }
}

/// A series field, preferring the user's edit (manga meta `md.edit.<field>`, Komikku "Edit info") over the source's.
pub fn field_of(m: &Value, field: &str) -> String {
    let key = format!("md.edit.{field}");
    arr(&m["meta"]).iter().find(|x| x["key"] == key.as_str()).map(|x| s(&x["value"])).filter(|v| !v.is_empty()).unwrap_or_else(|| s(&m[field]))
}

pub fn title_of(m: &Value) -> String {
    field_of(m, "title")
}

pub fn arr(v: &Value) -> Vec<Value> {
    v.as_array().cloned().unwrap_or_default()
}

/// A cover card for grids: picture + title (+ optional badge).
/// Fixed-size thumbnail. A Picture's size request is only a minimum (it grows to the image's natural size when the
/// row has room), so the picture sits in an overlay over a box of exactly `w`×`h`.
pub fn thumb(ctx: &Ctx, url: &str, w: i32, h: i32, fit: gtk::ContentFit) -> gtk::Widget {
    let base = gtk::Box::builder().width_request(w).height_request(h).valign(gtk::Align::Center).build();
    let pic = gtk::Picture::builder().content_fit(fit).can_shrink(true).build();
    load_cover(ctx, url, &pic, Some((w, h)));
    let o = gtk::Overlay::builder().child(&base).overflow(gtk::Overflow::Hidden).valign(gtk::Align::Center).build();
    o.add_overlay(&pic);
    o.set_clip_overlay(&pic, true);
    o.upcast()
}

/// Quiet Atelier cover tile: 2:3 cover with 3 px corners (a monogram until art loads, or when there is none), an
/// optional progress rule (0–1, accent for read), then the title and an optional meta line. The last child is the
/// text box, so callers can hide it for a cover-only grid.
pub fn cover_card(ctx: &Ctx, title: &str, thumb: &str, badge: Option<String>, meta: Option<&str>, progress: Option<f64>) -> gtk::Box {
    // The picture is an overlay so its (large) natural size never drives the card size; the base box does.
    let base = gtk::Box::builder().width_request(150).height_request(225).build();
    base.add_css_class("halftone");
    let initial = title.trim_start_matches("The ").chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().to_string()).unwrap_or_default();
    let mono = gtk::Label::builder().label(initial).hexpand(true).halign(gtk::Align::Center).valign(gtk::Align::Center).build();
    mono.add_css_class("cover-initial");
    mono.set_accessible_role(gtk::AccessibleRole::Presentation);
    base.append(&mono);
    let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).can_shrink(true).alternative_text(title).build();
    load_cover(ctx, thumb, &pic, Some((150, 225)));
    let overlay = gtk::Overlay::builder().child(&base).overflow(gtk::Overflow::Hidden).halign(gtk::Align::Center).build();
    overlay.add_css_class("cover");
    overlay.add_overlay(&pic);
    overlay.set_clip_overlay(&pic, true);
    if let Some(b) = badge {
        let l = gtk::Label::builder().label(b).halign(gtk::Align::End).valign(gtk::Align::Start).margin_top(6).margin_end(6).build();
        l.add_css_class("badge");
        overlay.add_overlay(&l);
    }
    let b = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8).width_request(150).halign(gtk::Align::Center).build();
    b.append(&overlay);
    if let Some(f) = progress {
        let rule = gtk::ProgressBar::builder().fraction(f.clamp(0.0, 1.0)).build();
        rule.add_css_class("progress-rule");
        rule.set_accessible_role(gtk::AccessibleRole::Presentation);
        b.append(&rule);
    }
    let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).build();
    let label = gtk::Label::builder().label(title).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(18).tooltip_text(title).build();
    label.add_css_class("cover-title");
    text.append(&label);
    if let Some(m) = meta.filter(|m| !m.is_empty()) {
        let l = gtk::Label::builder().label(m).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(20).build();
        l.add_css_class("cover-meta");
        text.append(&l);
    }
    b.append(&text);
    b
}

/// Right-click / long-press menu on `w`. `build` runs each time it opens, so the menu reflects current state; it
/// returns the menu, its actions and their prefix. The popover is unparented on close so rebuilt lists don't leak it.
pub fn context_menu(w: &gtk::Widget, build: impl Fn() -> (gio::Menu, gio::SimpleActionGroup, &'static str) + 'static) {
    let popup = Rc::new(move |w: &gtk::Widget, x: f64, y: f64| {
        let (menu, group, prefix) = build();
        w.insert_action_group(prefix, Some(&group));
        let pop = gtk::PopoverMenu::from_model(Some(&menu));
        pop.set_parent(w);
        pop.set_has_arrow(false);
        pop.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        pop.connect_closed(|p| {
            let p = p.clone();
            glib::idle_add_local_once(move || p.unparent());
        });
        pop.popup();
    });
    let right = gtk::GestureClick::builder().button(3).build();
    let p = popup.clone();
    right.connect_pressed(move |g, _, x, y| {
        g.set_state(gtk::EventSequenceState::Claimed);
        if let Some(w) = g.widget() {
            p(&w, x, y)
        }
    });
    w.add_controller(right);
    let long = gtk::GestureLongPress::new();
    long.connect_pressed(move |g, x, y| {
        // Claiming stops the plain click (open) from also firing on release.
        g.set_state(gtk::EventSequenceState::Claimed);
        if let Some(w) = g.widget() {
            popup(&w, x, y)
        }
    });
    w.add_controller(long);
}

thread_local! {
    static NARROW: adw::Breakpoint = adw::Breakpoint::new(adw::BreakpointCondition::new_length(adw::BreakpointConditionLengthType::MaxWidth, 780.0, adw::LengthUnit::Sp));
}

/// The one "narrow window" breakpoint. A window applies only one breakpoint at a time, so every screen adds its
/// setters to this shared one instead of creating its own.
pub fn narrow() -> adw::Breakpoint {
    NARROW.with(|b| b.clone())
}

/// `child` in a breakpoint bin that applies `setters` when the bin itself is narrower than `width` px. For pages
/// rebuilt often (details, reader): the breakpoint dies with the page instead of piling up on the window.
pub fn narrow_bin(child: &impl IsA<gtk::Widget>, width: f64, setters: impl FnOnce(&adw::Breakpoint)) -> adw::BreakpointBin {
    let bp = adw::Breakpoint::new(adw::BreakpointCondition::new_length(adw::BreakpointConditionLengthType::MaxWidth, width, adw::LengthUnit::Px));
    setters(&bp);
    // A breakpoint bin needs a size request; keep it tiny so it never sets the window's minimum.
    let bin = adw::BreakpointBin::builder().child(child).width_request(200).height_request(50).build();
    bin.add_breakpoint(bp);
    bin
}

/// Horizontal toolbar that wraps onto more lines instead of forcing a minimum window width (tiling WMs give
/// windows any shape). Use like a Box: `append`.
pub fn wrap_bar(spacing: u32) -> gtk::FlowBox {
    gtk::FlowBox::builder().selection_mode(gtk::SelectionMode::None).homogeneous(false).column_spacing(spacing).row_spacing(6).min_children_per_line(1).max_children_per_line(30).valign(gtk::Align::Start).build()
}

/// Icon buttons as one cluster, so a wrapping toolbar gives them one cell instead of a wide cell each.
pub fn icon_group(buttons: &[&gtk::Widget]) -> gtk::Box {
    let b = gtk::Box::builder().css_classes(["icon-group"]).halign(gtk::Align::Start).build(); // gap from CSS: 4 px, 8 when narrow
    for w in buttons {
        b.append(*w);
    }
    b
}

pub fn flowbox() -> gtk::FlowBox {
    // Up to 40 columns: grids add columns as the window widens instead of spreading a few covers apart.
    let fb = gtk::FlowBox::builder().homogeneous(true).max_children_per_line(40).selection_mode(gtk::SelectionMode::None).activate_on_single_click(true).valign(gtk::Align::Start).row_spacing(8).column_spacing(4).margin_top(8).margin_bottom(40).margin_start(24).margin_end(24).css_classes(["covers"]).build();
    // Tiles carry 8 px padding: 24 + 8 = the 32 px page margin (16 when narrow); gaps read 24 rows / 20 columns.
    let bp = narrow();
    for p in ["margin-start", "margin-end"] {
        bp.add_setter(&fb, p, Some(&8.to_value()));
    }
    fb
}

/// One-time move of data/config/cache from the pre-rename "manga-desktop" dirs.
fn migrate_old_dirs() {
    for new in [backend::data_dir(), config::dir(), cache_dir()] {
        let old = new.with_file_name("manga-desktop");
        if old.is_dir() && !new.exists() {
            let _ = std::fs::rename(&old, &new);
        }
    }
}

/// Give big freed buffers straight back to the system. Decoding an image allocates up to tens of MB on a worker
/// thread, and glibc's default (a threshold that grows to 32 MB) keeps those in each thread's arena: about 200 MB
/// after one library load. Two arenas instead of eight per core, so parsed replies don't leave fragments in each.
fn tune_malloc() {
    #[cfg(target_env = "gnu")]
    {
        unsafe extern "C" {
            fn mallopt(param: std::ffi::c_int, value: std::ffi::c_int) -> std::ffi::c_int;
        }
        const M_MMAP_THRESHOLD: std::ffi::c_int = -3;
        const M_ARENA_MAX: std::ffi::c_int = -8;
        // SAFETY: mallopt only sets an allocator parameter; setting the threshold also stops it from growing.
        unsafe {
            mallopt(M_MMAP_THRESHOLD, 256 * 1024);
            mallopt(M_ARENA_MAX, 2);
        }
    }
}

fn main() -> glib::ExitCode {
    tune_malloc();
    migrate_old_dirs();
    theme::register_fonts();
    let app = adw::Application::builder().application_id(APP_ID).flags(gio::ApplicationFlags::HANDLES_OPEN).build();
    let backend: Rc<RefCell<Option<Backend>>> = Rc::default();
    let ctx: Rc<RefCell<Option<Ctx>>> = Rc::default();
    let pending: Rc<RefCell<Vec<PathBuf>>> = Rc::default();
    {
        let (backend, ctx, pending) = (backend.clone(), ctx.clone(), pending.clone());
        app.connect_activate(move |app| build(app, &backend, &ctx, &pending));
    }
    {
        let (ctx, pending) = (ctx.clone(), pending.clone());
        app.connect_open(move |app, files, _| {
            pending.borrow_mut().extend(files.iter().filter_map(|f| f.path()));
            app.activate();
            open_pending(&ctx, &pending);
        });
    }
    // Quit cleanly on TERM/INT/HUP (logout, kill, Ctrl-C) so a backend we spawned is shut down, not orphaned.
    for sig in [15, 2, 1] {
        let app = app.clone();
        glib_unix::unix_signal_add_local(sig, move || {
            app.quit();
            glib::ControlFlow::Break
        });
    }
    let code = app.run();
    ctx.borrow_mut().take();
    backend.borrow_mut().take(); // stops the backend if we spawned it (SPEC §6.1 shutdown)
    code
}

fn build(app: &adw::Application, backend: &Rc<RefCell<Option<Backend>>>, ctx_cell: &Rc<RefCell<Option<Ctx>>>, pending: &Rc<RefCell<Vec<PathBuf>>>) {
    if let Some(w) = app.active_window() {
        w.present();
        return;
    }
    theme::install();

    let config = config::Config::load();
    let nav = adw::NavigationView::new();
    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&nav));
    let tasks = toast::stack();
    let content = gtk::Overlay::builder().child(&toasts).build();
    content.add_overlay(&tasks);
    narrow().add_setter(&tasks, "margin-bottom", Some(&72.to_value())); // above the bottom tabs
    narrow().add_setter(&tasks, "margin-end", Some(&12.to_value()));
    let window = adw::ApplicationWindow::builder().application(app).title("Tsukiyo").default_width(1200).default_height(850).content(&content).build();
    // Dev-only: MD_SIZE=WxH for layout checks at specific window shapes.
    #[cfg(debug_assertions)]
    if let Some((w, h)) = std::env::var("MD_SIZE").ok().and_then(|v| v.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))) {
        window.set_default_size(w, h);
    }
    let client = Client::new(&config.port);
    client.set_auth(config.auth.as_ref().map(|(u, p)| (u.as_str(), p.as_str())));
    let ctx = Ctx { client, window: window.clone(), nav: nav.clone(), toasts, tasks, prefs: Rc::default(), keys: Rc::new(config::Keymap::load()) };
    *ctx_cell.borrow_mut() = Some(ctx.clone());

    let starting = adw::StatusPage::builder().title("Starting backend…").description("Loading extensions. The first launch also downloads a WebView runtime (~250 MB).").child(&gtk::Spinner::builder().spinning(true).width_request(48).height_request(48).build()).build();
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&adw::HeaderBar::new());
    tv.set_content(Some(&starting));
    nav.add(&adw::NavigationPage::builder().tag("starting").title("Tsukiyo").child(&tv).build());
    window.present();

    let (backend, ctx_cell, pending) = (backend.clone(), ctx_cell.clone(), pending.clone());
    glib::spawn_future_local(async move {
        let c = ctx.client.clone();
        let r = gio::spawn_blocking(move || -> Result<(Backend, Value)> {
            let b = Backend::start(&c, &config)?;
            let metas = c.gql("{metas{nodes{key value}}}", json!({}))?;
            Ok((b, metas))
        })
        .await
        .unwrap_or_else(|_| Err("backend start panicked".into()));
        match r {
            Ok((b, metas)) => {
                *backend.borrow_mut() = Some(b);
                ctx.prefs.borrow_mut().extend(arr(&metas["metas"]["nodes"]).iter().map(|m| (s(&m["key"]), s(&m["value"]))));
                theme::set_scheme(&ctx.pref("md.theme", "system"));
                theme::set_accent(Some(&ctx.pref("md.theme.accent", "")));
                show_main(&ctx);
                open_pending(&ctx_cell, &pending);
            }
            Err(e) => {
                starting.set_title("Backend failed to start");
                starting.set_description(Some(&glib::markup_escape_text(&e.to_string())));
                starting.set_child(None::<&gtk::Widget>);
            }
        }
    });
}

fn open_pending(ctx: &Rc<RefCell<Option<Ctx>>>, pending: &Rc<RefCell<Vec<PathBuf>>>) {
    let Some(ctx) = ctx.borrow().clone() else { return };
    if ctx.nav.find_page("main").is_none() {
        return; // backend still starting; called again once main is up
    }
    for p in pending.borrow_mut().drain(..) {
        library::open_local(&ctx, p);
    }
}

/// Quiet Atelier header navigation: text tabs (34 px, current one in the well) bound to the stack, with an optional
/// count pill after a tab's label.
fn section_tabs(stack: &adw::ViewStack, pills: &[(&str, &gtk::Label)]) -> gtk::Widget {
    let nav = gtk::Box::builder().spacing(2).build();
    nav.update_property(&[gtk::accessible::Property::Label("Sections")]);
    let pages = stack.pages();
    let mut first: Option<gtk::ToggleButton> = None;
    let mut tabs = vec![];
    for i in 0..pages.n_items() {
        let Some(p) = pages.item(i).and_downcast::<adw::ViewStackPage>() else { continue };
        let name = p.name().map(|n| n.to_string()).unwrap_or_default();
        let inner = gtk::Box::builder().spacing(6).build();
        inner.append(&gtk::Label::new(p.title().as_deref()));
        if let Some((_, pill)) = pills.iter().find(|(n, _)| *n == name) {
            inner.append(*pill);
        }
        let b = gtk::ToggleButton::builder().child(&inner).active(stack.visible_child_name().as_deref() == Some(name.as_str())).build();
        b.add_css_class("section-tab");
        b.set_group(first.as_ref());
        first.get_or_insert_with(|| b.clone());
        let (st, n) = (stack.clone(), name.clone());
        b.connect_toggled(move |b| if b.is_active() { st.set_visible_child_name(&n) });
        nav.append(&b);
        tabs.push((name, b));
    }
    stack.connect_visible_child_name_notify(move |st| {
        let cur = st.visible_child_name();
        for (n, b) in &tabs {
            if cur.as_deref() == Some(n.as_str()) && !b.is_active() {
                b.set_active(true);
            }
        }
    });
    // Never sets the window's minimum width: in a tight window the strip clips instead (narrow windows switch to
    // the bottom bar anyway).
    gtk::ScrolledWindow::builder().child(&nav).hscrollbar_policy(gtk::PolicyType::External).vscrollbar_policy(gtk::PolicyType::Never).propagate_natural_width(true).build().upcast()
}

/// Settings opens as its own page from the header's gear (Quiet Atelier: not a section tab).
pub fn open_settings(ctx: &Ctx) {
    if ctx.nav.find_page("settings").is_some() {
        return;
    }
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&adw::HeaderBar::new());
    tv.set_content(Some(&settings::page(ctx)));
    ctx.nav.push(&adw::NavigationPage::builder().tag("settings").title("Settings").child(&tv).build());
}

fn show_main(ctx: &Ctx) {
    // Not homogeneous: one tab's wide toolbar must not set the minimum window width for all of them.
    let stack = adw::ViewStack::builder().hhomogeneous(false).vhomogeneous(false).build();
    let lib = library::page(ctx);
    stack.add_titled_with_icon(&lib.0, Some("library"), "Library", "view-grid-symbolic");
    // Updates tab badge: unread chapters from the latest library updates (Quiet Atelier header).
    let ups_page: Rc<RefCell<Option<adw::ViewStackPage>>> = Rc::default();
    let up = ups_page.clone();
    let ups_pill = gtk::Label::builder().visible(false).valign(gtk::Align::Center).build();
    ups_pill.add_css_class("count-pill");
    let pill = ups_pill.clone();
    let ups = updates::page(ctx, Rc::new(move |n| {
        if let Some(p) = up.borrow().as_ref() {
            p.set_badge_number(n); // the narrow bottom bar shows this
        }
        pill.set_label(&n.to_string());
        pill.set_visible(n > 0);
    }));
    *ups_page.borrow_mut() = Some(stack.add_titled_with_icon(&ups.0, Some("updates"), "Updates", "view-refresh-symbolic"));
    let ups_first = ups.1.clone();
    let (browse_w, _run_global) = browse::page(ctx);
    stack.add_titled_with_icon(&browse_w, Some("browse"), "Browse", "system-search-symbolic");
    let dl = downloads::page(ctx);
    stack.add_titled_with_icon(&dl.0, Some("downloads"), "Downloads", "folder-download-symbolic");
    let hist = history::page(ctx);
    stack.add_titled_with_icon(&hist.0, Some("history"), "History", "document-open-recent-symbolic");
    stack.add_titled_with_icon(&extensions::page(ctx), Some("extensions"), "Extensions", "application-x-addon-symbolic");

    // Refresh data-driven tabs when they become visible or when the user comes back from a pushed page.
    let refresh: Rc<dyn Fn()> = {
        let (stack, nav, lib, dl, hist, ups) = (stack.clone(), ctx.nav.clone(), lib.1, dl.1, hist.1, ups.1);
        Rc::new(move || {
            let on_main = nav.visible_page().and_then(|p| p.tag()).as_deref() == Some("main");
            let name = stack.visible_child_name();
            dl(on_main && name.as_deref() == Some("downloads"));
            match name.as_deref() {
                Some("library") if on_main => lib(),
                Some("history") if on_main => hist(),
                Some("updates") if on_main => ups(),
                _ => {}
            }
        })
    };
    let r = refresh.clone();
    stack.connect_visible_child_notify(move |_| r());
    let r = refresh.clone();
    ctx.nav.connect_visible_page_notify(move |_| r());

    let header = adw::HeaderBar::builder().title_widget(&section_tabs(&stack, &[("updates", &ups_pill)])).build();
    // Komikku "More": downloaded-only and incognito modes, statistics.
    let menu = gio::Menu::new();
    menu.append(Some("Downloaded only"), Some("app-more.downloaded-only"));
    menu.append(Some("Incognito mode"), Some("app-more.incognito"));
    menu.append(Some("Statistics"), Some("app-more.stats"));
    let more = gtk::MenuButton::builder().icon_name("view-more-horizontal-symbolic").tooltip_text("More").menu_model(&menu).build();
    header.pack_end(&more);
    // Quiet Atelier header: Settings is an icon beside More, not a section tab; it opens as its own page.
    let settings_btn = gtk::Button::builder().icon_name("emblem-system-symbolic").tooltip_text("Settings").build();
    let c = ctx.clone();
    settings_btn.connect_clicked(move |_| open_settings(&c));
    header.pack_end(&settings_btn);
    // Brand mark: crescent moon + serif wordmark.
    let brand = gtk::Box::builder().spacing(8).margin_start(4).build();
    brand.append(&gtk::Image::from_icon_name("weather-clear-night-symbolic"));
    let word = gtk::Label::new(Some("Tsukiyo"));
    word.add_css_class("brand");
    brand.append(&word);
    header.pack_start(&brand);
    let group = gio::SimpleActionGroup::new();
    let incognito_icon = gtk::Image::from_icon_name("view-conceal-symbolic");
    incognito_icon.set_tooltip_text(Some("Incognito: reading progress and history are not saved"));
    incognito_icon.set_visible(ctx.pref(INCOGNITO, "false") == "true");
    header.pack_end(&incognito_icon);
    for (name, key) in [("downloaded-only", DOWNLOADED_ONLY), ("incognito", INCOGNITO)] {
        let a = gio::SimpleAction::new_stateful(name, None, &(ctx.pref(key, "false") == "true").to_variant());
        let (c, r, icon) = (ctx.clone(), refresh.clone(), incognito_icon.clone());
        a.connect_activate(move |a, _| {
            let on = !a.state().and_then(|v| v.get::<bool>()).unwrap_or(false);
            a.set_state(&on.to_variant());
            c.set_pref(key, if on { "true" } else { "false" });
            if key == INCOGNITO {
                icon.set_visible(on);
            }
            c.toast(match (key, on) {
                (INCOGNITO, true) => "Incognito on: progress and history won't be saved",
                (INCOGNITO, false) => "Incognito off",
                (_, true) => "Downloaded only: showing downloaded entries and chapters",
                _ => "Showing all entries",
            });
            r();
        });
        group.add_action(&a);
    }
    let a = gio::SimpleAction::new("stats", None);
    let c = ctx.clone();
    a.connect_activate(move |_, _| stats::open(&c));
    group.add_action(&a);
    header.insert_action_group("app-more", Some(&group));
    let bar = adw::ViewSwitcherBar::builder().stack(&stack).build();
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&header);
    tv.add_bottom_bar(&bar);
    tv.set_content(Some(&stack));
    // Narrow windows: move the view switcher to the bottom bar.
    let bp = narrow();
    bp.add_setter(&header, "show-title", Some(&false.to_value()));
    bp.add_setter(&bar, "reveal", Some(&true.to_value()));
    // `window.narrow` lets the stylesheet grow controls to 44 px touch targets.
    let w = ctx.window.clone();
    bp.connect_apply(move |_| w.add_css_class("narrow"));
    let w = ctx.window.clone();
    bp.connect_unapply(move |_| w.remove_css_class("narrow"));
    ctx.window.add_breakpoint(bp);
    ctx.nav.replace(&[adw::NavigationPage::builder().tag("main").title("Tsukiyo").child(&tv).build()]);
    refresh();
    ups_first(); // fill the Updates badge without visiting the tab
    watch_library_updates(ctx);
    #[cfg(debug_assertions)]
    debug_hooks(ctx, &stack, &*_run_global);
}

thread_local! {
    /// When the running library update started (Unix s), or None. Set by the poll below, or right away by
    /// `library_update_started` so an update that finishes between two polls is still noticed.
    static LIB_UPDATE_SINCE: std::cell::Cell<Option<i64>> = const { std::cell::Cell::new(None) };
}

/// Call after starting a library update from the UI.
pub fn library_update_started() {
    LIB_UPDATE_SINCE.with(|s| if s.get().is_none() { s.set(Some(glib::real_time() / 1_000_000 - 5)) });
}

/// Desktop notification when a library update (manual or the backend's schedule) finishes with new chapters; it then
/// pulls read progress from trackers for every tracked library series.
/// ponytail: polls every 20 s; switch to the libraryUpdateStatusChanged subscription if latency matters.
fn watch_library_updates(ctx: &Ctx) {
    let busy = Rc::new(std::cell::Cell::new(false));
    let ctx = ctx.clone();
    glib::timeout_add_seconds_local(20, move || {
        if busy.replace(true) {
            return glib::ControlFlow::Continue;
        }
        let (busy, c2, client) = (busy.clone(), ctx.clone(), ctx.client.clone());
        let since = LIB_UPDATE_SINCE.with(|s| s.get());
        // Silent: a missed poll just waits for the next one (no error toasts every 20 s).
        glib::spawn_future_local(async move {
            let r = gio::spawn_blocking(move || -> Result<(bool, (usize, usize), Option<Vec<u8>>, usize)> {
                let c = client;
                let running = c.gql("{libraryUpdateStatus{jobsInfo{isRunning}}}", json!({}))?["libraryUpdateStatus"]["jobsInfo"]["isRunning"] == true;
                let mut new = (0, 0);
                let (mut cover, mut synced) = (None, 0);
                if let (false, Some(t)) = (running, since) {
                    // Tracker is the source of truth: mark chapters it has read (the update may have just fetched them).
                    synced = details::pull_tracking_library(&c).unwrap_or(0);
                    let ids: Vec<i64> = arr(&c.gql("{mangas(condition:{inLibrary:true}){nodes{id}}}", json!({}))?["mangas"]["nodes"]).iter().filter_map(|m| m["id"].as_i64()).collect();
                    let ch = arr(&c.gql("query($t:LongString!,$m:[Int!]!){chapters(filter:{fetchedAt:{greaterThan:$t},mangaId:{in:$m}}){nodes{mangaId manga{thumbnailUrl}}}}", json!({"t": t.to_string(), "m": ids}))?["chapters"]["nodes"]);
                    new = (ch.len(), ch.iter().map(|x| x["mangaId"].as_i64()).collect::<std::collections::HashSet<_>>().len());
                    // Komikku: the notification shows a cover.
                    cover = ch.first().and_then(|x| c.bytes(&s(&x["manga"]["thumbnailUrl"])).ok());
                }
                Ok((running, new, cover, synced))
            })
            .await;
            busy.set(false);
            let Ok(Ok((running, (chapters, series), cover, synced))) = r else { return };
            match (running, since) {
                (true, None) => library_update_started(),
                (false, Some(_)) => {
                    LIB_UPDATE_SINCE.with(|s| s.set(None));
                    forget_covers();
                    if synced > 0 {
                        c2.toast(format!("Read progress synced from trackers for {synced} series"));
                    }
                    if chapters > 0 {
                        let n = gio::Notification::new("Library updated");
                        n.set_body(Some(&format!("{chapters} new chapter(s) in {series} series")));
                        if let Some(b) = cover {
                            n.set_icon(&gio::BytesIcon::new(&glib::Bytes::from_owned(b)));
                        }
                        if let Some(app) = c2.window.application() {
                            app.send_notification(Some("library-update"), &n);
                        }
                    }
                }
                _ => {}
            }
        });
        glib::ControlFlow::Continue
    });
}

/// Dev-only automation for headless checks: MD_TAB=browse, MD_MANGA=<id>, MD_READ=<manga>:<chapter>, MD_FILE=<path>,
/// MD_ACTIONS=next,next,cycle,bars… (reader actions, 1/s), MD_SHOTS=<dir> (window PNG every 3 s), MD_CHAPTER_DIALOG=1 (with MD_MANGA), MD_GLOBAL=<query> (global search).
/// MD_CLICK=<label>,… (press buttons, one per 3 s).
/// MD_NO_ANIM=1 (animations off, as with the desktop's reduced-motion setting). MD_SCROLL=<px> (scroll the visible page).
#[cfg(debug_assertions)]
fn debug_hooks(ctx: &Ctx, stack: &adw::ViewStack, run_global: &dyn Fn(&str)) {
    let var = |k| std::env::var(k).ok();
    if let Some(q) = var("MD_GLOBAL") {
        run_global(&q);
    }
    // MD_DIALOG=stats | upcoming | toasts | alert | migrate[:<manga>] | edit:<manga> | cover:<manga> | recs:<manga>
    if let Some(d) = var("MD_DIALOG") {
        let (kind, id) = d.split_once(':').unwrap_or((&d, "0"));
        let (c, kind, id) = (ctx.clone(), kind.to_string(), id.parse::<i64>().unwrap_or(0));
        if kind == "stats" {
            stats::open(ctx);
        } else if kind == "toasts" {
            toast::debug_demo(ctx);
        } else if kind == "alert" {
            // updates::page shows it
        } else if kind == "migrate" && id == 0 {
            migrate::by_source(ctx, Rc::new(|| ()));
        } else if kind == "upcoming" {
            updates::debug_upcoming(ctx);
        } else {
            ctx.run(move |cl| Ok(cl.gql(details::Q, json!({"i": id}))?["manga"].take()), move |m| match kind.as_str() {
                "edit" => details::edit_dialog(&c, &m, Rc::new(|_| ())),
                "recs" => details::recommendations(&c, &m),
                "migrate" => migrate::start(&c, vec![m], Rc::new(|| ())),
                _ => details::cover_dialog(&c, &s(&m["thumbnailUrl"])),
            });
        }
    }
    if let Some(t) = var("MD_TAB") {
        if t == "settings" { open_settings(ctx) } else { stack.set_visible_child_name(&t) }
    }
    if let Some(id) = var("MD_MANGA").and_then(|v| v.parse().ok()) {
        details::open(ctx, id);
    }
    if let Some((m, c)) = var("MD_READ").as_deref().and_then(|v| v.split_once(':')) {
        details::read_chapter(ctx, m.parse().unwrap(), c.parse().unwrap());
    }
    if let Some(p) = var("MD_FILE") {
        library::open_local(ctx, p.into());
    }
    // MD_BACKDROP=1: after 2 s, show the window as unfocused (libadwaita's backdrop state), for contrast checks.
    if var("MD_BACKDROP").is_some() {
        let w = ctx.window.clone();
        glib::timeout_add_seconds_local(2, move || {
            w.set_state_flags(gtk::StateFlags::BACKDROP, false);
            glib::ControlFlow::Continue
        });
    }
    // MD_SCROLL=<px>: after 5 s, scroll the visible page's first scroller and print its range (scroll checks).
    if let Some(px) = var("MD_SCROLL").and_then(|v| v.parse::<f64>().ok()) {
        let nav = ctx.nav.clone();
        glib::timeout_add_seconds_local_once(5, move || {
            fn first(w: &gtk::Widget) -> Option<gtk::ScrolledWindow> {
                if let Some(s) = w.downcast_ref::<gtk::ScrolledWindow>() {
                    return Some(s.clone());
                }
                let mut c = w.first_child();
                while let Some(x) = c {
                    if let Some(s) = first(&x) { return Some(s) }
                    c = x.next_sibling();
                }
                None
            }
            if let Some(sw) = nav.visible_page().and_then(|p| first(p.upcast_ref())) {
                let a = sw.vadjustment();
                a.set_value(px);
                eprintln!("debug: scroll upper={} page={} value={}", a.upper(), a.page_size(), a.value());
            }
        });
    }
    // Dev-only: MD_NO_ANIM=1 turns animations off the way the desktop's reduced-motion switch does.
    if var("MD_NO_ANIM").is_some() {
        if let Some(st) = gtk::Settings::default() {
            st.set_gtk_enable_animations(false);
        }
    }
    if let Some(actions) = var("MD_ACTIONS") {
        let mut it: Vec<String> = actions.split(',').map(String::from).rev().collect();
        glib::timeout_add_seconds_local(1, move || match it.pop() {
            Some(a) => {
                reader::debug_action(&a);
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
    }
    // MD_CLICK=<text>,<text>…: every 3 s, click the first visible button showing (or explained by) that text.
    if let Some(clicks) = var("MD_CLICK") {
        fn has(w: &gtk::Widget, t: &str) -> bool {
            w.downcast_ref::<gtk::Label>().is_some_and(|l| l.label() == t) || std::iter::successors(w.first_child(), |c| c.next_sibling()).any(|c| has(&c, t))
        }
        fn click(w: &gtk::Widget, t: &str) -> bool {
            if !w.is_mapped() {
                return false;
            }
            match w.downcast_ref::<gtk::Button>() {
                Some(b) if b.tooltip_text().as_deref() == Some(t) || has(w, t) => {
                    b.grab_focus();
                    b.emit_clicked();
                    true
                }
                _ => std::iter::successors(w.first_child(), |c| c.next_sibling()).any(|c| click(&c, t)),
            }
        }
        let (w, mut it) = (ctx.window.clone(), clicks.split(',').map(String::from).collect::<Vec<_>>().into_iter());
        glib::timeout_add_seconds_local(3, move || {
            let Some(t) = it.next() else { return glib::ControlFlow::Break };
            eprintln!("debug: click {t}: {}", click(w.upcast_ref(), &t));
            glib::ControlFlow::Continue
        });
    }
    // MD_MEASURE=1: print the deepest widgets whose minimum width exceeds the window (responsiveness checks).
    if var("MD_MEASURE").is_some() {
        let w = ctx.window.clone();
        glib::timeout_add_seconds_local_once(4, move || {
            // Compare with the requested width: a too-wide window is allocated at its minimum, not the requested size.
            let limit = std::env::var("MD_SIZE").ok().and_then(|v| v.split_once('x').and_then(|(a, _)| a.parse().ok())).unwrap_or(w.width());
            fn walk(x: &gtk::Widget, limit: i32, depth: usize) {
                let (min, _, _, _) = x.measure(gtk::Orientation::Horizontal, -1);
                if min <= limit || !x.is_visible() {
                    return;
                }
                let mut c = x.first_child();
                let mut any = false;
                while let Some(ch) = c {
                    if ch.is_visible() && ch.measure(gtk::Orientation::Horizontal, -1).0 > limit {
                        any = true;
                    }
                    walk(&ch, limit, depth + 1);
                    c = ch.next_sibling();
                }
                if !any {
                    eprintln!("WIDE {min}px depth {depth}: {} {:?} {:?}", x.type_().name(), x.css_classes(), x.widget_name());
                    let mut p = x.parent();
                    let mut chain = vec![];
                    while let Some(pp) = p {
                        chain.push(format!("{}{:?}", pp.type_().name(), pp.css_classes()));
                        p = pp.parent();
                    }
                    eprintln!("  in: {}", chain.into_iter().take(6).collect::<Vec<_>>().join(" < "));
                }
            }
            if let Some(c) = w.content() {
                walk(&c, limit, 0);
            }
        });
    }
    if let Some(dir) = var("MD_SHOTS") {
        let (w, n) = (ctx.window.clone(), std::cell::Cell::new(0));
        let shoot = Rc::new(move || {
            let paintable = gtk::WidgetPaintable::new(Some(&w));
            let snap = gtk::Snapshot::new();
            paintable.snapshot(&snap, w.width() as f64, w.height() as f64);
            if let (Some(node), Some(r)) = (snap.to_node(), w.native().and_then(|n| n.renderer())) {
                if let Err(e) = r.render_texture(&node, None).save_to_png(format!("{dir}/shot-{:02}.png", n.get())) {
                    eprintln!("shot: {e}");
                }
            } else {
                eprintln!("shot: nothing to render");
            }
            n.set(n.get() + 1);
        });
        // Right after a frame: mid-animation the window is dirty between frames, and its paintable is empty.
        let w = ctx.window.clone();
        glib::timeout_add_seconds_local(3, move || {
            let Some(clock) = w.frame_clock() else { return glib::ControlFlow::Continue };
            let (shoot, id) = (shoot.clone(), Rc::new(std::cell::Cell::new(None)));
            let id2 = id.clone();
            id.set(Some(clock.connect_after_paint(move |c| {
                if let Some(i) = id2.take() {
                    c.disconnect(i);
                    shoot();
                }
            })));
            w.queue_draw();
            glib::ControlFlow::Continue
        });
    }
}

#[cfg(test)]
mod cover_tests {
    use super::*;

    #[test]
    fn area_average_keeps_colour_and_weighs_edges() {
        // 3 px black, white, black → 2 px: each covers one end and half of the middle.
        let px: Vec<u8> = [0u8, 255, 0].iter().flat_map(|v| [*v, *v, *v, 255]).collect();
        let out = area_average(&px, 12, (3, 1), (2, 1));
        assert_eq!(out, [85, 85, 85, 255, 85, 85, 85, 255]);
        let flat = [10u8, 200, 30, 255].repeat(7 * 5);
        assert_eq!(area_average(&flat, 28, (7, 5), (3, 2)), [10u8, 200, 30, 255].repeat(6));
    }

    #[test]
    fn shrinks_to_the_box_and_never_up() {
        let tex = |w: i32, h: i32| gdk::MemoryTexture::new(w, h, gdk::MemoryFormat::R8g8b8a8, &glib::Bytes::from_owned(vec![255u8; (w * h * 4) as usize]), w as usize * 4).upcast::<gdk::Texture>();
        let size = |t: gdk::Texture| (t.width(), t.height());
        assert_eq!(size(shrink(tex(600, 1000), (150, 225), true)), (150, 250), "covers the box");
        assert_eq!(size(shrink(tex(600, 1000), (150, 225), false)), (135, 225), "fits inside it");
        assert_eq!(size(shrink(tex(100, 150), (150, 225), true)), (100, 150));
    }

    #[test]
    fn cover_cache_is_bounded_and_drops_the_oldest() {
        let tex = gdk::MemoryTexture::new(1024, 1024, gdk::MemoryFormat::R8g8b8a8, &glib::Bytes::from_owned(vec![0u8; 4 << 20]), 4096).upcast::<gdk::Texture>();
        let key = |i: i32| (i.to_string(), (1, 1), true);
        let mut c = Covers(Default::default(), 0);
        for i in 0..12 {
            c.put(key(i), tex.clone());
        }
        assert!(c.get(&key(0)).is_some()); // now the most recent
        c.put(key(12), tex.clone());
        assert_eq!((c.1, c.0.len()), (COVERS_MAX, 12));
        assert!(c.get(&key(0)).is_some() && c.get(&key(1)).is_none());
    }
}
