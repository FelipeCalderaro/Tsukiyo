mod backend;
mod browse;
mod config;
mod details;
mod downloads;
mod ebook;
mod extensions;
mod history;
mod library;
mod oauth;
mod pages;
mod reader;
mod settings;
mod theme;

use adw::prelude::*;
use backend::{Backend, Client, Result};
use gtk::{gdk, gio, glib};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

pub const APP_ID: &str = "io.github.tsukiyo.Tsukiyo";

/// Shared handles every screen needs. Cheap to clone.
#[derive(Clone)]
pub struct Ctx {
    pub client: Client,
    pub window: adw::ApplicationWindow,
    pub nav: adw::NavigationView,
    toasts: adw::ToastOverlay,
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
            ctx.toast(format!("[ERR] {msg}"));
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

/// Fetch `url` from the backend and show it in `pic` (covers, thumbnails). Failures leave the placeholder.
pub fn load_cover(ctx: &Ctx, url: &str, pic: &gtk::Picture) {
    if url.is_empty() {
        return;
    }
    let (url, pic, c) = (url.to_string(), pic.clone(), ctx.client.clone());
    glib::spawn_future_local(async move {
        if let Ok(Ok(t)) = gio::spawn_blocking(move || c.bytes(&url).and_then(texture)).await {
            pic.set_paintable(Some(&t));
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

/// Centered, width-clamped column for list screens.
pub fn column(child: &impl IsA<gtk::Widget>) -> adw::Clamp {
    adw::Clamp::builder().maximum_size(900).child(child).margin_top(12).margin_bottom(12).margin_start(12).margin_end(12).build()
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

pub fn arr(v: &Value) -> Vec<Value> {
    v.as_array().cloned().unwrap_or_default()
}

/// A cover card for grids: picture + title (+ optional badge).
pub fn card(ctx: &Ctx, title: &str, thumb: &str, badge: Option<String>) -> gtk::Box {
    // The picture is an overlay so its (large) natural size never drives the card size; the base box does.
    let base = gtk::Box::builder().width_request(150).height_request(215).build();
    base.add_css_class("halftone");
    let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Cover).can_shrink(true).alternative_text(title).build();
    load_cover(ctx, thumb, &pic);
    let overlay = gtk::Overlay::builder().child(&base).overflow(gtk::Overflow::Hidden).halign(gtk::Align::Center).build();
    overlay.add_css_class("card");
    overlay.add_overlay(&pic);
    overlay.set_clip_overlay(&pic, true);
    if let Some(b) = badge {
        let l = gtk::Label::builder().label(b).halign(gtk::Align::End).valign(gtk::Align::Start).margin_top(6).margin_end(6).build();
        l.add_css_class("badge");
        overlay.add_overlay(&l);
    }
    let label = gtk::Label::builder().label(title).wrap(true).lines(2).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(18).justify(gtk::Justification::Center).build();
    let b = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).build();
    b.append(&overlay);
    b.append(&label);
    b
}

pub fn flowbox() -> gtk::FlowBox {
    gtk::FlowBox::builder().homogeneous(true).selection_mode(gtk::SelectionMode::None).activate_on_single_click(true).valign(gtk::Align::Start).row_spacing(12).column_spacing(12).margin_top(12).margin_bottom(12).margin_start(12).margin_end(12).build()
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

fn main() -> glib::ExitCode {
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
    let window = adw::ApplicationWindow::builder().application(app).title("Tsukiyo").default_width(1200).default_height(850).content(&toasts).build();
    let ctx = Ctx { client: Client::new(&config.port), window: window.clone(), nav: nav.clone(), toasts, prefs: Rc::default(), keys: Rc::new(config::Keymap::load()) };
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

fn show_main(ctx: &Ctx) {
    let stack = adw::ViewStack::new();
    let lib = library::page(ctx);
    stack.add_titled_with_icon(&lib.0, Some("library"), "Library", "view-grid-symbolic");
    stack.add_titled_with_icon(&browse::page(ctx), Some("browse"), "Browse", "system-search-symbolic");
    let dl = downloads::page(ctx);
    stack.add_titled_with_icon(&dl.0, Some("downloads"), "Downloads", "folder-download-symbolic");
    let hist = history::page(ctx);
    stack.add_titled_with_icon(&hist.0, Some("history"), "History", "document-open-recent-symbolic");
    stack.add_titled_with_icon(&extensions::page(ctx), Some("extensions"), "Extensions", "application-x-addon-symbolic");
    stack.add_titled_with_icon(&settings::page(ctx), Some("settings"), "Settings", "emblem-system-symbolic");

    // Refresh data-driven tabs when they become visible or when the user comes back from a pushed page.
    let refresh: Rc<dyn Fn()> = {
        let (stack, nav, lib, dl, hist) = (stack.clone(), ctx.nav.clone(), lib.1, dl.1, hist.1);
        Rc::new(move || {
            let on_main = nav.visible_page().and_then(|p| p.tag()).as_deref() == Some("main");
            let name = stack.visible_child_name();
            dl(on_main && name.as_deref() == Some("downloads"));
            match name.as_deref() {
                Some("library") if on_main => lib(),
                Some("history") if on_main => hist(),
                _ => {}
            }
        })
    };
    let r = refresh.clone();
    stack.connect_visible_child_notify(move |_| r());
    let r = refresh.clone();
    ctx.nav.connect_visible_page_notify(move |_| r());

    let header = adw::HeaderBar::builder().title_widget(&adw::ViewSwitcher::builder().stack(&stack).policy(adw::ViewSwitcherPolicy::Wide).build()).build();
    let bar = adw::ViewSwitcherBar::builder().stack(&stack).build();
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&header);
    tv.add_bottom_bar(&bar);
    tv.set_content(Some(&stack));
    // Narrow windows: move the view switcher to the bottom bar.
    let bp = adw::Breakpoint::new(adw::BreakpointCondition::new_length(adw::BreakpointConditionLengthType::MaxWidth, 700.0, adw::LengthUnit::Sp));
    bp.add_setter(&header, "show-title", Some(&false.to_value()));
    bp.add_setter(&bar, "reveal", Some(&true.to_value()));
    ctx.window.add_breakpoint(bp);
    ctx.nav.replace(&[adw::NavigationPage::builder().tag("main").title("Tsukiyo").child(&tv).build()]);
    refresh();
    #[cfg(debug_assertions)]
    debug_hooks(ctx, &stack);
}

/// Dev-only automation for headless checks: MD_TAB=browse, MD_MANGA=<id>, MD_READ=<manga>:<chapter>, MD_FILE=<path>,
/// MD_ACTIONS=next,next,cycle… (reader actions, 1/s), MD_SHOTS=<dir> (window PNG every 3 s).
#[cfg(debug_assertions)]
fn debug_hooks(ctx: &Ctx, stack: &adw::ViewStack) {
    let var = |k| std::env::var(k).ok();
    if let Some(t) = var("MD_TAB") {
        stack.set_visible_child_name(&t);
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
    if let Some(dir) = var("MD_SHOTS") {
        let (w, n) = (ctx.window.clone(), std::cell::Cell::new(0));
        glib::timeout_add_seconds_local(3, move || {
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
            glib::ControlFlow::Continue
        });
    }
}
