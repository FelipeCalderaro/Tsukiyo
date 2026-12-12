//! Benchmarks of the real library page and page filters. They need a display and a backend on 4567 (read-only use):
//! `cargo test --release bench -- --ignored --nocapture --test-threads=1`
//! Run it under a memory cap (`systemd-run --user --scope -p MemoryMax=2G -p MemorySwapMax=0 …`): a leak here can take
//! the desktop down with it.
use crate::*;
use std::time::{Duration, Instant};

fn pump(ms: u64) {
    let (c, t) = (glib::MainContext::default(), Instant::now());
    while t.elapsed() < Duration::from_millis(ms) {
        if !c.iteration(false) {
            std::thread::sleep(Duration::from_micros(50));
        }
    }
}

fn find<T: IsA<gtk::Widget>>(w: &gtk::Widget, shown: bool, out: &mut Vec<T>) {
    if shown && !w.is_visible() {
        return;
    }
    if let Some(x) = w.downcast_ref::<T>() {
        out.push(x.clone());
    }
    let mut c = w.first_child();
    while let Some(x) = c {
        find(&x, shown, out);
        c = x.next_sibling();
    }
}

/// (visible cover tiles, how many of them have their art)
fn covers(root: &gtk::Widget) -> (usize, usize) {
    let mut grids: Vec<gtk::FlowBox> = vec![];
    find(root, false, &mut grids);
    let grid = grids.into_iter().find(|g| g.has_css_class("covers")).unwrap();
    let mut p: Vec<gtk::Picture> = vec![];
    find(grid.upcast_ref(), true, &mut p);
    (p.len(), p.iter().filter(|p| p.paintable().is_some()).count())
}

/// Uncompressed size of the distinct textures the covers hold, in MB, and the largest one's dimensions.
fn texture_mb(root: &gtk::Widget) -> (f64, (i32, i32)) {
    let mut p: Vec<gtk::Picture> = vec![];
    find(root, false, &mut p);
    let t: std::collections::HashSet<gdk::Texture> = p.iter().filter_map(|p| p.paintable().and_downcast()).collect();
    let px = |t: &gdk::Texture| t.width() as f64 * t.height() as f64;
    let big = t.iter().max_by(|a, b| px(a).total_cmp(&px(b))).map(|t| (t.width(), t.height())).unwrap_or_default();
    (t.iter().map(px).sum::<f64>() * 4.0 / 1048576.0, big)
}

/// Pump until the cover counts stop changing for 1.5 s.
fn settle(root: &gtk::Widget) -> (usize, usize) {
    let (mut last, mut t) = (covers(root), Instant::now());
    while t.elapsed() < Duration::from_millis(1500) {
        pump(50);
        let n = covers(root);
        if n != last {
            (last, t) = (n, Instant::now());
        }
    }
    last
}

/// Time from `f` until the page shows `want`. Also returns the part that blocked the UI thread.
fn until(root: &gtk::Widget, want: (usize, usize), f: impl FnOnce()) -> (f64, f64) {
    let (t, c) = (Instant::now(), glib::MainContext::default());
    f();
    let block = t.elapsed().as_secs_f64() * 1e3;
    while covers(root) != want {
        assert!(t.elapsed() < Duration::from_secs(60), "have {:?}, want {want:?}", covers(root));
        if !c.iteration(false) {
            std::thread::sleep(Duration::from_micros(50));
        }
    }
    (t.elapsed().as_secs_f64() * 1e3, block)
}

