//! Native manga reader (SPEC §9): single/double/vertical, RTL/LTR, fit + zoom + pan, bounded cache, preloading, progress.
use crate::backend::Result;
use crate::pages::Pages;
use crate::{Ctx, s, texture};
use adw::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk};
use serde_json::json;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub enum Mode {
    #[default]
    Single,
    Double,
    Vertical,
}
#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub enum Fit {
    #[default]
    Page,
    Width,
    Height,
    Original,
}
const MODES: [(&str, Mode); 3] = [("single", Mode::Single), ("double", Mode::Double), ("vertical", Mode::Vertical)];
const FITS: [(&str, Fit); 4] = [("page", Fit::Page), ("width", Fit::Width), ("height", Fit::Height), ("original", Fit::Original)];

fn parse<T: Copy + PartialEq>(table: &[(&str, T)], v: &str, d: T) -> T {
    table.iter().find(|(k, _)| *k == v).map_or(d, |(_, t)| *t)
}
fn name<T: Copy + PartialEq>(table: &[(&'static str, T)], v: T) -> &'static str {
    table.iter().find(|(_, t)| *t == v).map_or("", |(k, _)| k)
}

pub struct Chapter {
    pub id: i64,
    pub name: String,
    pub last_page: usize,
    pub is_read: bool,
}

/// What to open. `chapters` is in reading order (oldest → newest).
pub struct Open {
    pub title: String,
    pub manga_id: Option<i64>,
    pub chapters: Vec<Chapter>,
    pub index: usize,
    pub local: Option<PathBuf>,
}

// ---------------------------------------------------------------- PageView: draws 1–2 textures with fit/zoom/pan.
mod imp {
    use super::*;
    #[derive(Default)]
    pub struct PageView {
        pub textures: RefCell<Vec<gdk::Texture>>,
        pub fit: Cell<Fit>,
        pub zoom: Cell<Option<f64>>,
        pub pan: Cell<(f64, f64)>,
    }
    #[glib::object_subclass]
    impl ObjectSubclass for PageView {
        const NAME: &'static str = "MdPageView";
        type Type = super::PageView;
        type ParentType = gtk::Widget;
    }
    impl ObjectImpl for PageView {}
    impl WidgetImpl for PageView {
        fn snapshot(&self, snap: &gtk::Snapshot) {
            let obj = self.obj();
            let Some((s, widths, hmax)) = obj.layout() else { return };
            let (w, h) = (obj.width() as f64, obj.height() as f64);
            let (cw, ch) = (widths.iter().sum::<f64>() * s, hmax * s);
            let (px, py) = obj.clamped_pan();
            let x0 = if cw <= w { (w - cw) / 2.0 } else { -px };
            let y0 = if ch <= h { (h - ch) / 2.0 } else { -py };
            let mut x = x0;
            for (t, wk) in self.textures.borrow().iter().zip(widths) {
                let rect = graphene::Rect::new(x as f32, y0 as f32, (wk * s) as f32, ch as f32);
                snap.append_scaled_texture(t, gsk::ScalingFilter::Trilinear, &rect);
                x += wk * s;
            }
        }
    }
}

glib::wrapper! {
    pub struct PageView(ObjectSubclass<imp::PageView>) @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl PageView {
    fn new() -> Self {
        let v: Self = glib::Object::new();
        v.set_hexpand(true);
        v.set_vexpand(true);
        v.set_focusable(true);
        v
    }

    /// (scale, per-texture widths normalised to the tallest height, tallest height)
    fn layout(&self) -> Option<(f64, Vec<f64>, f64)> {
        let tex = self.imp().textures.borrow();
        if tex.is_empty() {
            return None;
        }
        let hmax = tex.iter().map(|t| t.height()).max()? as f64;
        let widths: Vec<f64> = tex.iter().map(|t| t.width() as f64 * hmax / t.height().max(1) as f64).collect();
        let (w, h, tw) = (self.width().max(1) as f64, self.height().max(1) as f64, widths.iter().sum::<f64>());
        let s = match (self.imp().zoom.get(), self.imp().fit.get()) {
            (Some(z), _) => z,
            (None, Fit::Page) => (w / tw).min(h / hmax),
            (None, Fit::Width) => w / tw,
            (None, Fit::Height) => h / hmax,
            (None, Fit::Original) => 1.0,
        };
        Some((s, widths, hmax))
    }

    fn overflow(&self) -> (f64, f64) {
        let Some((s, widths, hmax)) = self.layout() else { return (0.0, 0.0) };
        ((widths.iter().sum::<f64>() * s - self.width() as f64).max(0.0), (hmax * s - self.height() as f64).max(0.0))
    }

    fn clamped_pan(&self) -> (f64, f64) {
        let (ox, oy) = self.overflow();
        let (px, py) = self.imp().pan.get();
        (px.clamp(0.0, ox), py.clamp(0.0, oy))
    }

    fn set_pan(&self, x: f64, y: f64) {
        self.imp().pan.set((x, y));
        self.imp().pan.set(self.clamped_pan());
        self.queue_draw();
    }

    /// Scroll vertically by `dy`; false if already at that edge (caller turns the page instead).
    fn scroll_by(&self, dy: f64) -> bool {
        let (px, py) = self.clamped_pan();
        let (_, oy) = self.overflow();
        if (dy > 0.0 && py >= oy - 0.5) || (dy < 0.0 && py <= 0.5) {
            return false;
        }
        self.set_pan(px, py + dy);
        true
    }

    /// New pages. `from_end`: start panned to the bottom (going backwards). `rtl`: start at the right edge.
    fn set_pages(&self, t: Vec<gdk::Texture>, from_end: bool, rtl: bool) {
        *self.imp().textures.borrow_mut() = t;
        self.imp().pan.set((if rtl { f64::MAX } else { 0.0 }, if from_end { f64::MAX } else { 0.0 }));
        self.imp().pan.set(self.clamped_pan());
        self.queue_draw();
    }

    fn set_fit(&self, f: Fit) {
        self.imp().fit.set(f);
        self.imp().zoom.set(None);
        self.queue_draw();
    }

    fn zoom_by(&self, k: f64) {
        let cur = self.layout().map_or(1.0, |l| l.0);
        self.imp().zoom.set(Some((cur * k).clamp(0.05, 16.0)));
        self.set_pan(self.imp().pan.get().0, self.imp().pan.get().1);
    }
}

// ---------------------------------------------------------------- Reader state
struct R {
    ctx: Ctx,
    o: RefCell<Open>,
    pages: RefCell<Arc<Pages>>,
    cur: Cell<usize>,
    mode: Cell<Mode>,
    rtl: Cell<bool>,
    fit: Cell<Fit>,
    /// Bumped on chapter change so late loads from the previous chapter are dropped.
    generation: Cell<u64>,
    cache: RefCell<(HashMap<usize, gdk::Texture>, VecDeque<usize>)>,
    loading: RefCell<HashSet<usize>>,
    failed: RefCell<HashMap<usize, String>>,
    save_gen: Cell<u64>,
    restore_frac: Cell<f64>,
    /// Vertical mode: a scroll_to is waiting for layout; scroll events until then are not reading progress.
    restoring: Cell<bool>,
    view: PageView,
    stack: gtk::Stack,
    vscroll: gtk::ScrolledWindow,
    vclamp: adw::Clamp,
    vbox: gtk::Box,
    vpics: RefCell<Vec<gtk::Picture>>,
    spinner: gtk::Spinner,
    error: gtk::Label,
    title: adw::WindowTitle,
    scale: gtk::Scale,
    page_label: gtk::Label,
    toolbar: adw::ToolbarView,
    syncing_scale: Cell<bool>,
    /// Chapters currently laid out back to back (one in paged modes, several in continuous vertical reading).
    segs: RefCell<Vec<Seg>>,
    appending: Cell<bool>,
    end_marker: RefCell<Option<gtk::Widget>>,
    /// "Auto" reading mode: pick vertical once the first page turns out to be a tall webtoon strip.
    auto_pending: Cell<bool>,
    start_override: Cell<Option<usize>>,
    mode_dd: gtk::DropDown,
    autoscroll: RefCell<Option<gtk::TickCallbackId>>,
    auto_last: Cell<i64>,
    auto_wait: Cell<f64>,
    auto_btn: gtk::ToggleButton,
    speed: gtk::Scale,
    /// Fit and direction only mean something in paged modes; hidden in vertical scroll.
    paged_controls: Vec<gtk::Widget>,
}

#[derive(Clone, Copy, Debug)]
struct Seg {
    chapter: usize,
    start: usize,
    len: usize,
}

impl R {
    fn n(&self) -> usize {
        self.pages.borrow().len()
    }

    /// The chapter segment containing global page index g.
    fn seg_of(&self, g: usize) -> Seg {
        let segs = self.segs.borrow();
        segs.iter().rev().find(|s| g >= s.start).copied().or_else(|| segs.first().copied()).unwrap_or(Seg { chapter: 0, start: 0, len: self.n() })
    }

    fn cache_cap(&self) -> usize {
        self.ctx.pref_n("md.reader.cache_pages", 12).max(3)
    }

    fn cached(&self, i: usize) -> Option<gdk::Texture> {
        self.cache.borrow().0.get(&i).cloned()
    }

    fn is_wide(&self, i: usize) -> bool {
        self.cached(i).is_some_and(|t| t.width() > t.height())
    }

    /// Double mode: first index of each spread, walked from the cover so pairing never depends on where you entered
    /// (cover alone, landscape pages alone, otherwise pairs). Unknown page sizes count as portrait until loaded.
    fn spread_starts(&self) -> Vec<usize> {
        let n = self.n();
        let mut starts = vec![0];
        let mut i = 1;
        while i < n {
            starts.push(i);
            i += if i + 1 >= n || self.is_wide(i) || self.is_wide(i + 1) { 1 } else { 2 };
        }
        starts
    }

    /// Pages shown together with page i.
    fn shown(&self, i: usize) -> Vec<usize> {
        if self.mode.get() != Mode::Double || self.n() == 0 {
            return vec![i];
        }
        let starts = self.spread_starts();
        let k = starts.partition_point(|&s| s <= i).saturating_sub(1);
        let end = starts.get(k + 1).copied().unwrap_or(self.n());
        (starts[k]..end).collect()
    }

    fn prev_index(&self, i: usize) -> usize {
        let first = self.shown(i)[0];
        if first == 0 { 0 } else { self.shown(first - 1)[0] }
    }

    fn insert(&self, i: usize, t: gdk::Texture) {
        let cap = self.cache_cap();
        let mut c = self.cache.borrow_mut();
        c.0.insert(i, t);
        c.1.retain(|&x| x != i);
        c.1.push_back(i);
        // Evict least-recently-used pages that are not near the current one.
        let cur = self.cur.get();
        while c.0.len() > cap {
            let Some(pos) = c.1.iter().position(|&x| x.abs_diff(cur) > 2) else { break };
            let old = c.1.remove(pos).unwrap();
            c.0.remove(&old);
        }
    }

    fn request(self: &Rc<Self>, i: usize) {
        if i >= self.n() || self.cached(i).is_some() || self.failed.borrow().contains_key(&i) || !self.loading.borrow_mut().insert(i) {
            return;
        }
        let (pages, generation, weak) = (self.pages.borrow().clone(), self.generation.get(), Rc::downgrade(self));
        self.ctx.run(
            move |c| Ok(pages.load(&c, i).and_then(texture).map_err(|e| e.to_string())),
            move |r: std::result::Result<gdk::Texture, String>| {
                let Some(me) = weak.upgrade() else { return };
                if me.generation.get() != generation {
                    return;
                }
                me.loading.borrow_mut().remove(&i);
                match r {
                    Ok(t) => {
                        if let Some(p) = me.vpics.borrow().get(i) {
                            me.set_vpic(i, p, Some(&t));
                        }
                        // Auto mode: a first page much taller than wide is a webtoon strip → vertical scroll.
                        // Webtoon slices aren't always 2:1, so a long chapter (60+ images) counts as a strip too.
                        let strip = t.height() * 10 > t.width() * 18 || me.n() >= 60;
                        if me.auto_pending.replace(false) && strip && me.mode.get() != Mode::Vertical {
                            me.insert(i, t);
                            me.mode_dd.set_selected(2); // runs the mode handler (applies + remembers it for this series)
                            return;
                        }
                        me.insert(i, t);
                    }
                    Err(e) => {
                        me.failed.borrow_mut().insert(i, e);
                    }
                }
                if me.mode.get() != Mode::Vertical && me.shown(me.cur.get()).contains(&i) {
                    me.render(false);
                }
            },
        );
    }

    fn preload(self: &Rc<Self>) {
        let cur = self.cur.get();
        let (next, prev) = (self.ctx.pref_n("md.reader.preload_next", 3), self.ctx.pref_n("md.reader.preload_prev", 1));
        let span = if self.mode.get() == Mode::Double { 2 } else { 1 };
        for i in self.shown(cur) {
            self.request(i);
        }
        for k in 1..=next * span {
            self.request(cur + k);
        }
        for k in 1..=prev * span {
            if let Some(i) = cur.checked_sub(k) {
                self.request(i);
            }
        }
    }

    /// Paged modes: draw the current page(s).
    fn render(self: &Rc<Self>, from_end: bool) {
        let shown = self.shown(self.cur.get());
        let tex: Option<Vec<gdk::Texture>> = shown.iter().map(|&i| self.cached(i)).collect();
        let err = shown.iter().find_map(|i| self.failed.borrow().get(i).cloned());
        self.error.set_visible(err.is_some());
        self.error.set_text(&err.map(|e| format!("Page failed to load: {e}")).unwrap_or_default());
        self.spinner.set_visible(tex.is_none() && !self.error.is_visible());
        if let Some(mut t) = tex {
            if self.rtl.get() {
                t.reverse();
            }
            self.view.set_pages(t, from_end, self.rtl.get());
        }
        self.preload();
        self.update_labels();
    }

    fn update_labels(&self) {
        let cur = self.cur.get();
        let seg = self.seg_of(cur);
        let (n, local) = (seg.len, cur - seg.start);
        let shown = self.shown(cur);
        let last = shown.last().copied().unwrap_or(cur) - seg.start;
        self.page_label.set_text(&if shown.len() == 2 { format!("{}–{} / {n}", local + 1, last + 1) } else { format!("{} / {n}", local + 1) });
        self.syncing_scale.set(true);
        self.scale.set_range(1.0, n.max(2) as f64);
        self.scale.set_value((local + 1) as f64);
        self.syncing_scale.set(false);
        let o = self.o.borrow();
        let chapter = o.chapters.get(seg.chapter).map_or(String::new(), |c| c.name.clone());
        self.title.set_title(&o.title);
        self.title.set_subtitle(&chapter);
    }

    fn go(self: &Rc<Self>, i: usize, from_end: bool) {
        let i = i.min(self.n().saturating_sub(1));
        self.cur.set(i);
        if self.mode.get() == Mode::Vertical {
            self.scroll_to(i, 0.0);
        } else {
            self.render(from_end);
        }
        self.schedule_save();
    }

    fn next(self: &Rc<Self>) {
        if self.mode.get() == Mode::Vertical {
            return self.vertical_step(0.9);
        }
        if self.view.scroll_by(self.view.height() as f64 * 0.9) {
            return;
        }
        let nx = self.shown(self.cur.get()).last().map_or(0, |l| l + 1);
        if nx >= self.n() {
            return self.switch_chapter(1);
        }
        self.go(nx, false);
    }

    fn prev(self: &Rc<Self>) {
        if self.mode.get() == Mode::Vertical {
            return self.vertical_step(-0.9);
        }
        if self.view.scroll_by(-(self.view.height() as f64) * 0.9) {
            return;
        }
        if self.cur.get() == 0 {
            return self.switch_chapter(-1);
        }
        self.go(self.prev_index(self.cur.get()), true);
    }

    /// Page jump (no in-page scrolling), used by left/right in vertical mode.
    fn jump(self: &Rc<Self>, forward: bool) {
        if self.mode.get() != Mode::Vertical {
            return if forward { self.next() } else { self.prev() };
        }
        let cur = self.cur.get();
        if forward && cur + 1 < self.n() {
            self.go(cur + 1, false)
        } else if !forward && cur > 0 {
            self.go(cur - 1, false)
        } else if forward {
            self.maybe_append()
        } else {
            self.switch_chapter(-1)
        }
    }

    fn switch_chapter(self: &Rc<Self>, delta: isize) {
        let (idx, len) = {
            let o = self.o.borrow();
            (o.index as isize + delta, o.chapters.len() as isize)
        };
        if idx < 0 || idx >= len {
            self.ctx.toast(if delta > 0 { "[END] No next chapter" } else { "[START] No previous chapter" });
            return;
        }
        self.save_now();
        let base = self.seg_of(self.cur.get()).chapter as isize; // in continuous mode the visible chapter, not the first loaded
        let idx = (base + delta).clamp(0, len - 1) as usize;
        self.o.borrow_mut().index = idx;
        self.load_chapter(delta < 0);
    }

    // ------------------------------------------------ vertical (webtoon) mode
    /// Column width in vertical mode (viewport width, capped by the webtoon width setting).
    fn column_width(&self) -> f64 {
        (self.vscroll.width() as f64).min(self.vclamp.maximum_size() as f64).max(100.0)
    }

    /// Pictures get explicit heights (width × aspect): GtkPicture with can-shrink reports no height-for-width here.
    fn set_vpic(&self, i: usize, p: &gtk::Picture, t: Option<&gdk::Texture>) {
        let old_h = p.height_request();
        p.set_paintable(t);
        // Unloaded pages keep their height so the layout doesn't jump.
        let Some(t) = t else { return };
        let new_h = (self.column_width() * t.height() as f64 / t.width().max(1) as f64).round() as i32;
        p.set_size_request(-1, new_h);
        // Keep the viewport steady when a page above it changes height.
        if i < self.cur.get() && old_h != new_h {
            let adj = self.vscroll.vadjustment();
            adj.set_value(adj.value() + (new_h - old_h) as f64);
        }
    }

    fn relayout_vertical(&self) {
        for p in self.vpics.borrow().iter() {
            if let Some(t) = p.paintable().and_downcast::<gdk::Texture>() {
                p.set_size_request(-1, (self.column_width() * t.height() as f64 / t.width().max(1) as f64).round() as i32);
            } else {
                p.set_size_request(-1, (self.column_width() * 1.45) as i32);
            }
        }
    }

    fn build_vertical(self: &Rc<Self>) {
        while let Some(c) = self.vbox.first_child() {
            self.vbox.remove(&c);
        }
        let pics: Vec<gtk::Picture> = (0..self.n())
            .map(|i| {
                let p = gtk::Picture::builder().can_shrink(true).content_fit(gtk::ContentFit::Contain).height_request((self.column_width() * 1.45) as i32).alternative_text(format!("Page {}", i + 1)).build();
                self.vbox.append(&p);
                p
            })
            .collect();
        self.vclamp.set_maximum_size(self.ctx.pref_n("md.reader.webtoon_width", 900) as i32);
        for (i, p) in pics.iter().enumerate() {
            if let Some(t) = self.cached(i) {
                p.set_paintable(Some(&t));
            }
        }
        *self.vpics.borrow_mut() = pics;
        self.relayout_vertical();
    }

    fn page_bounds(&self, i: usize) -> Option<(f64, f64)> {
        let p = self.vpics.borrow().get(i)?.clone();
        let b = p.compute_bounds(&self.vbox)?;
        Some((b.y() as f64, b.height() as f64))
    }

    fn scroll_to(self: &Rc<Self>, i: usize, frac: f64) {
        self.request(i);
        self.restoring.set(true);
        let weak = Rc::downgrade(self);
        let tries = Cell::new(0);
        // Wait until the column is laid out (non-zero size), so page bounds are real. A position inside the page
        // also needs the page's own image: placeholders are 1.45 × width, real webtoon pages often several times that.
        self.vbox.add_tick_callback(move |_, _| {
            let Some(me) = weak.upgrade() else { return glib::ControlFlow::Break };
            tries.set(tries.get() + 1);
            let total: f64 = me.vpics.borrow().iter().map(|p| p.height_request() as f64).sum();
            let real = |h: f64| frac == 0.0 || me.vpics.borrow().get(i).is_some_and(|p| p.paintable().is_some() && (h - p.height_request() as f64).abs() < 1.0);
            let give_up = tries.get() > if frac == 0.0 { 120 } else { 900 }; // ~2 s / ~15 s at 60 fps
            match me.page_bounds(i) {
                // The adjustment (and the column's allocation) lag the pages' size requests by a frame or more; setting
                // a value before they catch up clamps it to the old, shorter height.
                Some((y, h)) if h > 0.0 && me.vscroll.vadjustment().upper() + 1.0 >= total && (real(h) || give_up) => {
                    me.vscroll.vadjustment().set_value(y + frac * h);
                    me.restoring.set(false);
                    me.on_vscroll();
                    glib::ControlFlow::Break
                }
                _ if give_up => {
                    me.restoring.set(false);
                    glib::ControlFlow::Break
                }
                _ => glib::ControlFlow::Continue,
            }
        });
    }

    fn vertical_step(self: &Rc<Self>, k: f64) {
        let adj = self.vscroll.vadjustment();
        let target = adj.value() + adj.page_size() * k;
        if k > 0.0 && adj.value() + adj.page_size() >= adj.upper() - 1.0 {
            return self.maybe_append();
        }
        if k < 0.0 && adj.value() <= 0.0 {
            return self.switch_chapter(-1);
        }
        adj.set_value(target);
    }

    fn on_vscroll(self: &Rc<Self>) {
        let adj = self.vscroll.vadjustment();
        let probe = adj.value() + adj.page_size() * 0.3;
        let n = self.n();
        let found = || (0..n).find(|&i| self.page_bounds(i).is_some_and(|(y, h)| probe >= y && probe < y + h));
        let cur = if self.restoring.get() { None } else { found() }.unwrap_or(self.cur.get());
        if cur != self.cur.get() {
            let (old, new) = (self.seg_of(self.cur.get()), self.seg_of(cur));
            if new.chapter > old.chapter {
                self.mark_read(old); // scrolled past a whole chapter
            }
            self.cur.set(cur);
            self.schedule_save();
        }
        // Continuous reading: start loading the next chapter while the last pages are on screen.
        if n > 0 && cur + 3 >= n {
            self.maybe_append();
        }
        self.preload();
        // Unload far pages to bound memory; keep their height so the layout doesn't jump.
        let keep = self.ctx.pref_n("md.reader.preload_next", 3) + 2;
        for (i, p) in self.vpics.borrow().iter().enumerate() {
            if i.abs_diff(cur) > keep && p.paintable().is_some() {
                self.set_vpic(i, p, None);
            } else if i.abs_diff(cur) <= keep && p.paintable().is_none() {
                if let Some(t) = self.cached(i) {
                    self.set_vpic(i, p, Some(&t));
                }
            }
        }
        self.update_labels();
    }

    // ------------------------------------------------ mode/fit/direction
    fn apply_mode(self: &Rc<Self>) {
        let v = self.mode.get() == Mode::Vertical;
        self.restoring.set(false); // a pending vertical restore's tick callback stops running once its view is hidden
        for w in &self.paged_controls {
            w.set_visible(!v);
        }
        self.stack.set_visible_child_name(if v { "vertical" } else { "paged" });
        if v {
            self.spinner.set_visible(false);
            self.error.set_visible(false);
            self.build_vertical();
            let f = self.restore_frac.replace(0.0);
            self.scroll_to(self.cur.get(), f);
        } else if self.segs.borrow().len() > 1 {
            let seg = self.seg_of(self.cur.get());
            self.start_override.set(Some(self.cur.get() - seg.start));
            self.o.borrow_mut().index = seg.chapter;
            self.load_chapter(false);
        } else {
            self.vpics.borrow_mut().clear();
            while let Some(c) = self.vbox.first_child() {
                self.vbox.remove(&c);
            }
            self.view.set_fit(self.fit.get());
            self.render(false);
            self.view.grab_focus();
        }
    }

    fn save_setting(&self, key: &str, value: &str) {
        let Some(m) = self.o.borrow().manga_id else {
            return self.ctx.set_pref(&format!("md.reader.{key}"), value);
        };
        let (k, v) = (format!("md.{key}"), value.to_string());
        self.ctx.run(move |c| c.gql("mutation($m:Int!,$k:String!,$v:String!){setMangaMeta(input:{meta:{mangaId:$m,key:$k,value:$v}}){clientMutationId}}", json!({"m": m, "k": k, "v": v})), |_| ());
    }

    // ------------------------------------------------ progress (SPEC §9.8, §9.9)
    fn schedule_save(self: &Rc<Self>) {
        let g = self.save_gen.get() + 1;
        self.save_gen.set(g);
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(std::time::Duration::from_millis(800), move || {
            if let Some(me) = weak.upgrade().filter(|m| m.save_gen.get() == g) {
                me.save_now();
            }
        });
    }

    fn save_now(&self) {
        let cur = self.cur.get();
        if self.n() == 0 || self.restoring.get() {
            return;
        }
        let seg = self.seg_of(cur);
        let n = seg.len;
        let last = self.shown(cur).last().copied().unwrap_or(cur) - seg.start;
        // Vertical: save the page at the top of the viewport and how far into it the top is, which is exactly what
        // scroll_to restores (`cur` is probed lower down the viewport and would drift the position on every reopen).
        let (cur, frac) = if self.mode.get() == Mode::Vertical {
            let top = self.vscroll.vadjustment().value();
            (seg.start..seg.start + seg.len)
                .find_map(|i| self.page_bounds(i).filter(|&(y, h)| top >= y && top < y + h).map(|(y, h)| (i, ((top - y) / h.max(1.0)).clamp(0.0, 1.0))))
                .unwrap_or((cur, 0.0))
        } else {
            (cur, 0.0)
        };
        let local = cur - seg.start;
        let o = self.o.borrow();
        if let Some(path) = &o.local {
            return self.ctx.set_pref(&format!("md.local.{}", path.display()), &format!("{local} {frac:.4}"));
        }
        let Some(ch) = o.chapters.get(seg.chapter) else { return };
        let cur = local;
        let (id, done, manga) = (ch.id, last + 1 >= n, o.manga_id);
        self.ctx.run(
            move |c| {
                let patch = if done { json!({"lastPageRead": cur, "isRead": true}) } else { json!({"lastPageRead": cur}) };
                c.gql("mutation($i:Int!,$p:UpdateChapterPatchInput!){updateChapter(input:{id:$i,patch:$p}){clientMutationId}}", json!({"i": id, "p": patch}))?;
                if let (true, Some(m)) = (done, manga) {
                    c.track_progress(m)?;
                }
                c.gql("mutation($i:Int!,$v:String!){setChapterMeta(input:{meta:{chapterId:$i,key:\"md.scroll\",value:$v}}){clientMutationId}}", json!({"i": id, "v": format!("{frac:.4}")}))
            },
            |_| (),
        );
    }

    // ------------------------------------------------ loading a chapter / file
    fn load_chapter(self: &Rc<Self>, at_end: bool) {
        self.generation.set(self.generation.get() + 1);
        self.cache.borrow_mut().0.clear();
        self.cache.borrow_mut().1.clear();
        self.loading.borrow_mut().clear();
        self.failed.borrow_mut().clear();
        self.view.set_pages(vec![], false, false);
        self.spinner.set_visible(true);
        let (local, ch) = {
            let o = self.o.borrow();
            (o.local.clone(), o.chapters.get(o.index).map(|c| (c.id, if c.is_read { 0 } else { c.last_page })))
        };
        let saved_local = local.as_ref().map(|p| self.ctx.pref(&format!("md.local.{}", p.display()), "0 0"));
        let weak = Rc::downgrade(self);
        let generation = self.generation.get();
        self.ctx.run(
            move |c| -> Result<(Pages, usize, f64)> {
                if let Some(p) = local {
                    let mut it = saved_local.as_deref().unwrap_or("0 0").split(' ');
                    let page = it.next().and_then(|x| x.parse().ok()).unwrap_or(0);
                    let frac = it.next().and_then(|x| x.parse().ok()).unwrap_or(0.0);
                    return Ok((Pages::open(&p)?, page, frac));
                }
                let (id, _stale) = ch.ok_or("no chapter")?;
                let pages = c.pages(id)?;
                // Read the saved position fresh: the chapter list we were opened with may predate the last session.
                let ch = &c.gql("query($i:Int!){chapter(id:$i){isRead lastPageRead meta{key value}}}", json!({"i": id}))?["chapter"];
                let (read, last) = (ch["isRead"] == true, ch["lastPageRead"].as_u64().unwrap_or(0) as usize);
                let frac = crate::arr(&ch["meta"]).iter().find(|m| m["key"] == "md.scroll").and_then(|m| s(&m["value"]).parse().ok()).unwrap_or(0.0);
                // A finished chapter starts over; an unfinished one resumes at its page and scroll offset.
                let (last, frac) = if read && last + 1 >= pages.len() { (0, 0.0) } else { (last, frac) };
                Ok((Pages::Remote(pages), last, frac))
            },
            move |(pages, start, frac)| {
                let Some(me) = weak.upgrade().filter(|m| m.generation.get() == generation) else { return };
                let n = pages.len();
                *me.pages.borrow_mut() = Arc::new(Pages::Concat(vec![Arc::new(pages)]));
                *me.segs.borrow_mut() = vec![Seg { chapter: me.o.borrow().index, start: 0, len: n }];
                me.appending.set(false);
                me.end_marker.borrow_mut().take();
                let start = me.start_override.take().unwrap_or(start);
                let start = if at_end { n.saturating_sub(1) } else { start.min(n.saturating_sub(1)) };
                me.cur.set(start);
                me.restore_frac.set(frac);
                me.apply_mode();
            },
        );
    }

    /// Mark a fully scrolled-past chapter as read (continuous mode) and push progress to trackers.
    fn mark_read(&self, seg: Seg) {
        let o = self.o.borrow();
        let (Some(ch), manga) = (o.chapters.get(seg.chapter), o.manga_id) else { return };
        let (id, last) = (ch.id, seg.len.saturating_sub(1));
        self.ctx.run(
            move |c| {
                c.gql("mutation($i:Int!,$p:Int!){updateChapter(input:{id:$i,patch:{isRead:true,lastPageRead:$p}}){clientMutationId}}", json!({"i": id, "p": last}))?;
                match manga {
                    Some(m) => c.track_progress(m),
                    None => Ok(json!(null)),
                }
            },
            |_| (),
        );
    }

    /// Vertical mode: append the next chapter below the current one, or show the end marker if there is none.
    fn maybe_append(self: &Rc<Self>) {
        if self.mode.get() != Mode::Vertical || self.appending.get() || self.end_marker.borrow().is_some() {
            return;
        }
        let next = self.segs.borrow().last().map_or(0, |s| s.chapter + 1);
        let (id, name) = {
            let o = self.o.borrow();
            match o.chapters.get(next) {
                Some(c) if o.local.is_none() => (c.id, c.name.clone()),
                _ => {
                    drop(o);
                    let l = gtk::Label::builder().label("[END] No next chapter").margin_top(48).margin_bottom(96).build();
                    l.add_css_class("eyebrow");
                    self.vbox.append(&l);
                    *self.end_marker.borrow_mut() = Some(l.upcast());
                    return;
                }
            }
        };
        self.appending.set(true);
        let (weak, generation) = (Rc::downgrade(self), self.generation.get());
        self.ctx.run_or(
            move |c| c.pages(id),
            move |urls| {
                let Some(me) = weak.upgrade().filter(|m| m.generation.get() == generation && m.mode.get() == Mode::Vertical) else { return };
                let start = me.n();
                let len = urls.len();
                let parts = match &**me.pages.borrow() {
                    Pages::Concat(v) => v.clone(),
                    other => vec![Arc::new(match other { Pages::Remote(u) => Pages::Remote(u.clone()), _ => return })],
                };
                let mut parts = parts;
                parts.push(Arc::new(Pages::Remote(urls)));
                *me.pages.borrow_mut() = Arc::new(Pages::Concat(parts));
                me.segs.borrow_mut().push(Seg { chapter: next, start, len });
                let divider = gtk::Label::builder().label(format!("— {name} —")).margin_top(32).margin_bottom(32).build();
                divider.add_css_class("eyebrow");
                me.vbox.append(&divider);
                let mut pics = me.vpics.borrow_mut();
                for i in 0..len {
                    let p = gtk::Picture::builder().can_shrink(true).content_fit(gtk::ContentFit::Contain).height_request((me.column_width() * 1.45) as i32).alternative_text(format!("{name}, page {}", i + 1)).build();
                    me.vbox.append(&p);
                    pics.push(p);
                }
                drop(pics);
                me.appending.set(false);
                me.preload();
            },
            {
                let weak = Rc::downgrade(self);
                move |_| { if let Some(me) = weak.upgrade() { me.appending.set(false) } }
            },
        );
    }

    // ------------------------------------------------ autoscroll
    fn set_autoscroll(self: &Rc<Self>, on: bool) {
        let old = self.autoscroll.borrow_mut().take();
        if let Some(id) = old {
            id.remove();
        }
        self.speed.set_visible(on);
        if !on {
            self.auto_btn.set_active(false); // handler sees a consistent state → no re-entry
            return;
        }
        self.auto_last.set(0);
        self.auto_wait.set(0.0);
        let weak = Rc::downgrade(self);
        let id = self.toolbar.add_tick_callback(move |_, clock| {
            let Some(me) = weak.upgrade() else { return glib::ControlFlow::Break };
            let now = clock.frame_time();
            let dt = match me.auto_last.replace(now) {
                0 => 0.0,
                prev => ((now - prev) as f64 / 1e6).min(0.1),
            };
            me.auto_step(dt);
            glib::ControlFlow::Continue
        });
        *self.autoscroll.borrow_mut() = Some(id);
        self.auto_btn.set_active(true);
    }

    /// One autoscroll frame: scroll at `speed` px/s; in paged modes pause briefly at a page's end, then turn it.
    fn auto_step(self: &Rc<Self>, dt: f64) {
        let px = self.speed.value() * dt;
        if self.mode.get() == Mode::Vertical {
            let adj = self.vscroll.vadjustment();
            if adj.value() + adj.page_size() >= adj.upper() - 1.0 {
                if self.end_marker.borrow().is_some() {
                    self.set_autoscroll(false);
                } else {
                    self.maybe_append();
                }
                return;
            }
            adj.set_value(adj.value() + px);
        } else if !self.view.scroll_by(px) {
            self.auto_wait.set(self.auto_wait.get() + dt);
            if self.auto_wait.get() > 1.5 {
                self.auto_wait.set(0.0);
                self.next();
            }
        }
    }

    fn action(self: &Rc<Self>, a: &str) -> bool {
        // Webtoon scroll is always top-to-bottom: left/right mean previous/next there.
        let rtl = self.rtl.get() && self.mode.get() != Mode::Vertical;
        match a {
            "next" => self.next(),
            "prev" => self.prev(),
            "right" => self.jump(!rtl),
            "left" => self.jump(rtl),
            "first" => self.go(0, false),
            "last" => self.go(self.n().saturating_sub(1), false),
            "next_chapter" => self.switch_chapter(1),
            "cycle_mode" => self.mode_dd.set_selected((self.mode_dd.selected() + 1) % 3),
            "toggle_direction" => {
                if let Some(d) = self.paged_controls.get(1).and_then(|w| w.downcast_ref::<gtk::DropDown>()) {
                    d.set_selected(1 - d.selected().min(1));
                }
            }
            "autoscroll" => {
                let on = self.autoscroll.borrow().is_none();
                self.set_autoscroll(on);
            }
            "autoscroll_faster" | "autoscroll_slower" => {
                let v = self.speed.value() * if a == "autoscroll_faster" { 1.25 } else { 0.8 };
                self.speed.set_value(v.clamp(10.0, 2000.0));
                let off = self.autoscroll.borrow().is_none();
                if off {
                    self.set_autoscroll(true);
                }
            }
            "prev_chapter" => self.switch_chapter(-1),
            "zoom_in" | "zoom_out" | "zoom_reset" if self.mode.get() == Mode::Vertical => {
                let w = self.vclamp.maximum_size() as f64;
                let w = match a {
                    "zoom_in" => w * 1.25,
                    "zoom_out" => w / 1.25,
                    _ => 900.0,
                };
                self.vclamp.set_maximum_size(w.clamp(200.0, 8000.0) as i32);
                self.relayout_vertical();
                self.ctx.set_pref("md.reader.webtoon_width", &(w.clamp(200.0, 8000.0) as i32).to_string());
            }
            "zoom_in" => self.view.zoom_by(1.25),
            "zoom_out" => self.view.zoom_by(1.0 / 1.25),
            "zoom_reset" => self.view.set_fit(self.fit.get()),
            "fullscreen" => {
                let w = &self.ctx.window;
                if w.is_fullscreen() { w.unfullscreen() } else { w.fullscreen() } // bars follow via the fullscreened notify
            }
            "toggle_overlay" => {
                let r = !self.toolbar.reveals_top_bars();
                self.toolbar.set_reveal_top_bars(r);
                self.toolbar.set_reveal_bottom_bars(r);
            }
            "exit" => {
                if self.ctx.window.is_fullscreen() {
                    self.ctx.window.unfullscreen();
                } else {
                    self.ctx.nav.pop();
                }
            }
            _ => return false,
        }
        true
    }
}

#[cfg(debug_assertions)]
thread_local! {
    static CURRENT: RefCell<std::rc::Weak<R>> = RefCell::new(std::rc::Weak::new());
}

/// Dev-only: run a reader action on the open reader (MD_ACTIONS); "mode:<single|double|vertical>" switches mode.
#[cfg(debug_assertions)]
pub fn debug_action(a: &str) {
    let Some(r) = CURRENT.with_borrow(|w| w.upgrade()) else { return };
    if let Some(m) = a.strip_prefix("mode:") {
        r.mode.set(parse(&MODES, m, Mode::Single));
        return r.apply_mode();
    }
    if a == "rtl" || a == "ltr" {
        r.rtl.set(a == "rtl");
        return r.render(false);
    }
    r.action(a);
    eprintln!("debug: {a} -> page {} / {} shown {:?}", r.cur.get(), r.n(), r.shown(r.cur.get()));
}

fn dropdown(items: &[&str], selected: usize) -> gtk::DropDown {
    let d = gtk::DropDown::from_strings(items);
    d.set_selected(selected as u32);
    d.set_valign(gtk::Align::Center);
    d
}

pub fn open(ctx: &Ctx, o: Open) {
    // Per-manga reader settings live in manga meta (md.mode/md.dir/md.fit); defaults in global prefs.
    let manga = o.manga_id;
    let ctx2 = ctx.clone();
    ctx.run(
        move |c| match manga {
            Some(m) => Ok(c.gql("query($m:Int!){manga(id:$m){meta{key value}}}", json!({"m": m}))?["manga"]["meta"].clone()),
            None => Ok(json!([])),
        },
        move |meta| {
            let get = |k: &str| crate::arr(&meta).iter().find(|m| m["key"] == format!("md.{k}")).map(|m| s(&m["value"])).unwrap_or_else(|| ctx2.pref(&format!("md.reader.{k}"), ""));
            // "auto" (the default): start single-page, switch to vertical if the first page is a tall strip.
            let mode = get("mode");
            let auto = mode.is_empty() || mode == "auto";
            build(&ctx2, o, parse(&MODES, &mode, Mode::Single), auto, get("dir") != "ltr", parse(&FITS, &get("fit"), Fit::Page));
        },
    );
}

fn build(ctx: &Ctx, o: Open, mode: Mode, auto: bool, rtl: bool, fit: Fit) {
    let view = PageView::new();
    let spinner = gtk::Spinner::builder().spinning(true).width_request(48).height_request(48).halign(gtk::Align::Center).valign(gtk::Align::Center).build();
    let error = gtk::Label::builder().wrap(true).halign(gtk::Align::Center).valign(gtk::Align::Center).visible(false).build();
    error.add_css_class("error");
    let paged = gtk::Overlay::builder().child(&view).build();
    paged.add_overlay(&spinner);
    paged.add_overlay(&error);
    let vbox = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let vclamp = adw::Clamp::builder().child(&vbox).maximum_size(900).tightening_threshold(10000).build();
    let vscroll = gtk::ScrolledWindow::builder().child(&vclamp).hscrollbar_policy(gtk::PolicyType::Never).focusable(true).build();
    let stack = gtk::Stack::new();
    stack.add_named(&paged, Some("paged"));
    stack.add_named(&vscroll, Some("vertical"));
    stack.add_css_class("reader");

    let title = adw::WindowTitle::new(&o.title, "");
    let header = adw::HeaderBar::builder().title_widget(&title).build();
    let mode_dd = dropdown(&["Single page", "Double page", "Vertical scroll"], MODES.iter().position(|m| m.1 == mode).unwrap_or(0));
    let fit_dd = dropdown(&["Fit page", "Fit width", "Fit height", "Original size"], FITS.iter().position(|f| f.1 == fit).unwrap_or(0));
    let dir_dd = dropdown(&["Left to right", "Right to left"], rtl as usize);
    // The header's only left-side control is Back; chapter navigation lives in the bottom bar with text labels,
    // so it can't be mistaken for Back.
    let prev_ch = gtk::Button::builder().label("‹ Prev chapter").tooltip_text("Previous chapter ([ or P)").build();
    let next_ch = gtk::Button::builder().label("Next chapter ›").tooltip_text("Next chapter (] or N)").build();
    prev_ch.add_css_class("flat");
    next_ch.add_css_class("flat");
    let full = gtk::Button::builder().icon_name("view-fullscreen-symbolic").tooltip_text("Fullscreen (F)").build();
    let auto_btn = gtk::ToggleButton::builder().icon_name("media-playback-start-symbolic").tooltip_text("Autoscroll (A; , and . change speed)").build();
    header.pack_end(&full);
    header.pack_end(&auto_btn);
    header.pack_end(&dir_dd);
    header.pack_end(&fit_dd);
    header.pack_end(&mode_dd);
    let scale = gtk::Scale::builder().orientation(gtk::Orientation::Horizontal).hexpand(true).draw_value(false).build();
    scale.set_increments(1.0, 5.0);
    let page_label = gtk::Label::builder().width_chars(10).build();
    page_label.add_css_class("mono");
    let speed = gtk::Scale::with_range(gtk::Orientation::Horizontal, 10.0, 600.0, 10.0);
    speed.set_value(ctx.pref_n("md.reader.autoscroll_speed", 80) as f64);
    speed.set_width_request(220);
    speed.set_draw_value(true);
    speed.set_value_pos(gtk::PositionType::Left);
    speed.set_format_value_func(|_, v| format!("AUTO {v:.0} px/s"));
    speed.add_css_class("mono");
    speed.set_visible(false);
    speed.set_tooltip_text(Some("Autoscroll speed"));
    let bottom = gtk::Box::builder().spacing(12).margin_start(6).margin_end(12).margin_top(6).margin_bottom(6).build();
    bottom.append(&prev_ch);
    bottom.append(&scale);
    bottom.append(&page_label);
    bottom.append(&speed);
    bottom.append(&next_ch);
    let toolbar = adw::ToolbarView::builder().content(&stack).top_bar_style(adw::ToolbarStyle::Raised).build();
    toolbar.add_top_bar(&header);
    toolbar.add_bottom_bar(&bottom);

    let r = Rc::new(R {
        ctx: ctx.clone(),
        o: RefCell::new(o),
        pages: RefCell::new(Arc::new(Pages::Remote(vec![]))),
        cur: Cell::new(0),
        mode: Cell::new(mode),
        rtl: Cell::new(rtl),
        fit: Cell::new(fit),
        generation: Cell::new(0),
        cache: Default::default(),
        loading: Default::default(),
        failed: Default::default(),
        save_gen: Cell::new(0),
        restore_frac: Cell::new(0.0),
        restoring: Cell::new(false),
        view: view.clone(),
        stack,
        vscroll: vscroll.clone(),
        vclamp,
        vbox,
        vpics: Default::default(),
        spinner,
        error,
        title,
        scale: scale.clone(),
        page_label,
        toolbar: toolbar.clone(),
        syncing_scale: Cell::new(false),
        segs: Default::default(),
        appending: Cell::new(false),
        end_marker: Default::default(),
        auto_pending: Cell::new(auto && mode != Mode::Vertical),
        start_override: Cell::new(None),
        mode_dd: mode_dd.clone(),
        autoscroll: Default::default(),
        auto_last: Cell::new(0),
        auto_wait: Cell::new(0.0),
        auto_btn: auto_btn.clone(),
        speed: speed.clone(),
        paged_controls: vec![fit_dd.clone().upcast(), dir_dd.clone().upcast()],
    });
    view.set_fit(fit);
    #[cfg(debug_assertions)]
    CURRENT.with_borrow_mut(|w| *w = Rc::downgrade(&r));

    let w = Rc::downgrade(&r);
    mode_dd.connect_selected_notify(move |d| {
        let Some(r) = w.upgrade() else { return };
        r.mode.set(MODES[d.selected() as usize].1);
        r.auto_pending.set(false);
        r.save_setting("mode", MODES[d.selected() as usize].0);
        r.apply_mode();
    });
    let w = Rc::downgrade(&r);
    fit_dd.connect_selected_notify(move |d| {
        let Some(r) = w.upgrade() else { return };
        r.fit.set(FITS[d.selected() as usize].1);
        r.save_setting("fit", name(&FITS, r.fit.get()));
        r.view.set_fit(r.fit.get());
    });
    let w = Rc::downgrade(&r);
    dir_dd.connect_selected_notify(move |d| {
        let Some(r) = w.upgrade() else { return };
        r.rtl.set(d.selected() == 1);
        r.save_setting("dir", if r.rtl.get() { "rtl" } else { "ltr" });
        if r.mode.get() != Mode::Vertical {
            r.render(false);
        }
    });
    let w = Rc::downgrade(&r);
    prev_ch.connect_clicked(move |_| { if let Some(r) = w.upgrade() { r.switch_chapter(-1) } });
    let w = Rc::downgrade(&r);
    next_ch.connect_clicked(move |_| { if let Some(r) = w.upgrade() { r.switch_chapter(1) } });
    let w = Rc::downgrade(&r);
    auto_btn.connect_toggled(move |b| {
        let Some(r) = w.upgrade() else { return };
        b.set_icon_name(if b.is_active() { "media-playback-pause-symbolic" } else { "media-playback-start-symbolic" });
        if b.is_active() != r.autoscroll.borrow().is_some() {
            r.set_autoscroll(b.is_active());
        }
    });
    let c = ctx.clone();
    speed.connect_value_changed(move |s| c.set_pref("md.reader.autoscroll_speed", &(s.value() as i64).to_string()));
    let w = Rc::downgrade(&r);
    full.connect_clicked(move |_| { if let Some(r) = w.upgrade() { r.action("fullscreen"); } });
    let w = Rc::downgrade(&r);
    scale.connect_value_changed(move |s| {
        let Some(r) = w.upgrade() else { return };
        if !r.syncing_scale.get() {
            let seg = r.seg_of(r.cur.get());
            r.go(seg.start + (s.value() as usize).saturating_sub(1).min(seg.len.saturating_sub(1)), false);
        }
    });
    let w = Rc::downgrade(&r);
    // Viewport width changed (window resize): recompute page heights.
    vscroll.hadjustment().connect_page_size_notify(move |_| { if let Some(r) = w.upgrade() { if r.mode.get() == Mode::Vertical { r.relayout_vertical() } } });
    let w = Rc::downgrade(&r);
    vscroll.vadjustment().connect_value_changed(move |_| { if let Some(r) = w.upgrade() { r.on_vscroll() } });
    // Keep the bars hidden in fullscreen, shown otherwise.
    let w = Rc::downgrade(&r);
    let fs_handler = RefCell::new(Some(ctx.window.connect_fullscreened_notify(move |win| {
        let Some(r) = w.upgrade() else { return };
        r.toolbar.set_reveal_top_bars(!win.is_fullscreen());
        r.toolbar.set_reveal_bottom_bars(!win.is_fullscreen());
    })));

    // Keys (configurable via shortcuts.toml).
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let w = Rc::downgrade(&r);
    keys.connect_key_pressed(move |_, key, _, mods| {
        let Some(r) = w.upgrade() else { return glib::Propagation::Proceed };
        if mods.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK) {
            return glib::Propagation::Proceed;
        }
        match r.ctx.keys.action(key) {
            Some(a) if r.action(a) => glib::Propagation::Stop,
            _ => glib::Propagation::Proceed,
        }
    });
    toolbar.add_controller(keys);

    // Click zones: left third / right third turn pages (direction-aware), middle toggles the overlay.
    let click = gtk::GestureClick::new();
    let w = Rc::downgrade(&r);
    click.connect_released(move |g, n, x, _| {
        let Some(r) = w.upgrade() else { return };
        let width = g.widget().map_or(1, |w| w.width()) as f64;
        match (n, x / width) {
            (2, _) => r.action("fullscreen"),
            (_, f) if f < 0.33 => r.action("left"),
            (_, f) if f > 0.67 => r.action("right"),
            _ => r.action("toggle_overlay"),
        };
    });
    view.add_controller(click);
    // Drag to pan, wheel to scroll / turn pages.
    let drag = gtk::GestureDrag::new();
    let start = Rc::new(Cell::new((0.0, 0.0)));
    let (v, st) = (view.clone(), start.clone());
    drag.connect_drag_begin(move |_, _, _| st.set(v.clamped_pan()));
    let v = view.clone();
    drag.connect_drag_update(move |_, dx, dy| {
        let (x, y) = start.get();
        v.set_pan(x - dx, y - dy);
    });
    view.add_controller(drag);
    let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL | gtk::EventControllerScrollFlags::DISCRETE);
    let w = Rc::downgrade(&r);
    wheel.connect_scroll(move |_, _, dy| {
        let Some(r) = w.upgrade() else { return glib::Propagation::Proceed };
        if !r.view.scroll_by(dy * 120.0) {
            if dy > 0.0 { r.next() } else { r.prev() }
        }
        glib::Propagation::Stop
    });
    view.add_controller(wheel);
    let page = adw::NavigationPage::builder().tag("reader").title("Reader").child(&toolbar).build();
    // The page owns the reader; leaving saves progress.
    let strong = r.clone();
    page.connect_hidden(move |_| {
        strong.save_now();
        if let Some(id) = fs_handler.borrow_mut().take() {
            strong.ctx.window.disconnect(id);
        }
        if strong.ctx.window.is_fullscreen() {
            strong.ctx.window.unfullscreen();
        }
    });
    let w = Rc::downgrade(&r);
    page.connect_shown(move |_| { if let Some(r) = w.upgrade() { r.view.grab_focus(); } });
    ctx.nav.push(&page);
    r.load_chapter(false);
}
