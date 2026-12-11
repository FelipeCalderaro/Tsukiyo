//! Ebook reader (SPEC §10): foliate-js inside WebKitGTK, served from embedded assets over a private md:// scheme.
//! Handles EPUB, MOBI, AZW3/KF8, FB2 (whatever foliate-js' makeBook detects). Position + bookmarks live in backend global meta.
use crate::Ctx;
use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use webkit6::prelude::*;

macro_rules! assets {
    ($($path:literal => $file:literal),* $(,)?) => { &[$(($path, include_bytes!(concat!("../resources/", $file)) as &[u8])),*] };
}
const ASSETS: &[(&str, &[u8])] = assets! {
    "reader.html" => "reader/reader.html",
    "bridge.js" => "reader/bridge.js",
    "foliate-js/view.js" => "foliate-js/view.js",
    "foliate-js/epubcfi.js" => "foliate-js/epubcfi.js",
    "foliate-js/progress.js" => "foliate-js/progress.js",
    "foliate-js/overlayer.js" => "foliate-js/overlayer.js",
    "foliate-js/text-walker.js" => "foliate-js/text-walker.js",
    "foliate-js/paginator.js" => "foliate-js/paginator.js",
    "foliate-js/fixed-layout.js" => "foliate-js/fixed-layout.js",
    "foliate-js/epub.js" => "foliate-js/epub.js",
    "foliate-js/comic-book.js" => "foliate-js/comic-book.js",
    "foliate-js/fb2.js" => "foliate-js/fb2.js",
    "foliate-js/mobi.js" => "foliate-js/mobi.js",
    "foliate-js/vendor/zip.js" => "foliate-js/vendor/zip.js",
    "foliate-js/vendor/fflate.js" => "foliate-js/vendor/fflate.js",
};