fn med(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

fn mem_mb() -> f64 {
    let s = std::fs::read_to_string("/proc/self/smaps_rollup").unwrap();
    s.lines().filter(|l| l.starts_with("Pss:") || l.starts_with("SwapPss:")).filter_map(|l| l.split_whitespace().nth(1)?.parse::<f64>().ok()).sum::<f64>() / 1024.0
}

#[test]
#[ignore]
fn bench_library() {
    tune_malloc();
    adw::init().unwrap();
    let nav = adw::NavigationView::new();
    let window = adw::ApplicationWindow::builder().default_width(1200).default_height(850).build();
    let ctx = Ctx { client: Client::new("4567"), window, nav, toasts: adw::ToastOverlay::new(), tasks: toast::stack(), prefs: Rc::default(), keys: Rc::new(config::Keymap::load()) };
    let m0 = mem_mb();
    let (root, refresh) = library::page(&ctx);
    let t = Instant::now();
    refresh();
    while covers(&root).0 == 0 {
        pump(1);
    }
    let tiles = t.elapsed().as_secs_f64() * 1e3;
    let all = settle(&root);
    println!("library: {all:?} (tiles, with art); first tiles {tiles:.1} ms; all art {:.0} ms", t.elapsed().as_secs_f64() * 1e3 - 1500.0);
    println!("memory for the library page: {:.0} MB", mem_mb() - m0);
    println!("cover textures: {:?} (MB, largest)", texture_mb(&root));
    let mut entry: Vec<gtk::SearchEntry> = vec![];
    find(&root, false, &mut entry);
    let entry = entry.remove(0);
    // Skip SearchEntry's typing delay (same before and after): emit the signal it would send.
    let type_ = |q: &str| {
        entry.set_text(q);
        entry.emit_by_name::<()>("search-changed", &[]);
    };
    type_("a");
    let a = settle(&root);
    type_("");
    settle(&root);
    let (mut narrow, mut clear, mut block, mut back) = (vec![], vec![], vec![], vec![]);
    for _ in 0..9 {
        let r = until(&root, a, || type_("a"));
        narrow.push(r.0);
        pump(300);
        let r = until(&root, all, || type_(""));
        clear.push(r.0);
        block.push(r.1);
        pump(300);
    }
    for _ in 0..9 {
        // Coming back to the library reloads its data: count from the refresh until every cover is there again.
        let mut fb: Vec<gtk::FlowBox> = vec![];
        find(&root, false, &mut fb);
        let grid = fb.into_iter().find(|g| g.has_css_class("covers")).unwrap();
        let first = grid.first_child();
        let t = Instant::now();
        refresh();
        // Either the tiles were replaced and reloaded, or the data came back unchanged and they were kept.
        let c = glib::MainContext::default();
        loop {
            if !c.iteration(false) {
                std::thread::sleep(Duration::from_micros(50));
            }
            if grid.first_child() != first && covers(&root) == all {
                break;
            }
            if t.elapsed() > Duration::from_secs(3) {
                println!("  (tiles kept)");
                break;
            }
        }
        back.push(t.elapsed().as_secs_f64() * 1e3);
        pump(300);
    }
    println!("search 'a' until all art shown: {:.3} ms", med(narrow));
    println!("clear search until all art shown: {:.3} ms (UI thread blocked {:.3} ms)", med(clear), med(block));
    println!("return to library until all art shown: {:.3} ms", med(back));
    println!("memory at the end: {:.0} MB", mem_mb() - m0);
    println!("cover textures at the end: {:?}", texture_mb(&root));
}

/// Read a 40-page book of 1600×2400 pages start to end, close it, and again. Needs a display but no backend: port 9
/// answers nothing, so no real preferences or progress are touched.
#[test]
#[ignore]
fn bench_reader() {
    tune_malloc();
    adw::init().unwrap();
    let dir = std::env::temp_dir().join(format!("tsukiyo-bench-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (w, h) = (1600, 2400);
    for p in 0..40usize {
        let px: Vec<u8> = (0..w * h).flat_map(|i| [(i % w / 8 + p * 5) as u8, (i / w / 10) as u8, 90]).collect();
        gdk::MemoryTexture::new(w as i32, h as i32, gdk::MemoryFormat::R8g8b8, &glib::Bytes::from_owned(px), w * 3).save_to_png(dir.join(format!("{p:02}.png"))).unwrap();
    }
    let nav = adw::NavigationView::new();
    nav.add(&adw::NavigationPage::builder().title("home").child(&gtk::Box::new(gtk::Orientation::Vertical, 0)).build());
    let window = adw::ApplicationWindow::builder().default_width(1200).default_height(850).content(&nav).build();
    window.present();
    let ctx = Ctx { client: Client::new("9"), window, nav: nav.clone(), toasts: adw::ToastOverlay::new(), tasks: toast::stack(), prefs: Rc::default(), keys: Rc::new(config::Keymap::load()) };
    pump(500);
    let m0 = mem_mb();
    for mode in ["single", "vertical", "single", "vertical", "single", "vertical"] {
        reader::open(&ctx, reader::Open { title: "bench".into(), manga_id: None, chapters: vec![], index: 0, local: Some(dir.clone()) });
        pump(1500);
        reader::debug_action(&format!("mode:{mode}"));
        let (mut pages, mut mb, mut peak) = (0, 0.0, 0.0f64);
        for _ in 0..40 {
            reader::debug_action("next");
            pump(150);
            let held = reader::held().expect("reader open");
            (pages, mb) = (pages.max(held.0), f64::max(mb, held.1));
            peak = peak.max(mem_mb() - m0);
        }
        nav.pop();
        let t = Instant::now();
        while (reader::held().is_some() || nav.find_page("reader").is_some()) && t.elapsed() < Duration::from_secs(10) {
            pump(100);
        }
        pump(500);
        ctx.prefs.borrow_mut().clear(); // the saved position (this process only): start over
        println!("{mode}: held at most {pages} pages, {mb:.0} MB; process +{peak:.0} MB reading, +{:.0} MB closed; freed: {}", mem_mb() - m0, reader::held().is_none());
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A closed details page is freed. No backend (port 9), so this covers the page itself, not a loaded series.
#[test]
#[ignore]
fn bench_details_freed() {
    adw::init().unwrap();
    let nav = adw::NavigationView::new();
    nav.add(&adw::NavigationPage::builder().title("home").child(&gtk::Box::new(gtk::Orientation::Vertical, 0)).build());
    let window = adw::ApplicationWindow::builder().content(&nav).build();
    window.present();
    let ctx = Ctx { client: Client::new("9"), window, nav: nav.clone(), toasts: adw::ToastOverlay::new(), tasks: toast::stack(), prefs: Rc::default(), keys: Rc::new(config::Keymap::load()) };
    details::open(&ctx, 1);
    pump(1000);
    let page = nav.visible_page().unwrap();
    assert_eq!(page.tag().as_deref(), Some("details"));
    let content = page.child().unwrap().downgrade();
    let page = { let w = page.downgrade(); drop(page); w };
    nav.pop();
    pump(3000);
    assert!(page.upgrade().is_none() && content.upgrade().is_none(), "page {} content {}", page.upgrade().is_some(), content.upgrade().is_some());
}