thread_local! {
    /// The single file the md://book/ URL may serve (trust boundary: no other local file is reachable from web content).
    static BOOK: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    static REGISTERED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn not_found(req: &webkit6::URISchemeRequest) {
    req.finish_error(&mut glib::Error::new(gio::IOErrorEnum::NotFound, "not found"));
}

fn serve(req: &webkit6::URISchemeRequest) {
    let uri = req.uri().map(|u| u.to_string()).unwrap_or_default();
    // Everything is same-origin under md://app/ so fetch() of the book needs no CORS.
    let Some(path) = uri.strip_prefix("md://app/") else { return not_found(req) };
    let (bytes, mime): (glib::Bytes, &str) = if path.starts_with("book/") {
        let Some(Ok(data)) = BOOK.with_borrow(|b| b.as_ref().map(std::fs::read)) else { return not_found(req) };
        (glib::Bytes::from_owned(data), "application/octet-stream")
    } else if let Some(name) = path.strip_prefix("fonts/") {
        // The bundled Literata, for book text: the WebKit web process can't see fonts registered in the app process,
        // so the book stylesheet loads them with @font-face (only the embedded font files are reachable).
        let Some((_, data)) = crate::theme::FONTS.iter().find(|(n, _)| *n == name && n.starts_with("Literata")) else { return not_found(req) };
        (glib::Bytes::from_static(data), "font/ttf")
    } else {
        let Some((_, data)) = ASSETS.iter().find(|(p, _)| *p == path) else { return not_found(req) };
        (glib::Bytes::from_static(data), if path.ends_with(".html") { "text/html" } else { "text/javascript" })
    };
    let len = bytes.len() as i64;
    req.finish(&gio::MemoryInputStream::from_bytes(&bytes), len, Some(mime));
}

fn register_scheme() {
    if REGISTERED.replace(true) {
        return;
    }
    let ctx = webkit6::WebContext::default().expect("WebKit context");
    ctx.register_uri_scheme("md", serve);
    if let Some(sm) = ctx.security_manager() {
        sm.register_uri_scheme_as_secure("md");
        sm.register_uri_scheme_as_cors_enabled("md");
    }
}

#[derive(Clone)]
struct Style {
    font_size: u32,
    line_height: f64,
    font: String,
    theme: String,
    flow: String,
    width: u32,
}

impl Style {
    fn load(ctx: &Ctx) -> Self {
        Style {
            font_size: ctx.pref_n("md.ebook.font_size", 100) as u32,
            line_height: ctx.pref("md.ebook.line_height", "1.5").parse().unwrap_or(1.5),
            font: ctx.pref("md.ebook.font", "Literata"),
            // Dev: MD_EBOOK_THEME=light|dark|sepia tries a theme without touching the saved one.
            theme: std::env::var("MD_EBOOK_THEME").ok().filter(|_| cfg!(debug_assertions)).unwrap_or_else(|| ctx.pref("md.ebook.theme", if adw::StyleManager::default().is_dark() { "dark" } else { "light" })),
            flow: ctx.pref("md.ebook.flow", "paginated"),
            width: ctx.pref_n("md.ebook.width", 720) as u32,
        }
    }
    fn save(&self, ctx: &Ctx) {
        ctx.set_pref("md.ebook.font_size", &self.font_size.to_string());
        ctx.set_pref("md.ebook.line_height", &self.line_height.to_string());
        ctx.set_pref("md.ebook.font", &self.font);
        ctx.set_pref("md.ebook.theme", &self.theme);
        ctx.set_pref("md.ebook.flow", &self.flow);
        ctx.set_pref("md.ebook.width", &self.width.to_string());
    }
    fn js(&self) -> Value {
        json!({"fontSize": self.font_size, "lineHeight": self.line_height, "font": self.font, "theme": self.theme, "flow": self.flow, "width": self.width})
    }
}

fn js(web: &webkit6::WebView, code: String) {
    // `void` so promise-returning calls don't trip "Unsupported result type".
    web.evaluate_javascript(&format!("void ({code})"), None, None, gio::Cancellable::NONE, |r| {
        if let Err(e) = r {
            eprintln!("ebook js: {e}");
        }
    });
}

pub fn open(ctx: &Ctx, path: PathBuf) {
    register_scheme();
    BOOK.with_borrow_mut(|b| *b = Some(path.clone()));
    let key = path.display().to_string();
    let pos_key = format!("md.epub.pos.{key}");
    let bm_key = format!("md.epub.bm.{key}");
    let file_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "book.epub".into());

    let web = webkit6::WebView::new();
    web.set_vexpand(true);
    if let Some(s) = WebViewExt::settings(&web) {
        s.set_enable_developer_extras(cfg!(debug_assertions));
        s.set_enable_back_forward_navigation_gestures(false);
    }
    let style = Rc::new(RefCell::new(Style::load(ctx)));
    let cur = Rc::new(RefCell::new((String::new(), 0.0f64, String::new()))); // cfi, fraction, chapter label

    let title = adw::WindowTitle::new(&file_name, "");
    let header = adw::HeaderBar::builder().title_widget(&title).build();
    let toc_list = gtk::ListBox::new();
    toc_list.add_css_class("navigation-sidebar");
    let toc_btn = gtk::MenuButton::builder().icon_name("view-list-symbolic").tooltip_text("Contents").popover(&gtk::Popover::builder().child(&gtk::ScrolledWindow::builder().child(&toc_list).min_content_width(320).min_content_height(500).build()).build()).build();
    let bm_list = gtk::ListBox::new();
    bm_list.add_css_class("navigation-sidebar");
    let bm_add = gtk::Button::with_label("Bookmark this page");
    let bm_box = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).build();
    bm_box.append(&bm_add);
    bm_box.append(&gtk::ScrolledWindow::builder().child(&bm_list).min_content_width(320).min_content_height(300).build());
    let bm_btn = gtk::MenuButton::builder().icon_name("user-bookmarks-symbolic").tooltip_text("Bookmarks").popover(&gtk::Popover::builder().child(&bm_box).build()).build();

    // Appearance popover
    let font_size = adw::SpinRow::with_range(50.0, 300.0, 10.0);
    font_size.set_title("Font size (%)");
    font_size.set_value(style.borrow().font_size as f64);
    let line_height = adw::SpinRow::with_range(1.0, 3.0, 0.1);
    line_height.set_title("Line spacing");
    line_height.set_digits(1);
    line_height.set_value(style.borrow().line_height);
    let width = adw::SpinRow::with_range(300.0, 2000.0, 20.0);
    width.set_title("Max line width (px)");
    width.set_value(style.borrow().width as f64);
    let pick = |title: &str, items: &[&str], cur: &str| {
        let r = adw::ComboRow::builder().title(title).model(&gtk::StringList::new(items)).build();
        r.set_selected(items.iter().position(|i| *i == cur).unwrap_or(0) as u32);
        r
    };
    let font = pick("Font", &["Literata", "serif", "sans-serif", "monospace"], &style.borrow().font);
    let theme = pick("Theme", &["light", "dark", "sepia"], &style.borrow().theme);
    let flow = pick("Layout", &["paginated", "scrolled"], &style.borrow().flow);
    let prefs = adw::PreferencesGroup::builder().margin_start(6).margin_end(6).margin_top(6).margin_bottom(6).width_request(340).build();
    for w in [font_size.upcast_ref::<gtk::Widget>(), line_height.upcast_ref(), width.upcast_ref(), font.upcast_ref(), theme.upcast_ref(), flow.upcast_ref()] {
        prefs.add(w);
    }
    let look = gtk::MenuButton::builder().icon_name("font-select-symbolic").tooltip_text("Appearance").popover(&gtk::Popover::builder().child(&prefs).build()).build();
    let apply: Rc<dyn Fn()> = {
        let (web, style, ctx) = (web.clone(), style.clone(), ctx.clone());
        let (font_size, line_height, width, font, theme, flow) = (font_size.clone(), line_height.clone(), width.clone(), font.clone(), theme.clone(), flow.clone());
        Rc::new(move || {
            let sel = |r: &adw::ComboRow| r.selected_item().and_downcast::<gtk::StringObject>().map(|s| s.string().to_string()).unwrap_or_default();
            let mut s = style.borrow_mut();
            *s = Style { font_size: font_size.value() as u32, line_height: line_height.value(), width: width.value() as u32, font: sel(&font), theme: sel(&theme), flow: sel(&flow) };
            s.save(&ctx);
            js(&web, format!("md.style({})", s.js()));
        })
    };
    for r in [&font_size, &line_height, &width] {
        let a = apply.clone();
        r.connect_value_notify(move |_| a());
    }
    for r in [&font, &theme, &flow] {
        let a = apply.clone();
        r.connect_selected_notify(move |_| a());
    }
    header.pack_start(&toc_btn);
    header.pack_end(&look);
    header.pack_end(&bm_btn);

    let progress = gtk::Scale::builder().orientation(gtk::Orientation::Horizontal).hexpand(true).draw_value(false).build();
    progress.set_range(0.0, 1.0);
    progress.set_increments(0.01, 0.05);
    let percent = gtk::Label::builder().width_chars(6).build();
    percent.add_css_class("folio"); // reading position: italic Literata, tabular (Quiet Atelier folio)
    let bottom = gtk::Box::builder().spacing(12).margin_start(12).margin_end(12).margin_top(6).margin_bottom(6).build();
    bottom.append(&progress);
    bottom.append(&percent);
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&header);
    tv.add_bottom_bar(&bottom);
    tv.set_content(Some(&web));
    let syncing = Rc::new(std::cell::Cell::new(false));

    // Bookmarks: [{cfi,label}] in global meta.
    let render_bm: Rc<dyn Fn()> = {
        let (ctx, bm_list, web, bm_key) = (ctx.clone(), bm_list.clone(), web.clone(), bm_key.clone());
        Rc::new(move || {
            bm_list.remove_all();
            let items: Vec<Value> = serde_json::from_str(&ctx.pref(&bm_key, "[]")).unwrap_or_default();
            for (i, b) in items.iter().enumerate() {
                let r = crate::row(&crate::s(&b["label"]), &format!("{:.0}%", b["fraction"].as_f64().unwrap_or(0.0) * 100.0));
                r.set_activatable(true);
                let (w, cfi) = (web.clone(), crate::s(&b["cfi"]));
                r.connect_activated(move |_| js(&w, format!("md.goTo({})", json!(cfi))));
                let del = gtk::Button::builder().icon_name("user-trash-symbolic").tooltip_text("Remove bookmark").valign(gtk::Align::Center).build();
                del.add_css_class("flat");
                let (c, k, rr) = (ctx.clone(), bm_key.clone(), r.clone());
                del.connect_clicked(move |_| {
                    let mut items: Vec<Value> = serde_json::from_str(&c.pref(&k, "[]")).unwrap_or_default();
                    if i < items.len() {
                        items.remove(i);
                    }
                    c.set_pref(&k, &serde_json::to_string(&items).unwrap());
                    rr.set_visible(false);
                });
                r.add_suffix(&del);
                bm_list.append(&r);
            }
        })
    };
    render_bm();
    let (c, k, cr, rb) = (ctx.clone(), bm_key.clone(), cur.clone(), render_bm.clone());
    bm_add.connect_clicked(move |_| {
        let (cfi, frac, label) = cr.borrow().clone();
        if cfi.is_empty() {
            return;
        }
        let mut items: Vec<Value> = serde_json::from_str(&c.pref(&k, "[]")).unwrap_or_default();
        items.push(json!({"cfi": cfi, "fraction": frac, "label": if label.is_empty() { format!("{:.0}%", frac * 100.0) } else { label }}));
        c.set_pref(&k, &serde_json::to_string(&items).unwrap());
        rb();
    });

    // Messages from JS.
    let ucm = web.user_content_manager().expect("content manager");
    ucm.register_script_message_handler("md", None);
    let (c, web2, style2, last) = (ctx.clone(), web.clone(), style.clone(), ctx.pref(&pos_key, ""));
    let (title2, toc2, cur2, progress2, percent2, syncing2) = (title.clone(), toc_list.clone(), cur.clone(), progress.clone(), percent.clone(), syncing.clone());
    ucm.connect_script_message_received(Some("md"), move |_, v| {
        let msg: Value = serde_json::from_str(&v.to_str()).unwrap_or_default();
        match msg["type"].as_str() {
            Some("ready") => js(&web2, format!("md.open({}, {}, {})", json!(format!("md://app/book/{file_name}")), json!(last), style2.borrow().js())),
            Some("open") => {
                let t = crate::s(&msg["title"]);
                if !t.is_empty() {
                    title2.set_title(&t);
                }
                for item in crate::arr(&msg["toc"]) {
                    let l = gtk::Label::builder().label(crate::s(&item["label"])).xalign(0.0).margin_start(6 + 16 * item["depth"].as_i64().unwrap_or(0) as i32).ellipsize(gtk::pango::EllipsizeMode::End).build();
                    let row = gtk::ListBoxRow::builder().child(&l).build();
                    let (w, href) = (web2.clone(), crate::s(&item["href"]));
                    let gesture = gtk::GestureClick::new();
                    gesture.connect_released(move |_, _, _, _| js(&w, format!("md.goTo({})", json!(href))));
                    row.add_controller(gesture);
                    toc2.append(&row);
                }
            }
            Some("relocate") => {
                let frac = msg["fraction"].as_f64().unwrap_or(0.0);
                *cur2.borrow_mut() = (crate::s(&msg["cfi"]), frac, crate::s(&msg["label"]));
                title2.set_subtitle(&crate::s(&msg["label"]));
                percent2.set_text(&format!("{:.0}%", frac * 100.0));
                syncing2.set(true);
                progress2.set_value(frac);
                syncing2.set(false);
                c.set_pref(&pos_key, &crate::s(&msg["cfi"]));
            }
            Some("error") => c.toast(format!("Could not open book: {}", crate::s(&msg["message"]))),
            _ => {}
        }
    });
    let (w, sy) = (web.clone(), syncing.clone());
    progress.connect_value_changed(move |s| {
        if !sy.get() {
            js(&w, format!("md.fraction({})", s.value()));
        }
    });

    // Keys: same configurable actions as the manga reader where they make sense.
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let (c, w, st, fs, a) = (ctx.clone(), web.clone(), style.clone(), font_size.clone(), apply.clone());
    keys.connect_key_pressed(move |_, key, _, mods| {
        if mods.intersects(gtk::gdk::ModifierType::CONTROL_MASK | gtk::gdk::ModifierType::ALT_MASK) {
            return glib::Propagation::Proceed;
        }
        let code = match c.keys.action(key) {
            Some("right") => "md.right()",
            Some("left") => "md.left()",
            Some("next") => "md.next()",
            Some("prev") => "md.prev()",
            Some("first") => "md.fraction(0)",
            Some("last") => "md.fraction(1)",
            Some("zoom_in") | Some("zoom_out") => {
                let step = if c.keys.action(key) == Some("zoom_in") { 10.0 } else { -10.0 };
                fs.set_value((st.borrow().font_size as f64 + step).clamp(50.0, 300.0));
                a();
                return glib::Propagation::Stop;
            }
            Some("fullscreen") => {
                if c.window.is_fullscreen() { c.window.unfullscreen() } else { c.window.fullscreen() }
                return glib::Propagation::Stop;
            }
            Some("exit") => {
                if c.window.is_fullscreen() { c.window.unfullscreen() } else { c.nav.pop(); }
                return glib::Propagation::Stop;
            }
            _ => return glib::Propagation::Proceed,
        };
        js(&w, code.to_string());
        glib::Propagation::Stop
    });
    tv.add_controller(keys);

    let page = adw::NavigationPage::builder().title("Book").tag("ebook").child(&tv).build();
    let c = ctx.clone();
    page.connect_hidden(move |_| {
        BOOK.with_borrow_mut(|b| *b = None);
        if c.window.is_fullscreen() {
            c.window.unfullscreen();
        }
    });
    ctx.nav.push(&page);
    web.load_uri("md://app/reader.html");
    web.grab_focus();
}
