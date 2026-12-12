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
/// A sheet lifted off a two-page spread (page flip, after KokonutUI). `front` is the spread it belongs to, `other` the
/// spread it reveals (whose facing page is printed on the sheet's back); `side` +1 = right-hand sheet, -1 = left;
/// `p` = where the sheet's outer corner (`top` or bottom) is now. `turning`: a page turn, not a hover peek.
pub struct Fold {
    front: Vec<gdk::Texture>,
    other: Vec<gdk::Texture>,
    side: f64,
    top: bool,
    p: (f64, f64),
    turning: bool,
}
/// Hover peek: a pointer this close to an outer corner lifts it towards the pointer, by at most PEEK_MAX.
const PEEK_ZONE: f64 = 64.0;
const PEEK_MAX: f64 = 34.0;

mod imp {
    use super::*;
    #[derive(Default)]
    pub struct PageView {
        pub textures: RefCell<Vec<gdk::Texture>>,
        pub fit: Cell<Fit>,
        pub zoom: Cell<Option<f64>>,
        pub pan: Cell<(f64, f64)>,
        /// Scale of the last frame drawn, so a resize can rescale `pan` (which is in screen pixels).
        pub drawn_scale: Cell<f64>,
        /// Page flip: a turn in progress or a corner peek on hover.
        pub fold: RefCell<Option<Fold>>,
        pub fold_anim: RefCell<Option<adw::TimedAnimation>>,
        /// Bumped per fold animation, so a superseded animation's `done` doesn't clear the new fold.
        pub fold_gen: Cell<u32>,
        /// The spread a peek at `side` would reveal, if page flip is on and it's loaded (set by the reader).
        pub peek_src: RefCell<Option<Box<dyn Fn(f64) -> Option<Vec<gdk::Texture>>>>>,
        /// Page-turn duration (ms; the reader sets it from the page-flip speed setting).
        pub flip_ms: Cell<u32>,
        /// Dragging a sheet: where its corner was and where the pointer was when the drag began.
        pub drag: Cell<Option<((f64, f64), (f64, f64))>>,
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
            self.drawn_scale.set(s);
            if let Some(f) = self.fold.borrow().as_ref() {
                return obj.draw_fold(snap, f);
            }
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
        // Resizing changes the fit scale; scale the pan with it so the same part of the page stays at the top-left
        // instead of the view jumping (pan is in screen pixels).
        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            self.parent_size_allocate(width, height, baseline);
            let (old, obj) = (self.drawn_scale.get(), self.obj());
            if let Some((s, ..)) = obj.layout_at(width as f64, height as f64) {
                if old > 0.0 && (s - old).abs() > 1e-9 {
                    let (px, py) = self.pan.get();
                    self.pan.set((px * s / old, py * s / old));
                    self.drawn_scale.set(s);
                }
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
        let motion = gtk::EventControllerMotion::new();
        let w = v.downgrade();
        motion.connect_motion(move |_, x, y| { if let Some(v) = w.upgrade() { v.hover(Some((x, y))) } });
        let w = v.downgrade();
        motion.connect_leave(move |_| { if let Some(v) = w.upgrade() { v.hover(None) } });
        v.add_controller(motion);
        v
    }

    /// (scale, per-texture widths normalised to the tallest height, tallest height)
    fn layout(&self) -> Option<(f64, Vec<f64>, f64)> {
        self.layout_at(self.width() as f64, self.height() as f64)
    }

    fn layout_at(&self, w: f64, h: f64) -> Option<(f64, Vec<f64>, f64)> {
        self.layout_of(&self.imp().textures.borrow(), w, h)
    }

    fn layout_of(&self, tex: &[gdk::Texture], w: f64, h: f64) -> Option<(f64, Vec<f64>, f64)> {
        if tex.is_empty() {
            return None;
        }
        let hmax = tex.iter().map(|t| t.height()).max()? as f64;
        let widths: Vec<f64> = tex.iter().map(|t| t.width() as f64 * hmax / t.height().max(1) as f64).collect();
        let (w, h, tw) = (w.max(1.0), h.max(1.0), widths.iter().sum::<f64>());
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
        if self.imp().fold.borrow().as_ref().is_some_and(|f| !f.turning) {
            self.imp().fold.borrow_mut().take(); // a peek belongs to the spread being replaced
            if let Some(a) = self.imp().fold_anim.take() {
                a.pause();
            }
        }
        *self.imp().textures.borrow_mut() = t;
        self.imp().pan.set((if rtl { f64::MAX } else { 0.0 }, if from_end { f64::MAX } else { 0.0 }));
        self.imp().pan.set(self.clamped_pan());
        self.queue_draw();
    }

    /// On-screen rects of a spread drawn centred without pan: (x, y, w, h) per texture.
    fn rects(&self, tex: &[gdk::Texture]) -> Vec<(f64, f64, f64, f64)> {
        let (w, h) = (self.width() as f64, self.height() as f64);
        let Some((s, widths, hmax)) = self.layout_of(tex, w, h) else { return vec![] };
        let (cw, ch) = (widths.iter().sum::<f64>() * s, hmax * s);
        let (mut x, y) = ((w - cw) / 2.0, (h - ch) / 2.0);
        widths.iter().map(|wk| { let r = (x, y, wk * s, ch); x += wk * s; r }).collect()
    }

    /// Both pages of a two-page spread fit the view (no pan), so the fold can be drawn in plain screen coordinates.
    fn fits(&self, tex: &[gdk::Texture]) -> bool {
        let r = self.rects(tex);
        r.len() == 2 && r[0].2 + r[1].2 <= self.width() as f64 + 0.5 && r[0].3.max(r[1].3) <= self.height() as f64 + 0.5
    }

    /// Resting position of the outer corner of the sheet on `side`.
    fn rest_corner(&self, tex: &[gdk::Texture], side: f64, top: bool) -> Option<(f64, f64)> {
        let r = self.rects(tex);
        let s = r.get(if side > 0.0 { 1 } else { 0 })?;
        Some((if side > 0.0 { s.0 + s.2 } else { s.0 }, if top { s.1 } else { s.1 + s.3 }))
    }

    /// Animate the fold's corner along `path(t)`, t 0→1; the fold goes away when it ends.
    fn run_fold(&self, ms: u32, easing: adw::Easing, path: impl Fn(f64) -> (f64, f64) + 'static) {
        if let Some(a) = self.imp().fold_anim.take() {
            a.pause();
        }
        let id = self.imp().fold_gen.get().wrapping_add(1);
        self.imp().fold_gen.set(id);
        let weak = self.downgrade();
        let target = adw::CallbackAnimationTarget::new(move |t| {
            if let Some(me) = weak.upgrade() {
                if let Some(f) = me.imp().fold.borrow_mut().as_mut() {
                    f.p = path(t);
                }
                me.queue_draw();
            }
        });
        let anim = adw::TimedAnimation::builder().widget(self).value_from(0.0).value_to(1.0).duration(ms).easing(easing).target(&target).build();
        let weak = self.downgrade();
        anim.connect_done(move |_| {
            if let Some(me) = weak.upgrade().filter(|me| me.imp().fold_gen.get() == id) {
                me.imp().fold.borrow_mut().take();
                me.imp().fold_anim.borrow_mut().take();
                me.queue_draw();
            }
        });
        anim.play();
        *self.imp().fold_anim.borrow_mut() = Some(anim);
    }

    /// Turn to a new two-page spread with a page flip: the sheet on `side` (+1 right, -1 left) folds over the spine,
    /// its corner rising off the page mid-turn, showing the new facing page on its back. A peek at that corner carries
    /// on from where it is. Plain swap unless both spreads are two pages that fit the view.
    fn turn(&self, t: Vec<gdk::Texture>, from_end: bool, rtl: bool, side: f64) {
        let old = self.imp().textures.borrow().clone();
        let peek = self.imp().fold.borrow().as_ref().filter(|f| !f.turning && f.side == side).map(|f| (f.top, f.p));
        self.imp().drag.set(None); // a tap's click can turn the page before its drag gesture ends
        if let Some(a) = self.imp().fold_anim.take() {
            a.pause();
        }
        self.imp().fold.borrow_mut().take();
        self.set_pages(t, from_end, rtl);
        let new = self.imp().textures.borrow().clone();
        let top = peek.is_some_and(|p| p.0);
        let (true, true, Some(rest)) = (self.fits(&old), self.fits(&new), self.rest_corner(&old, side, top)) else { return };
        let start = peek.map_or(rest, |p| p.1);
        let r = self.rects(&old);
        let spine = r[0].0 + r[0].2;
        let to = (2.0 * spine - rest.0, rest.1); // the rest corner mirrored across the spine
        let lift = r[0].3.max(r[1].3) * 0.14 * if top { 1.0 } else { -1.0 }; // a bottom corner rises, a top one dips
        *self.imp().fold.borrow_mut() = Some(Fold { front: old, other: new, side, top, p: start, turning: true });
        self.run_fold(self.flip_ms(), adw::Easing::EaseOutCubic, move |t| {
            (start.0 + (to.0 - start.0) * t, start.1 + (to.1 - start.1) * t + (std::f64::consts::PI * t).sin() * lift)
        });
    }

    /// Hover peek: near an outer corner of the sheet, lift the corner towards the pointer; elsewhere, let it settle.
    fn hover(&self, at: Option<(f64, f64)>) {
        let imp = self.imp();
        if imp.fold.borrow().as_ref().is_some_and(|f| f.turning) || imp.drag.get().is_some() {
            return;
        }
        let tex = imp.textures.borrow().clone();
        let rects = self.rects(&tex);
        let hit = at.filter(|_| self.fits(&tex)).and_then(|(x, y)| {
            [(-1.0, true), (-1.0, false), (1.0, true), (1.0, false)]
                .into_iter()
                .filter_map(|(side, top)| {
                    let c = self.rest_corner(&tex, side, top)?;
                    let s = rects[if side > 0.0 { 1 } else { 0 }];
                    let inside = x >= s.0 && x <= s.0 + s.2 && y >= s.1 && y <= s.1 + s.3;
                    let d = (x - c.0).hypot(y - c.1);
                    (inside && d < PEEK_ZONE).then_some((d, side, top, c))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(d, side, top, c)| (d, side, top, c, x, y))
        });
        let Some((d, side, top, c, x, y)) = hit else { return self.settle() };
        // Same corner keeps the spread it reveals; another corner asks the reader (None: nothing to peek at).
        let same = imp.fold.borrow().as_ref().filter(|f| f.side == side && f.top == top).map(|f| f.other.clone());
        let Some(other) = same.or_else(|| imp.peek_src.borrow().as_ref().and_then(|f| f(side))) else { return self.settle() };
        if let Some(a) = imp.fold_anim.take() {
            a.pause();
        }
        let k = PEEK_MAX.min(d * 0.6 + 14.0);
        let (ux, uy) = if d > 1.0 { ((x - c.0) / d, (y - c.1) / d) } else { (-side, if top { 1.0 } else { -1.0 }) };
        let u = ux.hypot(uy);
        *imp.fold.borrow_mut() = Some(Fold { front: tex, other, side, top, p: (c.0 + ux / u * k, c.1 + uy / u * k), turning: false });
        self.queue_draw();
    }

    fn flip_ms(&self) -> u32 {
        match self.imp().flip_ms.get() { 0 => 600, ms => ms }
    }

    /// Start dragging the sheet under the pointer (page flip on, the spread fits, and there's a spread behind it).
    /// The grabbed corner (the peeked one, else the outer corner on the pointer's half) then follows the pointer.
    /// False: not a page-flip drag (the caller pans/swipes instead).
    fn drag_begin(&self, x: f64, y: f64) -> bool {
        let imp = self.imp();
        let tex = imp.textures.borrow().clone();
        let r = self.rects(&tex);
        if imp.fold.borrow().as_ref().is_some_and(|f| f.turning) || !self.fits(&tex) {
            return false;
        }
        let side = if x < r[0].0 + r[0].2 { -1.0 } else { 1.0 };
        let s = r[if side > 0.0 { 1 } else { 0 }];
        if x < s.0 || x > s.0 + s.2 || y < s.1 || y > s.1 + s.3 {
            return false;
        }
        let peek = imp.fold.borrow().as_ref().filter(|f| f.side == side).map(|f| (f.top, f.p, f.other.clone()));
        let (top, p, other) = match peek {
            Some(p) => p,
            None => {
                let top = y < s.1 + s.3 / 2.0;
                let Some(other) = imp.peek_src.borrow().as_ref().and_then(|f| f(side)) else { return false };
                let Some(c) = self.rest_corner(&tex, side, top) else { return false };
                (top, c, other)
            }
        };
        if let Some(a) = imp.fold_anim.take() {
            a.pause();
        }
        *imp.fold.borrow_mut() = Some(Fold { front: tex, other, side, top, p, turning: false });
        imp.drag.set(Some((p, (x, y))));
        self.queue_draw();
        true
    }

    /// Pointer moved by (dx, dy) since the drag began. False if no page-flip drag is going on.
    fn drag_update(&self, dx: f64, dy: f64) -> bool {
        let Some((p, _)) = self.imp().drag.get() else { return false };
        if let Some(f) = self.imp().fold.borrow_mut().as_mut() {
            f.p = (p.0 + dx, p.1 + dy);
        }
        self.queue_draw();
        true
    }

    /// Drag released: None if it wasn't a page-flip drag; Some(Some(side)) when the corner crossed the spine (the
    /// caller turns the page, which carries the fold on from here); Some(None) when the sheet falls back.
    fn drag_end(&self, dx: f64, dy: f64) -> Option<Option<f64>> {
        self.drag_update(dx, dy).then_some(())?;
        self.imp().drag.set(None);
        let (side, x, spine) = {
            let f = self.imp().fold.borrow();
            let f = f.as_ref()?;
            let r = self.rects(&f.front);
            (f.side, f.p.0, r.first().map_or(0.0, |s| s.0 + s.2))
        };
        if dx.hypot(dy) > 4.0 && (x - spine) * side < 0.0 {
            return Some(Some(side));
        }
        self.settle();
        Some(None)
    }

    /// Ease a peeked corner back down onto the page.
    fn settle(&self) {
        let (from, rest) = {
            let f = self.imp().fold.borrow();
            let Some(f) = f.as_ref().filter(|f| !f.turning) else { return };
            if self.imp().fold_anim.borrow().is_some() {
                return; // already settling
            }
            (f.p, self.rest_corner(&f.front, f.side, f.top))
        };
        let Some(rest) = rest else {
            self.imp().fold.borrow_mut().take();
            return self.queue_draw();
        };
        self.run_fold(self.flip_ms() * 8 / 15, adw::Easing::EaseOutQuint, move |t| (from.0 + (rest.0 - from.0) * t, from.1 + (rest.1 - from.1) * t));
    }

    /// One frame of a fold. The fold line is the perpendicular bisector between the sheet's resting corner and where
    /// the corner is now: the sheet's front shows on the spine side of it; past it lies the flap, the sheet reflected
    /// across the line, showing the revealed spread's facing page (mirrored onto the sheet, then reflected: so drawn
    /// unmirrored). Clips are half-planes, done as a rect in a frame rotated onto the line.
    fn draw_fold(&self, snap: &gtk::Snapshot, f: &Fold) {
        let (o, n) = (self.rects(&f.front), self.rects(&f.other));
        let Some(rest) = self.rest_corner(&f.front, f.side, f.top) else { return };
        if o.len() != 2 || n.len() != 2 {
            return;
        }
        let rect = |r: (f64, f64, f64, f64)| graphene::Rect::new(r.0 as f32, r.1 as f32, r.2 as f32, r.3 as f32);
        let pt = |p: (f64, f64)| graphene::Point::new(p.0 as f32, p.1 as f32);
        let tex = |s: &gtk::Snapshot, tx: &gdk::Texture, r| s.append_scaled_texture(tx, gsk::ScalingFilter::Trilinear, &rect(r));
        let stops = |a: f32| [gsk::ColorStop::new(0.0, gdk::RGBA::new(0.0, 0.0, 0.0, a)), gsk::ColorStop::new(1.0, gdk::RGBA::new(0.0, 0.0, 0.0, 0.0))];
        // `sheet` lifts off; `stay` is the other old page; the revealed spread shows its page `under` the sheet, and
        // its facing page (`back`) on the sheet's back.
        let (sheet, stay) = if f.side > 0.0 { (1, 0) } else { (0, 1) };
        let (under, back) = (sheet, stay);
        let (spine_o, spine_n, s) = (o[0].0 + o[0].2, n[0].0 + n[0].2, o[sheet]);
        // The sheet stays attached at the spine: the corner can't get further from the spine's ends than the page allows.
        let clamp = |p: (f64, f64), c: (f64, f64), r: f64| {
            let d = (p.0 - c.0).hypot(p.1 - c.1);
            if d > r { (c.0 + (p.0 - c.0) * r / d, c.1 + (p.1 - c.1) * r / d) } else { p }
        };
        let far_y = if f.top { s.1 + s.3 } else { s.1 };
        let p = clamp(clamp(f.p, (spine_o, rest.1), s.2), (spine_o, far_y), s.2.hypot(s.3));
        tex(snap, &f.front[stay], o[stay]);
        let d = (rest.0 - p.0).hypot(rest.1 - p.1);
        if d < 0.5 {
            return tex(snap, &f.front[sheet], s);
        }
        let nv = ((rest.0 - p.0) / d, (rest.1 - p.1) / d);
        let m = ((rest.0 + p.0) / 2.0, (rest.1 + p.1) / 2.0);
        let along = |k: f64| (m.0 + nv.0 * k, m.1 + nv.1 * k);
        let half = |keep_spine_side: bool, draw: &dyn Fn(&gtk::Snapshot)| {
            let deg = nv.1.atan2(nv.0).to_degrees() as f32;
            snap.save();
            snap.translate(&pt(m));
            snap.rotate(deg);
            snap.push_clip(&graphene::Rect::new(if keep_spine_side { -1e5 } else { 0.0 }, -1e5, 1e5, 2e5));
            snap.rotate(-deg);
            snap.translate(&pt((-m.0, -m.1)));
            draw(snap);
            snap.pop();
            snap.restore();
        };
        tex(snap, &f.other[under], n[under]);
        half(true, &|sn| tex(sn, &f.front[sheet], s));
        // Shadow the lifted sheet casts on the page revealed beneath it.
        let shadow = (d * 0.15).clamp(6.0, 32.0);
        half(false, &|sn| sn.append_linear_gradient(&rect(s), &pt(m), &pt(along(shadow)), &stops(0.28)));
        // The flap: reflect across the fold, mirror the facing page onto the sheet, then a curl shade at the fold.
        let (a, b, dd) = (1.0 - 2.0 * nv.0 * nv.0, -2.0 * nv.0 * nv.1, 1.0 - 2.0 * nv.1 * nv.1);
        let k = 2.0 * (m.0 * nv.0 + m.1 * nv.1);
        let reflect = gsk::Transform::new().matrix(&graphene::Matrix::from_2d(a, b, b, dd, k * nv.0, k * nv.1));
        let curl = (d * 0.5).min(48.0);
        half(true, &|sn| {
            sn.save();
            sn.transform(Some(&reflect));
            sn.save();
            sn.translate(&pt((spine_o + spine_n, 0.0)));
            sn.scale(-1.0, 1.0);
            tex(sn, &f.other[back], n[back]);
            sn.restore();
            sn.append_linear_gradient(&rect(s), &pt(m), &pt(along(curl)), &stops(0.22));
            sn.restore();
        });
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
    /// Page indices last drawn in paged mode, to tell a page turn (and its direction) from a redraw.
    last_shown: RefCell<Vec<usize>>,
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
    /// Paged modes: placeholder over the view while the shown page loads, or its error with Retry.
    slot: PageSlot,
    /// Vertical mode: one placeholder over each page's picture (parallel to `vpics`).
    vslots: RefCell<Vec<PageSlot>>,
    title: adw::WindowTitle,
    scale: gtk::Scale,
    page_label: gtk::Label,
    /// "Double · Right to left" in the top bar.
    mode_chip: gtk::Label,
    toolbar: adw::ToolbarView,
    /// Bars hidden (toggled from the middle of the page, or fullscreen): they come back over the page on hover.
    bars_hidden: Cell<bool>,
    syncing_scale: Cell<bool>,
    /// Split wide pages: which half of the current page is shown (0 = first in reading order).
    half: Cell<u8>,
    /// The running smooth-scroll animation (replaced, not stacked, on key repeat).
    scroll_anim: RefCell<Option<adw::TimedAnimation>>,
    /// Smart background: page edge colour per page index.
    edges: RefCell<HashMap<usize, [u8; 3]>>,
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
    display_btn: gtk::MenuButton,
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
        // Komikku crop borders / rotate wide pages: paged modes only (webtoon strips must stay continuous).
        let paged = self.mode.get() != Mode::Vertical;
        let crop = paged && self.ctx.pref(CROP, "false") == "true";
        let rotate = paged && self.ctx.pref(ROTATE_WIDE, "false") == "true";
        let smart = self.ctx.pref("md.reader.background", "theme") == "auto";
        let enh = Enhance::from_prefs(&self.ctx);
        self.ctx.run(
            move |c| Ok(pages.load(&c, i).and_then(texture).map(|t| process(t, crop, rotate)).map(|t| enh.map_or(t.clone(), |e| enhance(t, e))).map(|t| { let e = smart.then(|| edge_color(&t)); (t, e) }).map_err(|e| e.to_string())),
            move |r: std::result::Result<(gdk::Texture, Option<[u8; 3]>), String>| {
                let Some(me) = weak.upgrade() else { return };
                if me.generation.get() != generation {
                    return;
                }
                me.loading.borrow_mut().remove(&i);
                match r {
                    Ok((t, edge)) => {
                        if let Some(e) = edge {
                            me.edges.borrow_mut().insert(i, e);
                        }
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
                        if let Some(slot) = me.vslots.borrow().get(i) {
                            slot.failed(i, &e);
                        }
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
        let err = shown.iter().find_map(|&i| self.failed.borrow().get(&i).map(|e| (i, e.clone())));
        let n = self.n();
        match (&err, &tex) {
            (Some((i, e)), _) => self.slot.failed(*i, e),
            (None, None) => self.slot.loading(&page_caption(&shown, n)),
            _ => self.slot.hide(),
        }
        // The placeholder stands alone: don't leave the previous page drawn under it (and don't page-flip from a
        // page that is no longer shown).
        if err.is_some() || tex.is_none() {
            self.view.set_pages(vec![], false, false);
            self.last_shown.borrow_mut().clear();
        }
        if let Some(mut t) = tex {
            if self.rtl.get() {
                t.reverse();
            }
            if self.split_active() {
                // RTL reads the right half first.
                let right = self.rtl.get() == (self.half.get() == 0);
                t = vec![split_half(&t[0], right)];
            }
            let prev = self.last_shown.replace(shown.clone());
            let turned = !prev.is_empty() && prev != shown;
            let flip = turned && self.mode.get() == Mode::Double && self.ctx.pref(PAGE_FLIP, "false") == "true";
            if flip {
                self.view.imp().flip_ms.set(self.ctx.pref_n(PAGE_FLIP_MS, 600) as u32);
                // Forward in LTR turns the right-hand sheet; RTL mirrors it.
                let forward = shown[0] > prev[0];
                self.view.turn(t, from_end, self.rtl.get(), if forward != self.rtl.get() { 1.0 } else { -1.0 });
            } else {
                self.view.set_pages(t, from_end, self.rtl.get());
            }
            if let Some(e) = self.edges.borrow().get(&shown[0]) {
                SMART_BG.with(|p| p.load_from_string(&smart_bg_css(*e)));
            }
            // Quiet Atelier page settle: the new page fades up from the paper like an e-ink refresh (--t-page 200 ms,
            // ease-out, no slide). Adw animations jump to their end when the desktop turns animations off (reduced
            // motion), and the page flip's fold animation does the same, so both fall back to a plain swap.
            if !flip && self.ctx.pref(ANIMATE, "true") == "true" {
                let target = adw::PropertyAnimationTarget::new(&self.view, "opacity");
                adw::TimedAnimation::builder().widget(&self.view).value_from(0.15).value_to(1.0).duration(PAGE_SETTLE_MS).easing(adw::Easing::EaseOutCubic).target(&target).build().play();
            }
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
        let mode = match self.mode.get() { Mode::Single => "Single", Mode::Double => "Double", Mode::Vertical => "Vertical" };
        self.mode_chip.set_label(&if self.mode.get() == Mode::Vertical { mode.to_string() } else { format!("{mode} · {}", if self.rtl.get() { "Right to left" } else { "Left to right" }) });
    }

    /// Komikku "split wide pages": single-page mode shows a landscape page as two halves.
    /// The spread a page-flip peek at `side` of the view would reveal: only with page flip on, and once it's loaded.
    fn peek_spread(&self, side: f64) -> Option<Vec<gdk::Texture>> {
        if self.mode.get() != Mode::Double || self.ctx.pref(PAGE_FLIP, "false") != "true" {
            return None;
        }
        let shown = self.shown(self.cur.get());
        let forward = (side > 0.0) != self.rtl.get();
        let i = if forward { shown.last()? + 1 } else { shown.first()?.checked_sub(1)? };
        if i >= self.n() {
            return None;
        }
        let mut t: Vec<gdk::Texture> = self.shown(i).iter().map(|&k| self.cached(k)).collect::<Option<_>>()?;
        if self.rtl.get() {
            t.reverse();
        }
        Some(t)
    }

    fn split_active(&self) -> bool {
        self.mode.get() == Mode::Single && self.ctx.pref(SPLIT, "false") == "true" && self.ctx.pref(ROTATE_WIDE, "false") != "true" && self.is_wide(self.cur.get())
    }

    fn go(self: &Rc<Self>, i: usize, from_end: bool) {
        let i = i.min(self.n().saturating_sub(1));
        self.cur.set(i);
        // Going backwards lands on the second half of a split page.
        self.half.set(from_end as u8);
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
        if self.split_active() && self.half.get() == 0 {
            self.half.set(1);
            return self.render(false);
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
        if self.split_active() && self.half.get() == 1 {
            self.half.set(0);
            return self.render(true);
        }
        if self.cur.get() == 0 {
            return self.switch_chapter(-1);
        }
        self.go(self.prev_index(self.cur.get()), true);
    }

    /// Page jump (no in-page scrolling), used by left/right in vertical mode.
    fn jump(self: &Rc<Self>, forward: bool) {
        // Paged: ←/→ and swipes turn the page straight away (↓/↑ scroll within a tall page).
        if self.mode.get() != Mode::Vertical {
            let cur = self.cur.get();
            return if forward {
                let nx = self.shown(cur).last().map_or(0, |l| l + 1);
                if nx >= self.n() { self.switch_chapter(1) } else { self.go(nx, false) }
            } else if cur == 0 {
                self.switch_chapter(-1)
            } else {
                self.go(self.prev_index(cur), false)
            };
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
            self.ctx.toast(if delta > 0 { "No next chapter" } else { "This is the first chapter" });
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
    /// Width the vertical pages actually get: the clamp's child once allocated, else the viewport capped by the clamp.
    fn column_width(&self) -> f64 {
        match self.vbox.width() {
            w if w > 0 => w as f64,
            _ => (self.vscroll.width() as f64).min(self.vclamp.maximum_size() as f64).max(100.0),
        }
    }

    /// Hidden bars overlay the page (it keeps its full size) instead of taking space.
    fn hide_bars(&self, hide: bool) {
        self.bars_hidden.set(hide);
        self.toolbar.set_extend_content_to_top_edge(hide);
        self.toolbar.set_extend_content_to_bottom_edge(hide);
        self.toolbar.set_reveal_top_bars(!hide);
        self.toolbar.set_reveal_bottom_bars(!hide);
    }

    /// Pictures get explicit heights (width × aspect): GtkPicture with can-shrink reports no height-for-width here.
    fn set_vpic(&self, i: usize, p: &gtk::Picture, t: Option<&gdk::Texture>) {
        let old_h = p.height_request();
        p.set_paintable(t);
        // Unloaded pages keep their height so the layout doesn't jump.
        let Some(t) = t else { return };
        if let Some(slot) = self.vslots.borrow().get(i) {
            slot.hide();
        }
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
        let n = self.n();
        let mut slots = Vec::with_capacity(n);
        let pics: Vec<gtk::Picture> = (0..n)
            .map(|i| {
                let p = gtk::Picture::builder().can_shrink(true).content_fit(gtk::ContentFit::Contain).height_request((self.column_width() * 1.45) as i32).alternative_text(format!("Page {}", i + 1)).build();
                // Each unloaded page shows a placeholder (spinner + folio) in its slot until its image arrives.
                let slot = PageSlot::new(false);
                match self.failed.borrow().get(&i) {
                    Some(e) => slot.failed(i, e),
                    None if self.cached(i).is_none() => slot.loading(&page_caption(&[i], n)),
                    None => slot.hide(),
                }
                let weak = Rc::downgrade(self);
                slot.retry.connect_clicked(move |_| {
                    if let Some(me) = weak.upgrade() {
                        me.failed.borrow_mut().remove(&i);
                        if let Some(s) = me.vslots.borrow().get(i) {
                            s.loading(&page_caption(&[i], me.n()));
                        }
                        me.request(i);
                    }
                });
                let o = gtk::Overlay::builder().child(&p).build();
                o.add_overlay(&slot.root);
                self.vbox.append(&o);
                slots.push(slot);
                p
            })
            .collect();
        *self.vslots.borrow_mut() = slots;
        self.vclamp.set_maximum_size(webtoon_cap(&self.ctx));
        self.vclamp.set_tightening_threshold(webtoon_cap(&self.ctx));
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
        // While the saved position is still being restored the layout isn't final: an early key press would read
        // "at the end" and pull in the next chapter.
        if self.restoring.get() {
            return;
        }
        let adj = self.vscroll.vadjustment();
        let target = adj.value() + adj.page_size() * k;
        if k > 0.0 && adj.value() + adj.page_size() >= adj.upper() - 1.0 {
            return self.maybe_append();
        }
        if k < 0.0 && adj.value() <= 0.0 {
            return self.switch_chapter(-1);
        }
        // Short animation so arrow/page keys glide instead of jumping; a new step starts from wherever it is.
        let target = target.clamp(adj.lower(), adj.upper() - adj.page_size());
        if let Some(old) = self.scroll_anim.borrow_mut().take() {
            old.pause();
        }
        let anim = adw::TimedAnimation::builder().widget(&self.vscroll).value_from(adj.value()).value_to(target).duration(140).target(&adw::PropertyAnimationTarget::new(&adj, "value")).build();
        anim.play();
        *self.scroll_anim.borrow_mut() = Some(anim);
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
        }
        // Debounced: also catches scrolling within one page (e.g. down to the chapter's end).
        self.schedule_save();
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
            self.slot.hide();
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

    /// The page being read (top of the viewport in vertical mode), decoded.
    fn page_texture(&self, f: impl FnOnce(&Ctx, gdk::Texture) + 'static) {
        let i = self.cur.get();
        if let Some(t) = self.cached(i) {
            return f(&self.ctx, t);
        }
        let pages = self.pages.borrow().clone();
        let ctx = self.ctx.clone();
        ctx.clone().run(move |c| pages.load(&c, i).and_then(texture), move |t| f(&ctx, t));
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
        if self.n() == 0 || self.restoring.get() || self.ctx.pref(crate::INCOGNITO, "false") == "true" {
            return;
        }
        let seg = self.seg_of(cur);
        let n = seg.len;
        let mut last = self.shown(cur).last().copied().unwrap_or(cur) - seg.start;
        // Vertical: save the page at the top of the viewport and how far into it the top is, which is exactly what
        // scroll_to restores (`cur` is probed lower down the viewport and would drift the position on every reopen).
        let (cur, frac) = if self.mode.get() == Mode::Vertical {
            let adj = self.vscroll.vadjustment();
            let top = adj.value();
            // The probe never reaches a short last page; the chapter's bottom edge being on screen means it's done.
            if self.page_bounds(seg.start + n - 1).is_some_and(|(y, h)| top + adj.page_size() + 1.0 >= y + h) {
                last = n - 1;
            }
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
        self.slot.loading("Opening chapter…");
        let (local, ch) = {
            let o = self.o.borrow();
            (o.local.clone(), o.chapters.get(o.index).map(|c| (c.id, if c.is_read { 0 } else { c.last_page })))
        };
        let saved_local = local.as_ref().map(|p| self.ctx.pref(&format!("md.local.{}", p.display()), "0 0"));
        let weak = Rc::downgrade(self);
        let generation = self.generation.get();
        let weak_err = Rc::downgrade(self);
        self.ctx.run_or(
            move |c| -> Result<(Pages, usize, f64, Option<(String, usize)>)> {
                if let Some(p) = local {
                    let mut it = saved_local.as_deref().unwrap_or("0 0").split(' ');
                    let page = it.next().and_then(|x| x.parse().ok()).unwrap_or(0);
                    let frac = it.next().and_then(|x| x.parse().ok()).unwrap_or(0.0);
                    return Ok((Pages::open(&p)?, page, frac, None));
                }
                let (id, _stale) = ch.ok_or("no chapter")?;
                let pages = c.pages(id)?;
                // KOReader sync: pull remote progress first (the backend applies it unless the strategy says to ask).
                let mut conflict = None;
                if c.gql("{koSyncStatus{isLoggedIn}}", json!({})).is_ok_and(|v| v["koSyncStatus"]["isLoggedIn"] == true) {
                    if let Ok(v) = c.gql("mutation($i:Int!){pullKoSyncProgress(input:{chapterId:$i}){syncConflict{deviceName remotePage}}}", json!({"i": id})) {
                        let k = &v["pullKoSyncProgress"]["syncConflict"];
                        if let Some(p) = k["remotePage"].as_u64() {
                            conflict = Some((s(&k["deviceName"]), p as usize));
                        }
                    }
                }
                // Read the saved position fresh: the chapter list we were opened with may predate the last session.
                let ch = &c.gql("query($i:Int!){chapter(id:$i){isRead lastPageRead meta{key value}}}", json!({"i": id}))?["chapter"];
                let (read, last) = (ch["isRead"] == true, ch["lastPageRead"].as_u64().unwrap_or(0) as usize);
                let frac = crate::arr(&ch["meta"]).iter().find(|m| m["key"] == "md.scroll").and_then(|m| s(&m["value"]).parse().ok()).unwrap_or(0.0);
                // A finished chapter starts over; an unfinished one resumes at its page and scroll offset.
                let (last, frac) = if read && last + 1 >= pages.len() { (0, 0.0) } else { (last, frac) };
                Ok((Pages::Remote(pages), last, frac, conflict))
            },
            move |(pages, start, frac, conflict)| {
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
                if let Some((device, page)) = conflict.filter(|c| c.1 != start && c.1 < n) {
                    let d = adw::AlertDialog::new(Some("Progress from KOReader"), Some(&format!("{device} is on page {}. You're on page {}.", page + 1, start + 1)));
                    d.add_responses(&[("keep", "Stay here"), ("jump", "Go to remote page")]);
                    d.set_response_appearance("jump", adw::ResponseAppearance::Suggested);
                    let w = Rc::downgrade(&me);
                    d.connect_response(Some("jump"), move |_, _| { if let Some(r) = w.upgrade() { r.go(page, false) } });
                    d.present(Some(&me.ctx.window));
                }
            },
            // The chapter (or file) couldn't open: say so in the placeholder and offer Retry, instead of a spinner forever.
            move |e| {
                if let Some(me) = weak_err.upgrade().filter(|m| m.generation.get() == generation) {
                    me.slot.chapter_failed(&e);
                }
            },
        );
    }

    /// Mark a fully scrolled-past chapter as read (continuous mode) and push progress to trackers.
    fn mark_read(&self, seg: Seg) {
        if self.ctx.pref(crate::INCOGNITO, "false") == "true" {
            return;
        }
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
                    let l = gtk::Label::builder().label("End of the series · no next chapter").margin_top(48).margin_bottom(96).build();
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
            // Arrow keys: small smooth scroll through the chapter; at a page's edge (paged modes) turn the page.
            "scroll_down" | "scroll_up" => {
                let k = if a == "scroll_down" { 0.15 } else { -0.15 };
                if self.mode.get() == Mode::Vertical {
                    self.vertical_step(k);
                } else if !self.view.scroll_by(self.view.height() as f64 * k) {
                    if k > 0.0 { self.next() } else { self.prev() }
                }
            }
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
                // Zoom from the width actually shown; reset goes back to filling the window width.
                let w = self.column_width();
                let w = match a {
                    "zoom_in" => (w * 1.25).clamp(200.0, 8000.0) as i32,
                    "zoom_out" => (w / 1.25).clamp(200.0, 8000.0) as i32,
                    _ => 0,
                };
                // Wider than the window means "fit width" again.
                let w = if w as f64 >= self.vscroll.width() as f64 { 0 } else { w };
                self.ctx.set_pref("md.reader.webtoon_width", &w.to_string());
                self.vclamp.set_maximum_size(webtoon_cap(&self.ctx));
                self.vclamp.set_tightening_threshold(webtoon_cap(&self.ctx));
                self.relayout_vertical();
            }
            "zoom_in" => self.view.zoom_by(1.25),
            "zoom_out" => self.view.zoom_by(1.0 / 1.25),
            "zoom_reset" => self.view.set_fit(self.fit.get()),
            "fullscreen" => {
                let w = &self.ctx.window;
                if w.is_fullscreen() { w.unfullscreen() } else { w.fullscreen() } // bars follow via the fullscreened notify
            }
            "display_menu" => {
                self.toolbar.set_reveal_top_bars(true);
                self.display_btn.popup();
            }
            "toggle_overlay" => {
                let hide = !self.bars_hidden.get();
                self.ctx.set_pref(HIDE_BARS, if hide { "true" } else { "false" });
                self.hide_bars(hide);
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

#[cfg(any(debug_assertions, test))]
thread_local! {
    static CURRENT: RefCell<std::rc::Weak<R>> = RefCell::new(std::rc::Weak::new());
}

/// Dev-only: run a reader action on the open reader (MD_ACTIONS); "mode:<single|double|vertical>" switches mode,
/// "surface:<paper|lamp|charcoal|blackout|auto>" the reader surface.
/// Benchmarks: (pages held, their uncompressed MB) of the open reader, None once it is freed.
#[cfg(test)]
pub fn held() -> Option<(usize, f64)> {
    let r = CURRENT.with_borrow(|w| w.upgrade())?;
    let c = r.cache.borrow();
    Some((c.0.len(), c.0.values().map(|t| t.width() as f64 * t.height() as f64 * 4.0).sum::<f64>() / 1048576.0))
}

#[cfg(any(debug_assertions, test))]
pub fn debug_action(a: &str) {
    let Some(r) = CURRENT.with_borrow(|w| w.upgrade()) else { return };
    if let Some(m) = a.strip_prefix("mode:") {
        r.mode.set(parse(&MODES, m, Mode::Single));
        return r.apply_mode();
    }
    // "surface:<name>": try a reader surface in this process only (the saved preference is untouched).
    if let Some(sf) = a.strip_prefix("surface:") {
        r.ctx.prefs.borrow_mut().insert("md.reader.background".into(), sf.into());
        return apply_display(&r.ctx);
    }
    // "menu:<tooltip start>": open that menu button, e.g. "menu:Display" (screenshots of the popovers).
    if let Some(n) = a.strip_prefix("menu:") {
        fn walk(w: &gtk::Widget, out: &mut Vec<gtk::MenuButton>) {
            if let Some(m) = w.downcast_ref::<gtk::MenuButton>() {
                out.push(m.clone());
            }
            let mut c = w.first_child();
            while let Some(x) = c {
                walk(&x, out);
                c = x.next_sibling();
            }
        }
        let mut found = vec![];
        if let Some(root) = r.view.root() {
            walk(root.upcast_ref(), &mut found);
        }
        if let Some(m) = found.iter().rev().find(|m| m.tooltip_text().is_some_and(|t| t.starts_with(n))) {
            m.popup();
            // Popovers are their own surfaces, so the window shots miss them: save this one on its own.
            if let (Some(dir), Some(p)) = (std::env::var_os("MD_SHOTS"), m.popover()) {
                glib::timeout_add_seconds_local_once(2, move || {
                    let snap = gtk::Snapshot::new();
                    gtk::WidgetPaintable::new(Some(&p)).snapshot(&snap, p.width() as f64, p.height() as f64);
                    if let (Some(node), Some(r)) = (snap.to_node(), p.renderer()) {
                        let _ = r.render_texture(&node, None).save_to_png(std::path::Path::new(&dir).join("popover.png"));
                    }
                });
            }
        }
        return;
    }
    if a == "bars" {
        return r.hide_bars(false); // show the bars even when "hide bars" is on (screenshots)
    }
    if a == "rtl" || a == "ltr" {
        r.rtl.set(a == "rtl");
        return r.render(false);
    }
    // "drag:<dx>:<dy>": emit a full drag on the real gesture of the current mode (webtoon scroller or page view).
    if let Some((dx, dy)) = a.strip_prefix("drag:").and_then(|v| v.split_once(':')).and_then(|(x, y)| Some((x.parse::<f64>().ok()?, y.parse::<f64>().ok()?))) {
        let target: gtk::Widget = if r.mode.get() == Mode::Vertical { r.vscroll.clone().upcast() } else { r.view.clone().upcast() };
        let list = target.observe_controllers();
        // Only our mouse gestures (the scroller's own drag gesture is touch-only).
        for g in (0..list.n_items()).filter_map(|i| list.item(i).and_downcast::<gtk::GestureDrag>()).filter(|g| !g.is_touch_only()) {
            g.emit_by_name::<()>("drag-begin", &[&100.0f64, &100.0f64]);
            g.emit_by_name::<()>("drag-update", &[&(dx / 2.0), &(dy / 2.0)]);
            g.emit_by_name::<()>("drag-update", &[&dx, &dy]);
            g.emit_by_name::<()>("drag-end", &[&dx, &dy]);
        }
    }
    // "key:<name>": emit key-pressed on the reader's real key controller (the same path a physical key takes).
    if let Some(name) = a.strip_prefix("key:") {
        if let Some(key) = gdk::Key::from_name(name) {
            let list = r.toolbar.observe_controllers();
            for c in (0..list.n_items()).filter_map(|i| list.item(i).and_downcast::<gtk::EventControllerKey>()) {
                let _: bool = c.emit_by_name("key-pressed", &[&key, &0u32, &gdk::ModifierType::empty()]);
            }
        }
    }
    if !a.starts_with("drag:") && !a.starts_with("key:") {
        r.action(a);
    }
    eprintln!("debug: {a} -> page {} / {} shown {:?} vscroll={:.0} pan={:?}", r.cur.get(), r.n(), r.shown(r.cur.get()), r.vscroll.vadjustment().value(), r.view.clamped_pan());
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
            build(&ctx2, o, parse(&MODES, &mode, Mode::Single), auto, get("dir") != "ltr", parse(&FITS, &get("fit"), Fit::Page)); // single/double: the whole page (or spread) fits width and height
        },
    );
}

fn build(ctx: &Ctx, o: Open, mode: Mode, auto: bool, rtl: bool, fit: Fit) {
    let view = PageView::new();
    let slot = PageSlot::new(true);
    let paged = gtk::Overlay::builder().child(&view).build();
    paged.add_overlay(&slot.root);
    let vbox = gtk::Box::new(gtk::Orientation::Vertical, 0);
    // Threshold = maximum: no gradual "tightening" below the cap, so pages use the full width up to it.
    let vclamp = adw::Clamp::builder().child(&vbox).maximum_size(webtoon_cap(ctx)).tightening_threshold(webtoon_cap(ctx)).build();
    let vscroll = gtk::ScrolledWindow::builder().child(&vclamp).hscrollbar_policy(gtk::PolicyType::Never).focusable(true).build();
    let stack = gtk::Stack::new();
    stack.add_named(&paged, Some("paged"));
    stack.add_named(&vscroll, Some("vertical"));
    stack.add_css_class("reader");

    let title = adw::WindowTitle::new(&o.title, "");
    let header = adw::HeaderBar::builder().title_widget(&title).build();
    header.add_css_class("reader-bar"); // Quiet Atelier: the bars float over the page as raised cards
    let mode_dd = dropdown(&["Single page", "Double page", "Vertical scroll"], MODES.iter().position(|m| m.1 == mode).unwrap_or(0));
    let fit_dd = dropdown(&["Fit page", "Fit width", "Fit height", "Original size"], FITS.iter().position(|f| f.1 == fit).unwrap_or(0));
    let dir_dd = dropdown(&["Left to right", "Right to left"], rtl as usize);
    // The header's only left-side control is Back; chapter navigation lives in the bottom bar with text labels,
    // so it can't be mistaken for Back.
    let prev_ch = gtk::Button::builder().label("‹ Prev chapter").tooltip_text("Previous chapter ([)").build();
    let next_ch = gtk::Button::builder().label("Next chapter ›").tooltip_text("Next chapter (] or N)").build();
    prev_ch.add_css_class("flat");
    next_ch.add_css_class("flat");
    let full = gtk::Button::builder().icon_name("view-fullscreen-symbolic").tooltip_text("Fullscreen (F)").build();
    let auto_btn = gtk::ToggleButton::builder().icon_name("media-playback-start-symbolic").tooltip_text("Autoscroll (P or A; , and . change speed)").build();
    let display = display_menu(ctx);
    let mode_chip = gtk::Label::builder().valign(gtk::Align::Center).tooltip_text("Reading mode and direction (M, D)").build();
    mode_chip.add_css_class("mode-chip");
    header.pack_end(&display.0);
    header.pack_end(&full);
    header.pack_end(&auto_btn);
    header.pack_end(&mode_chip);
    // Mode, scaling and direction live at the top of the display popover, so the header fits any window width.
    if let Some(b) = display.0.popover().and_then(|p| p.child()).and_downcast::<gtk::Box>() {
        for (w, label) in [(dir_dd.upcast_ref::<gtk::Widget>(), "Direction"), (fit_dd.upcast_ref(), "Scaling"), (mode_dd.upcast_ref(), "Reading mode")] {
            let bx = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).build();
            bx.append(&gtk::Label::builder().label(label).xalign(0.0).build());
            bx.append(w);
            // Webtoon mode hides scaling/direction (paged_controls); the label goes with it.
            w.bind_property("visible", &bx, "visible").sync_create().build();
            b.prepend(&bx);
        }
    }
    let scale = gtk::Scale::builder().orientation(gtk::Orientation::Horizontal).hexpand(true).draw_value(false).build();
    scale.set_increments(1.0, 5.0);
    let page_label = gtk::Label::builder().width_chars(10).build();
    page_label.add_css_class("folio");
    let speed = gtk::Scale::with_range(gtk::Orientation::Horizontal, 10.0, 600.0, 10.0);
    speed.set_value(ctx.pref_n("md.reader.autoscroll_speed", 80) as f64);
    speed.set_width_request(220);
    speed.set_draw_value(true);
    speed.set_value_pos(gtk::PositionType::Left);
    speed.set_format_value_func(|_, v| format!("AUTO {v:.0} px/s"));
    speed.add_css_class("mono");
    speed.set_visible(false);
    speed.set_tooltip_text(Some("Autoscroll speed"));
    let bottom = gtk::Box::builder().spacing(12).build();
    bottom.add_css_class("reader-bar");
    bottom.append(&prev_ch);
    bottom.append(&scale);
    bottom.append(&page_label);
    bottom.append(&speed);
    bottom.append(&next_ch);
    let toolbar = adw::ToolbarView::builder().content(&stack).top_bar_style(adw::ToolbarStyle::Flat).bottom_bar_style(adw::ToolbarStyle::Flat).build();
    toolbar.add_css_class("reader-chrome");
    // Bars never set the reader's minimum width: in a very narrow tile they clip instead of keeping the page wide.
    let unbound = |w: &gtk::Widget| gtk::ScrolledWindow::builder().child(w).hscrollbar_policy(gtk::PolicyType::External).vscrollbar_policy(gtk::PolicyType::Never).propagate_natural_height(true).build();
    // Bars float as cards at most 920 px wide, centred over the page (Quiet Atelier reader board).
    let capped = |w: &gtk::Widget| adw::Clamp::builder().child(&unbound(w)).maximum_size(944).tightening_threshold(944).build();
    toolbar.add_top_bar(&capped(header.upcast_ref()));
    toolbar.add_bottom_bar(&capped(bottom.upcast_ref()));

    let r = Rc::new(R {
        ctx: ctx.clone(),
        o: RefCell::new(o),
        pages: RefCell::new(Arc::new(Pages::Remote(vec![]))),
        cur: Cell::new(0),
        mode: Cell::new(mode),
        last_shown: RefCell::default(),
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
        slot: slot.clone(),
        vslots: Default::default(),
        title,
        scale: scale.clone(),
        page_label,
        mode_chip: mode_chip.clone(),
        toolbar: toolbar.clone(),
        bars_hidden: Cell::new(false),
        syncing_scale: Cell::new(false),
        half: Cell::new(0),
        scroll_anim: Default::default(),
        edges: Default::default(),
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
        display_btn: display.0.clone(),
    });
    // Paged placeholder's Retry: forget the shown pages' errors and load them again.
    let w = Rc::downgrade(&r);
    slot.retry.connect_clicked(move |_| {
        if let Some(me) = w.upgrade() {
            if me.n() == 0 {
                return me.load_chapter(false);
            }
            for i in me.shown(me.cur.get()) {
                me.failed.borrow_mut().remove(&i);
            }
            me.render(false);
        }
    });
    let w = Rc::downgrade(&r);
    *view.imp().peek_src.borrow_mut() = Some(Box::new(move |side| w.upgrade()?.peek_spread(side)));
    view.imp().flip_ms.set(ctx.pref_n(PAGE_FLIP_MS, 600) as u32);
    view.set_fit(fit);
    view.add_css_class("reader-page");
    r.vbox.add_css_class("reader-page");
    apply_display(ctx);
    let w = Rc::downgrade(&r);
    display.1.connect_clicked(move |_| { if let Some(r) = w.upgrade() { r.page_texture(|ctx, t| save_page(ctx, t)) } });
    let w = Rc::downgrade(&r);
    display.2.connect_clicked(move |_| {
        if let Some(r) = w.upgrade() {
            r.page_texture(|ctx, t| {
                ctx.window.clipboard().set_texture(&t);
                ctx.toast("Page copied");
            })
        }
    });
    for obj in &display.3 {
        let w = Rc::downgrade(&r);
        // Re-decode with the new crop/rotate/enhance setting.
        let redecode = move || {
            if let Some(r) = w.upgrade() {
                r.cache.borrow_mut().0.clear();
                r.cache.borrow_mut().1.clear();
                if r.mode.get() == Mode::Vertical {
                    r.preload(); // reloads the pages around the current one in place (heights kept, no jump)
                } else {
                    r.render(false);
                }
            }
        };
        if let Some(cb) = obj.downcast_ref::<gtk::CheckButton>() {
            cb.connect_toggled(move |_| redecode());
        } else if let Some(sb) = obj.downcast_ref::<gtk::SpinButton>() {
            sb.connect_value_changed(move |_| redecode());
        }
    }
    // Komikku "Keep screen on" (default on).
    let inhibit = (ctx.pref(KEEP_AWAKE, "true") == "true").then(|| ctx.window.application().map(|a| a.inhibit(Some(&ctx.window), gtk::ApplicationInhibitFlags::IDLE, Some("Reading")))).flatten();
    #[cfg(any(debug_assertions, test))]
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
    // Viewport width changed (window resize, tiling, first allocation): recompute page heights so pages always
    // span the column width. Checked per frame; the comparison is trivial and covers every resize path.
    // Every page height is column width × aspect, so a resize scales the whole column by new/old width: scaling the
    // scroll offset by the same factor keeps the same spot on screen. Applied once the layout has caught up (a larger
    // value would be clamped to the old, shorter column).
    let last_w = Cell::new(0);
    let keep: Cell<Option<(f64, u32)>> = Cell::new(None); // (target offset, frames waited)
    vscroll.add_tick_callback(move |_, _| {
        let Some(r) = w.upgrade() else { return glib::ControlFlow::Break };
        let adj = r.vscroll.vadjustment();
        let cw = r.column_width() as i32;
        if cw != last_w.get() {
            let old = last_w.replace(cw);
            if r.mode.get() == Mode::Vertical {
                if old > 0 && !r.restoring.get() {
                    let base = keep.get().map_or(adj.value(), |(t, _)| t); // mid-drag: chain from the pending target
                    keep.set(Some((base * cw as f64 / old as f64, 0)));
                }
                r.relayout_vertical();
            }
        }
        if let Some((t, n)) = keep.get() {
            if adj.upper() - adj.page_size() + 1.0 >= t || n > 30 {
                keep.set(None);
                adj.set_value(t);
            } else {
                keep.set(Some((t, n + 1)));
            }
        }
        glib::ControlFlow::Continue
    });
    let w = Rc::downgrade(&r);
    vscroll.vadjustment().connect_value_changed(move |_| { if let Some(r) = w.upgrade() { r.on_vscroll() } });
    // Keep the bars hidden in fullscreen, shown otherwise.
    let w = Rc::downgrade(&r);
    let fs_handler = RefCell::new(Some(ctx.window.connect_fullscreened_notify(move |win| {
        let Some(r) = w.upgrade() else { return };
        r.hide_bars(win.is_fullscreen() || r.ctx.pref(HIDE_BARS, "false") == "true");
    })));
    r.hide_bars(ctx.window.is_fullscreen() || ctx.pref(HIDE_BARS, "false") == "true");
    // Hidden bars slide back in over the page while the pointer is near the top or bottom edge.
    let motion = gtk::EventControllerMotion::new();
    let w = Rc::downgrade(&r);
    motion.connect_motion(move |m, _, y| {
        let Some(r) = w.upgrade() else { return };
        if !r.bars_hidden.get() {
            return;
        }
        let h = m.widget().map_or(0, |w| w.height()) as f64;
        let near = y < EDGE || y > h - EDGE;
        if near || !r.display_btn.is_active() {
            r.toolbar.set_reveal_top_bars(near);
            r.toolbar.set_reveal_bottom_bars(near);
        }
    });
    let w = Rc::downgrade(&r);
    motion.connect_leave(move |_| {
        let Some(r) = w.upgrade() else { return };
        if r.bars_hidden.get() && !r.display_btn.is_active() {
            r.toolbar.set_reveal_top_bars(false);
            r.toolbar.set_reveal_bottom_bars(false);
        }
    });
    toolbar.add_controller(motion);
    // Webtoon mode: a click (not a drag) in the middle third toggles the bars, like the paged tap zones.
    let vclick = gtk::GestureClick::new();
    let w = Rc::downgrade(&r);
    vclick.connect_released(move |g, n, x, _| {
        let Some(r) = w.upgrade() else { return };
        let fx = x / g.widget().map_or(1, |w| w.width()).max(1) as f64;
        if n == 1 && (0.33..0.67).contains(&fx) {
            r.action("toggle_overlay");
        }
    });
    vscroll.add_controller(vclick);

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
        let height = g.widget().map_or(1, |w| w.height()) as f64;
        let (fx, fy) = (x / width, g.point(None).map_or(0.5, |p| p.1) / height);
        if n == 2 {
            r.action("fullscreen");
            return;
        }
        // Komikku tap-zone layouts.
        let zone = match r.ctx.pref(TAP_ZONES, "sides").as_str() {
            "disabled" => "menu",
            // Kindle: left strip = previous, the rest = next, top band = menu.
            "kindle" if fy < 0.2 => "menu",
            "kindle" => if fx < 0.33 { "prev" } else { "next" },
            // Edge: narrow side strips turn pages.
            "edge" => if fx < 0.15 { "left" } else if fx > 0.85 { "right" } else { "menu" },
            // L-shape: top/left = previous, bottom/right = next, centre = menu.
            "lshape" if (0.33..0.67).contains(&fx) && (0.33..0.67).contains(&fy) => "menu",
            "lshape" => if fy < 0.33 || (fy < 0.67 && fx < 0.33) { "prev" } else { "next" },
            _ => if fx < 0.33 { "left" } else if fx > 0.67 { "right" } else { "menu" },
        };
        let invert = r.ctx.pref(TAP_INVERT, "false") == "true";
        r.action(match (zone, invert) {
            ("menu", _) => "toggle_overlay",
            ("left", false) | ("right", true) => "left",
            ("left", true) | ("right", false) => "right",
            ("prev", false) | ("next", true) => "prev",
            _ => "next",
        });
    });
    view.add_controller(click);
    // Drag to pan, wheel to scroll / turn pages.
    let drag = gtk::GestureDrag::new();
    let start = Rc::new(Cell::new((0.0, 0.0)));
    // Weak, here and below: a gesture that holds its own widget keeps the closed reader's pages in memory.
    let (v, st) = (view.downgrade(), start.clone());
    // With page flip on, dragging a page lifts it and its corner follows the pointer (PageView::drag_begin).
    drag.connect_drag_begin(move |_, x, y| {
        let Some(v) = v.upgrade() else { return };
        if !v.drag_begin(x, y) {
            st.set(v.clamped_pan());
        }
    });
    let v = view.downgrade();
    let st2 = start.clone();
    drag.connect_drag_update(move |_, dx, dy| {
        let Some(v) = v.upgrade() else { return };
        if v.drag_update(dx, dy) {
            return;
        }
        let (x, y) = st2.get();
        v.set_pan(x - dx, y - dy);
    });
    // A horizontal swipe turns the page when it fits horizontally (nothing to pan).
    let w = Rc::downgrade(&r);
    drag.connect_drag_end(move |_, dx, dy| {
        let Some(r) = w.upgrade() else { return };
        match r.view.drag_end(dx, dy) {
            // The right-hand sheet turned over is the "right" action in either direction (next in LTR, previous in RTL).
            Some(Some(side)) => return { r.action(if side > 0.0 { "right" } else { "left" }); },
            Some(None) => return,
            None => {}
        }
        let (x, y) = start.get();
        r.view.set_pan(x - dx, y - dy);
        if dx.abs() > 60.0 && dx.abs() > dy.abs() * 1.5 && r.view.overflow().0 < 1.0 {
            r.action(if dx < 0.0 { "right" } else { "left" });
        }
    });
    view.add_controller(drag);
    // Webtoon mode: drag with the mouse to scroll through the chapter.
    let vdrag = gtk::GestureDrag::new();
    vdrag.set_button(gtk::gdk::BUTTON_PRIMARY);
    let vstart = Rc::new(Cell::new(0.0));
    let (vs, st) = (vscroll.vadjustment(), vstart.clone());
    vdrag.connect_drag_begin(move |_, _, _| st.set(vs.value()));
    let (vs, st) = (vscroll.vadjustment(), vstart.clone());
    vdrag.connect_drag_update(move |_, _, dy| vs.set_value(st.get() - dy));
    // The last motion can arrive coalesced with the release, so drag-end carries the final offset.
    let vs = vscroll.vadjustment();
    vdrag.connect_drag_end(move |_, _, dy| vs.set_value(vstart.get() - dy));
    vscroll.add_controller(vdrag);
    vscroll.set_cursor_from_name(Some("grab"));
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
    // Narrow tiles: shorter chapter buttons so the bottom bar fits.
    let (pc, nc) = (prev_ch.clone(), next_ch.clone());
    let bin = crate::narrow_bin(&toolbar, 560.0, move |bp| {
        bp.add_setter(&pc, "label", Some(&"‹ Ch.".to_value()));
        bp.add_setter(&nc, "label", Some(&"Ch. ›".to_value()));
    });
    let page = adw::NavigationPage::builder().tag("reader").title("Reader").child(&bin).build();
    // The page owns the reader; leaving saves progress.
    let strong = r.clone();
    let inhibit = Cell::new(inhibit);
    page.connect_hidden(move |_| {
        strong.save_now();
        // KOReader sync: push where we stopped (after save_now's update has been queued).
        let ch = { let o = strong.o.borrow(); o.chapters.get(strong.seg_of(strong.cur.get()).chapter).map(|c| c.id) };
        if let (Some(id), false) = (ch, strong.ctx.pref(crate::INCOGNITO, "false") == "true") {
            strong.ctx.run(move |c| {
                std::thread::sleep(std::time::Duration::from_millis(500));
                if c.gql("{koSyncStatus{isLoggedIn}}", json!({}))?["koSyncStatus"]["isLoggedIn"] == true {
                    let _ = c.gql("mutation($i:Int!){pushKoSyncProgress(input:{chapterId:$i}){clientMutationId}}", json!({"i": id}));
                }
                Ok(())
            }, |_| ());
        }
        if let (Some(cookie), Some(app)) = (inhibit.take(), strong.ctx.window.application()) {
            app.uninhibit(cookie);
        }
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

const KEEP_AWAKE: &str = "md.reader.keep_awake";

/// Webtoon column cap: `md.reader.webtoon_width`, where 0 (the default) fills the window width.
fn webtoon_cap(ctx: &Ctx) -> i32 {
    match ctx.pref_n("md.reader.webtoon_width", 0) {
        0 => 100_000,
        w => w as i32,
    }
}
const CROP: &str = "md.reader.crop";
const SPLIT: &str = "md.reader.split_wide";

/// Left or right half of a page.
fn split_half(t: &gdk::Texture, right: bool) -> gdk::Texture {
    let mut d = gdk::TextureDownloader::new(t);
    d.set_format(gdk::MemoryFormat::R8g8b8a8);
    let (bytes, stride) = d.download_bytes();
    let (w, h) = (t.width() as usize, t.height() as usize);
    let (x0, hw) = if right { (w / 2, w - w / 2) } else { (0, w / 2) };
    let mut out = Vec::with_capacity(hw * h * 4);
    for y in 0..h {
        out.extend_from_slice(&bytes[y * stride + x0 * 4..y * stride + (x0 + hw) * 4]);
    }
    gdk::MemoryTexture::new(hw as i32, h as i32, gdk::MemoryFormat::R8g8b8a8, &glib::Bytes::from_owned(out), hw * 4).upcast()
}
pub const TAP_ZONES: &str = "md.reader.tap_zones";
const HIDE_BARS: &str = "md.reader.hide_bars";
/// Distance from the top/bottom edge that brings hidden bars back (taller than either bar, so they stay while used).
const EDGE: f64 = 72.0;
pub const TAP_INVERT: &str = "md.reader.tap_invert";
pub const ANIMATE: &str = "md.reader.animate";
/// Page settle duration (design token --t-page).
const PAGE_SETTLE_MS: u32 = 200;
/// Double-page mode turns spreads with a page-flip animation.
pub const PAGE_FLIP: &str = "md.reader.page_flip";
/// How long a page flip takes (ms).
pub const PAGE_FLIP_MS: &str = "md.reader.page_flip_ms";
const ROTATE_WIDE: &str = "md.reader.rotate_wide";

/// Margin to crop from an RGBA buffer: rows/columns at the edges that are (almost) all the corner colour, when that
/// colour is near white or near black. None if there's nothing to crop or the result would lose over half the page.
fn crop_box(px: &[u8], w: usize, h: usize, stride: usize) -> Option<(usize, usize, usize, usize)> {
    let at = |x: usize, y: usize| &px[y * stride + x * 4..y * stride + x * 4 + 3];
    let bg = at(0, 0).to_vec();
    let lum = bg.iter().map(|&v| v as u32).sum::<u32>() / 3;
    if lum > 40 && lum < 215 {
        return None;
    }
    let near = |p: &[u8]| p.iter().zip(&bg).all(|(a, b)| a.abs_diff(*b) < 40);
    // A line is blank when ≥ 99% of its pixels match the background (tolerates scan specks).
    let row = |y: usize| (0..w).filter(|&x| !near(at(x, y))).count() * 100 <= w;
    let col = |x: usize, y0: usize, y1: usize| (y0..y1).filter(|&y| !near(at(x, y))).count() * 100 <= (y1 - y0).max(1);
    let top = (0..h).find(|&y| !row(y))?;
    let bottom = (0..h).rev().find(|&y| !row(y))? + 1;
    let left = (0..w).find(|&x| !col(x, top, bottom))?;
    let right = (0..w).rev().find(|&x| !col(x, top, bottom))? + 1;
    let (cw, ch) = (right - left, bottom - top);
    (cw * 2 >= w && ch * 2 >= h && (cw < w || ch < h)).then_some((left, top, cw, ch))
}

/// Page enhancement, the kind MPV shader packs (Anime4K, CAS) apply to video, done on the CPU when a page is decoded:
/// Contrast Adaptive Sharpening (AMD FidelityFX CAS) and Anime4K-style line darkening. Strengths 0–1.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Enhance {
    sharpen: f32,
    darken: f32,
}
pub const ENHANCE: &str = "md.reader.enhance";
pub const ENHANCE_SHARPEN: &str = "md.reader.enhance_sharpen";
pub const ENHANCE_DARKEN: &str = "md.reader.enhance_darken";

impl Enhance {
    fn from_prefs(ctx: &Ctx) -> Option<Self> {
        let e = Enhance { sharpen: ctx.pref_n(ENHANCE_SHARPEN, 50).min(100) as f32 / 100.0, darken: ctx.pref_n(ENHANCE_DARKEN, 30).min(100) as f32 / 100.0 };
        (ctx.pref(ENHANCE, "false") == "true" && (e.sharpen > 0.0 || e.darken > 0.0)).then_some(e)
    }
}

/// Apply `e` to a texture (worker thread). See `enhance_rgba`.
fn enhance(t: gdk::Texture, e: Enhance) -> gdk::Texture {
    let mut d = gdk::TextureDownloader::new(&t);
    d.set_format(gdk::MemoryFormat::R8g8b8a8);
    let (bytes, stride) = d.download_bytes();
    let (w, h) = (t.width() as usize, t.height() as usize);
    let out = enhance_rgba(&bytes, w, h, stride, e);
    gdk::MemoryTexture::new(w as i32, h as i32, gdk::MemoryFormat::R8g8b8a8, &glib::Bytes::from_owned(out), w * 4).upcast()
}

/// RGBA in (any stride), tightly packed RGBA out.
/// - Sharpen: CAS. Each pixel is pushed away from its 4 neighbours by a weight that shrinks where local contrast is
///   already high, so edges get crisper without halos or noise blow-up. `sharpen` maps to CAS's 0–1 sharpness.
/// - Darken lines: like Anime4K's Darken shader, pixels on the dark side of an edge (darker than their 3×3 mean) are
///   darkened by the edge strength (Sobel on luma), which firms up inked lines without thickening them.
fn enhance_rgba(src: &[u8], w: usize, h: usize, stride: usize, e: Enhance) -> Vec<u8> {
    let at = |x: usize, y: usize, c: usize| src[y * stride + x * 4 + c] as f32 / 255.0;
    let luma: Vec<f32> = (0..w * h).map(|i| { let (x, y) = (i % w, i / w); 0.299 * at(x, y, 0) + 0.587 * at(x, y, 1) + 0.114 * at(x, y, 2) }).collect();
    let peak = -1.0 / (8.0 - 3.0 * e.sharpen); // CAS: sharpness 0..1 → peak −1/8 .. −1/5
    let mut out = vec![0u8; w * h * 4];
    for y in 0..h {
        let (ym, yp) = (y.saturating_sub(1), (y + 1).min(h - 1));
        for x in 0..w {
            let (xm, xp) = (x.saturating_sub(1), (x + 1).min(w - 1));
            // Darken: dark side of an edge only.
            let l = |x: usize, y: usize| luma[y * w + x];
            let k = if e.darken > 0.0 {
                let gx = l(xp, ym) + 2.0 * l(xp, y) + l(xp, yp) - l(xm, ym) - 2.0 * l(xm, y) - l(xm, yp);
                let gy = l(xm, yp) + 2.0 * l(x, yp) + l(xp, yp) - l(xm, ym) - 2.0 * l(x, ym) - l(xp, ym);
                let mean = (l(xm, ym) + l(x, ym) + l(xp, ym) + l(xm, y) + l(x, y) + l(xp, y) + l(xm, yp) + l(x, yp) + l(xp, yp)) / 9.0;
                if l(x, y) < mean { 1.0 - e.darken * 0.7 * (gx.hypot(gy) / 2.0).min(1.0) } else { 1.0 }
            } else {
                1.0
            };
            for c in 0..3 {
                let v = if e.sharpen > 0.0 {
                    let (b, d, f, hh, m) = (at(x, ym, c), at(xm, y, c), at(xp, y, c), at(x, yp, c), at(x, y, c));
                    let (a, cc, g, i) = (at(xm, ym, c), at(xp, ym, c), at(xm, yp, c), at(xp, yp, c));
                    let mn = b.min(d).min(f).min(hh).min(m);
                    let mx = b.max(d).max(f).max(hh).max(m);
                    let (mn, mx) = (mn + mn.min(a).min(cc).min(g).min(i), mx + mx.max(a).max(cc).max(g).max(i));
                    let amp = if mx > 0.0 { (mn.min(2.0 - mx) / mx).clamp(0.0, 1.0).sqrt() } else { 0.0 };
                    let wgt = amp * peak;
                    ((b + d + f + hh) * wgt + m) / (1.0 + 4.0 * wgt)
                } else {
                    at(x, y, c)
                };
                out[(y * w + x) * 4 + c] = ((v * k).clamp(0.0, 1.0) * 255.0).round() as u8;
            }
            out[(y * w + x) * 4 + 3] = src[y * stride + x * 4 + 3];
        }
    }
    out
}

/// Crop borders and/or rotate a landscape page 90° clockwise, on the CPU (runs on the worker thread).
fn process(t: gdk::Texture, crop: bool, rotate: bool) -> gdk::Texture {
    let wide = t.width() > t.height();
    if !crop && !(rotate && wide) {
        return t;
    }
    let mut d = gdk::TextureDownloader::new(&t);
    d.set_format(gdk::MemoryFormat::R8g8b8a8);
    let (bytes, stride) = d.download_bytes();
    let (w, h) = (t.width() as usize, t.height() as usize);
    let (x0, y0, cw, ch) = if crop { crop_box(&bytes, w, h, stride).unwrap_or((0, 0, w, h)) } else { (0, 0, w, h) };
    let mut out;
    let (ow, oh) = if rotate && cw > ch {
        // Clockwise: output (x, y) = input (x0 + y, y0 + ch - 1 - x).
        out = vec![0u8; cw * ch * 4];
        for y in 0..cw {
            for x in 0..ch {
                let s = (y0 + ch - 1 - x) * stride + (x0 + y) * 4;
                out[(y * ch + x) * 4..][..4].copy_from_slice(&bytes[s..s + 4]);
            }
        }
        (ch, cw)
    } else {
        if (x0, y0, cw, ch) == (0, 0, w, h) {
            return t;
        }
        out = Vec::with_capacity(cw * ch * 4);
        for y in y0..y0 + ch {
            out.extend_from_slice(&bytes[y * stride + x0 * 4..y * stride + (x0 + cw) * 4]);
        }
        (cw, ch)
    };
    gdk::MemoryTexture::new(ow as i32, oh as i32, gdk::MemoryFormat::R8g8b8a8, &glib::Bytes::from_owned(out), ow * 4).upcast()
}
const FILTERS: [(&str, &str, f64, f64, f64); 4] = [
    // key, label, min, max, default (percent)
    ("md.reader.brightness", "Brightness", 20.0, 150.0, 100.0),
    ("md.reader.grayscale", "Grayscale", 0.0, 100.0, 0.0),
    ("md.reader.sepia", "Sepia", 0.0, 100.0, 0.0),
    ("md.reader.invert", "Invert", 0.0, 100.0, 0.0),
];
/// Reader surfaces (Quiet Atelier): Paper, Lamp, Charcoal, Blackout (OLED, manga only), plus the app theme and Smart.
const BACKGROUNDS: [(&str, &str); 6] = [("theme", "Theme"), ("auto", "Smart (page edge colour)"), ("paper", "Paper"), ("lamp", "Lamp"), ("charcoal", "Charcoal"), ("blackout", "Blackout (OLED)")];

/// Most saturated of a coarse grid of samples, falling back to the average (cover accent colour).
pub fn accent_color(t: &gdk::Texture) -> [u8; 3] {
    let mut d = gdk::TextureDownloader::new(t);
    d.set_format(gdk::MemoryFormat::R8g8b8a8);
    let (b, stride) = d.download_bytes();
    let (w, h) = (t.width() as usize, t.height() as usize);
    let mut best = ([0u8; 3], 0i32);
    let (mut sum, mut n) = ([0u64; 3], 0u64);
    for y in (0..h).step_by((h / 24).max(1)) {
        for x in (0..w).step_by((w / 24).max(1)) {
            let p = &b[y * stride + x * 4..][..3];
            let sat = *p.iter().max().unwrap() as i32 - *p.iter().min().unwrap() as i32;
            if sat > best.1 {
                best = ([p[0], p[1], p[2]], sat);
            }
            for k in 0..3 {
                sum[k] += p[k] as u64;
            }
            n += 1;
        }
    }
    if best.1 > 60 { best.0 } else { sum.map(|v| (v / n.max(1)) as u8) }
}

/// Average colour of a page's outermost pixels (SY smart background).
fn edge_color(t: &gdk::Texture) -> [u8; 3] {
    let mut d = gdk::TextureDownloader::new(t);
    d.set_format(gdk::MemoryFormat::R8g8b8a8);
    let (b, stride) = d.download_bytes();
    let (w, h) = (t.width() as usize, t.height() as usize);
    let (mut sum, mut n) = ([0u64; 3], 0u64);
    let mut add = |x: usize, y: usize| {
        let p = &b[y * stride + x * 4..];
        for k in 0..3 {
            sum[k] += p[k] as u64;
        }
        n += 1;
    };
    for x in (0..w).step_by((w / 64).max(1)) {
        add(x, 0);
        add(x, h - 1);
    }
    for y in (0..h).step_by((h / 64).max(1)) {
        add(0, y);
        add(w - 1, y);
    }
    sum.map(|v| (v / n.max(1)) as u8)
}

thread_local! {
    static SMART_BG: gtk::CssProvider = {
        let p = gtk::CssProvider::new();
        if let Some(d) = gdk::Display::default() {
            gtk::style_context_add_provider_for_display(&d, &p, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 3);
        }
        p
    };
    static DISPLAY_CSS: gtk::CssProvider = {
        let p = gtk::CssProvider::new();
        if let Some(d) = gdk::Display::default() {
            gtk::style_context_add_provider_for_display(&d, &p, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 2);
        }
        p
    };
}

/// Komikku color filter / grayscale / invert / background, as CSS on the page widgets.
fn apply_display(ctx: &Ctx) {
    let v = |k: &str, d: f64| ctx.pref(k, "").parse::<f64>().unwrap_or(d) / 100.0;
    let f = FILTERS.map(|(k, _, _, _, d)| v(k, d));
    let bg = match ctx.pref("md.reader.background", "theme").as_str() {
        "paper" => "background: #EBE8E1;",
        "lamp" => "background: #E8DEC9;",
        "charcoal" => "background: #1C1B19;",
        "blackout" | "black" => "background: #000;",
        // Older settings from before the Quiet Atelier surfaces.
        "gray" => "background: #3a3a3a;",
        "white" => "background: #F8F7F3;",
        _ => "",
    };
    // Reader surfaces also tune the page: dark ones dim it to 86%, Lamp warms it with a little sepia.
    let surface = ctx.pref("md.reader.background", "theme");
    let (dim, warm) = match surface.as_str() { "charcoal" | "blackout" => (0.86, 0.0), "lamp" => (1.0, 0.18), _ => (1.0, 0.0) };
    let mut css = format!(".reader, toolbarview.reader-chrome {{ {bg} }} .reader-page {{ filter: brightness({}) grayscale({}) sepia({}) invert({}); }}", f[0] * dim, f[1], (f[2] + warm).min(1.0), f[3]);
    // The floating bars take the surface's tone: Charcoal materials over dark surfaces, Paper over light ones.
    css.push_str(&surface_bar_css(&ctx.pref("md.reader.background", "theme")));
    DISPLAY_CSS.with(|p| p.load_from_string(&css));
    if ctx.pref("md.reader.background", "theme") != "auto" {
        SMART_BG.with(|p| p.load_from_string(""));
    }
}

/// Header popover: display filters, keep-awake, save/copy page. Returns (button, save, copy).
fn display_menu(ctx: &Ctx) -> (gtk::MenuButton, gtk::Button, gtk::Button, Vec<glib::Object>) {
    let b = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).margin_start(6).margin_end(6).margin_top(6).margin_bottom(6).width_request(260).build();
    for (key, label, min, max, def) in FILTERS {
        b.append(&gtk::Label::builder().label(label).xalign(0.0).build());
        let s = gtk::Scale::with_range(gtk::Orientation::Horizontal, min, max, 5.0);
        s.set_value(ctx.pref(key, "").parse().unwrap_or(def));
        s.add_mark(def, gtk::PositionType::Bottom, None);
        let c = ctx.clone();
        s.connect_value_changed(move |s| {
            c.set_pref(key, &(s.value() as i64).to_string());
            apply_display(&c);
        });
        b.append(&s);
    }
    b.append(&gtk::Label::builder().label("Background").xalign(0.0).build());
    let bg = dropdown(&BACKGROUNDS.map(|x| x.1), BACKGROUNDS.iter().position(|x| x.0 == ctx.pref("md.reader.background", "theme")).unwrap_or(0));
    let c = ctx.clone();
    bg.connect_selected_notify(move |d| {
        c.set_pref("md.reader.background", BACKGROUNDS[d.selected() as usize].0);
        apply_display(&c);
    });
    b.append(&bg);
    let awake = gtk::CheckButton::builder().label("Keep screen on (next chapter opened)").active(ctx.pref(KEEP_AWAKE, "true") == "true").build();
    let c = ctx.clone();
    awake.connect_toggled(move |a| c.set_pref(KEEP_AWAKE, if a.is_active() { "true" } else { "false" }));
    b.append(&awake);
    let mut toggles: Vec<glib::Object> = vec![];
    for (key, label) in [(CROP, "Crop borders"), (ROTATE_WIDE, "Rotate wide pages"), (SPLIT, "Split wide pages (single page)")] {
        let cb = gtk::CheckButton::builder().label(label).active(ctx.pref(key, "false") == "true").build();
        let c = ctx.clone();
        cb.connect_toggled(move |cb| c.set_pref(key, if cb.is_active() { "true" } else { "false" }));
        b.append(&cb);
        toggles.push(cb.upcast());
    }
    let flip = gtk::CheckButton::builder().label("Page flip (double page)").active(ctx.pref(PAGE_FLIP, "false") == "true").build();
    let c = ctx.clone();
    flip.connect_toggled(move |cb| c.set_pref(PAGE_FLIP, if cb.is_active() { "true" } else { "false" }));
    b.append(&flip);
    // Enhancement (CAS sharpen, Anime4K-style line darkening): re-decodes the pages on change, like crop.
    let enh = gtk::CheckButton::builder().label("Enhance pages (sharpen / darken lines)").active(ctx.pref(ENHANCE, "false") == "true").build();
    let c = ctx.clone();
    enh.connect_toggled(move |cb| c.set_pref(ENHANCE, if cb.is_active() { "true" } else { "false" }));
    b.append(&enh);
    for (key, label, def) in [(ENHANCE_SHARPEN, "Sharpen (%)", 50), (ENHANCE_DARKEN, "Darken lines (%)", 30)] {
        let row = gtk::Box::builder().spacing(6).build();
        row.append(&gtk::Label::builder().label(label).xalign(0.0).hexpand(true).build());
        let sb = gtk::SpinButton::with_range(0.0, 100.0, 5.0);
        sb.set_value(ctx.pref_n(key, def) as f64);
        let c = ctx.clone();
        sb.connect_value_changed(move |s| c.set_pref(key, &(s.value() as i64).to_string()));
        row.append(&sb);
        enh.bind_property("active", &row, "sensitive").sync_create().build();
        b.append(&row);
        toggles.push(sb.upcast());
    }
    toggles.push(enh.upcast());
    let speed_row = gtk::Box::builder().spacing(6).build();
    speed_row.append(&gtk::Label::builder().label("Flip duration (ms)").xalign(0.0).hexpand(true).build());
    let flip_ms = gtk::SpinButton::with_range(150.0, 2000.0, 50.0);
    flip_ms.set_value(ctx.pref_n(PAGE_FLIP_MS, 600) as f64);
    let c = ctx.clone();
    flip_ms.connect_value_changed(move |s| c.set_pref(PAGE_FLIP_MS, &(s.value() as i64).to_string()));
    speed_row.append(&flip_ms);
    flip.bind_property("active", &speed_row, "sensitive").sync_create().build();
    b.append(&speed_row);
    let reset = gtk::Button::builder().label("Reset filters").build();
    b.append(&reset);
    let row = gtk::Box::builder().spacing(6).homogeneous(true).build();
    let save = gtk::Button::builder().label("Save page…").build();
    let copy = gtk::Button::builder().label("Copy page").build();
    row.append(&save);
    row.append(&copy);
    b.append(&row);
    let pop = gtk::Popover::builder().child(&b).build();
    let (c, bb) = (ctx.clone(), b.downgrade());
    reset.connect_clicked(move |_| {
        let Some(bb) = bb.upgrade() else { return };
        // Scales are the 2nd, 4th… children; resetting them writes the prefs through their handlers.
        let mut w = bb.first_child();
        let mut i = 0;
        while let Some(x) = w {
            if let Some(s) = x.downcast_ref::<gtk::Scale>() {
                s.set_value(FILTERS[i].4);
                i += 1;
            }
            w = x.next_sibling();
        }
        apply_display(&c);
    });
    for b in [&save, &copy] {
        let p = pop.downgrade();
        b.connect_clicked(move |_| if let Some(p) = p.upgrade() { p.popdown() });
    }
    (gtk::MenuButton::builder().icon_name("display-brightness-symbolic").tooltip_text("Display and page actions").popover(&pop).build(), save, copy, toggles)
}

fn save_page(ctx: &Ctx, t: gdk::Texture) {
    let dlg = gtk::FileDialog::builder().initial_name("page.png").build();
    let c = ctx.clone();
    dlg.save(Some(&ctx.window), gtk::gio::Cancellable::NONE, move |r| {
        if let Some(p) = r.ok().and_then(|f| f.path()) {
            match t.save_to_png(&p) {
                Ok(()) => c.toast(format!("Saved {}", p.display())),
                Err(e) => c.toast(format!("Save failed: {e}")),
            }
        }
    });
}

#[cfg(test)]
mod crop_tests {
    #[test]
    fn crops_white_margins_only() {
        // 10x10 white page with black content at x 2..8, y 2..8.
        let (w, h) = (10, 10);
        let mut px = vec![255u8; w * h * 4];
        for y in 2..8 {
            for x in 2..8 {
                px[(y * w + x) * 4..][..3].copy_from_slice(&[0, 0, 0]);
            }
        }
        assert_eq!(super::crop_box(&px, w, h, w * 4), Some((2, 2, 6, 6)));
        // Mid-grey background: never crop.
        let grey = vec![128u8; w * h * 4];
        assert_eq!(super::crop_box(&grey, w, h, w * 4), None);
        // Content to the edges: nothing to crop.
        let full = vec![0u8; w * h * 4];
        assert_eq!(super::crop_box(&full, w, h, w * 4), None);
    }

    #[test]
    fn enhance_sharpens_and_darkens_edges_only() {
        use super::{Enhance, enhance_rgba};
        // 8×1 grey ramp step: 4 light pixels then 4 dark ones.
        let (w, h) = (8, 3);
        let px: Vec<u8> = (0..w * h).flat_map(|i| { let v = if i % w < 4 { 200 } else { 60 }; [v, v, v, 255] }).collect();
        let get = |o: &[u8], x: usize| o[(w + x) * 4] as i32; // middle row, red channel
        // Flat areas stay put; the step gets steeper (light side lighter, dark side darker).
        let s = enhance_rgba(&px, w, h, w * 4, Enhance { sharpen: 1.0, darken: 0.0 });
        assert_eq!((get(&s, 0), get(&s, 7)), (200, 60));
        assert!(get(&s, 3) > 200 && get(&s, 4) < 60, "{} {}", get(&s, 3), get(&s, 4));
        // Darken touches only the dark side of the edge.
        let d = enhance_rgba(&px, w, h, w * 4, Enhance { sharpen: 0.0, darken: 1.0 });
        assert_eq!((get(&d, 0), get(&d, 3), get(&d, 7)), (200, 200, 60));
        assert!(get(&d, 4) < 60);
        assert_eq!(d[3], 255); // alpha kept
    }

    /// `cargo test --release bench -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_page_filters() {
        use super::{Enhance, crop_box, enhance_rgba};
        // A 1600×2400 page: noise inside a white margin.
        let (w, h) = (1600usize, 2400usize);
        let mut px = vec![255u8; w * h * 4];
        let mut r = 1u32;
        for y in 100..h - 100 {
            for x in 100..w - 100 {
                r = r.wrapping_mul(1664525).wrapping_add(1013904223);
                px[(y * w + x) * 4..][..3].copy_from_slice(&r.to_le_bytes()[1..]);
            }
        }
        let time = |f: &dyn Fn()| (0..7).map(|_| { let t = std::time::Instant::now(); f(); t.elapsed().as_secs_f64() * 1e3 }).fold(f64::MAX, f64::min);
        let e = Enhance { sharpen: 0.5, darken: 0.3 };
        println!("enhance 1600x2400: {:.2} ms", time(&|| { std::hint::black_box(enhance_rgba(&px, w, h, w * 4, e)); }));
        println!("crop_box 1600x2400: {:.3} ms", time(&|| { std::hint::black_box(crop_box(&px, w, h, w * 4)); }));
        let sum = enhance_rgba(&px, w, h, w * 4, e).iter().fold(0u64, |a, &b| a.wrapping_mul(31).wrapping_add(b as u64));
        println!("enhance checksum: {sum:x}; crop {:?}", crop_box(&px, w, h, w * 4));
    }
}

/// "Auto" surface: the page's edge colour, with Charcoal or Paper ink for text drawn on it (chapter dividers,
/// placeholders) picked by the edge's luminance, so it stays readable whatever the app theme.
fn smart_bg_css(e: [u8; 3]) -> String {
    let lum = 0.2126 * f64::from(e[0]) + 0.7152 * f64::from(e[1]) + 0.0722 * f64::from(e[2]);
    let ink = if lum < 128.0 { "#DAD4C8" } else { "#2B2925" };
    format!(".reader, toolbarview.reader-chrome {{ background: rgb({},{},{}); }} .reader-page label.eyebrow, .page-placeholder label {{ color: {ink}; }}", e[0], e[1], e[2])
}

/// Bar colours for a reader surface ("" = follow the app theme). Values are the Quiet Atelier Paper/Charcoal tokens.
fn surface_bar_css(surface: &str) -> String {
    // (raised, rule, text, text2, well, accent, shade)
    let t = match surface {
        "charcoal" | "blackout" | "black" | "gray" => ("#292826", "#363431", "#DAD4C8", "#ABA496", "#2E2C29", "#93AECB", "rgba(0,0,0,0.45)"),
        "paper" | "lamp" | "white" => ("#F8F7F3", "#D4CEC3", "#2B2925", "#5C574E", "#E2DED5", "#3A5A7A", "rgba(43,41,37,0.12)"),
        _ => return String::new(),
    };
    let (raised, rule, text, text2, well, accent, shade) = t;
    format!(
        ".reader-bar {{ background: {raised}; color: {text}; box-shadow: 0 0 0 1px {rule}, 0 12px 32px {shade}; }}
.reader-bar label, .reader-bar windowtitle .title {{ color: {text}; }}
.reader-bar .subtitle, .reader-bar .folio, .reader-bar .dim-label {{ color: {text2}; }}
.reader-bar label.mode-chip {{ background: {well}; color: {text2}; }}
.page-placeholder label, .reader-page label.eyebrow {{ color: {text2}; }}
.page-placeholder.failed label.folio {{ color: {text}; }}
.reader-bar button {{ color: {text2}; background: transparent; }}
.reader-bar button:hover, .reader-bar button:checked {{ color: {text}; background: {well}; }}
.reader-bar scale > trough {{ background: {rule}; }}
.reader-bar scale > trough > highlight {{ background: {accent}; }}
.reader-bar scale > trough > slider {{ background: {raised}; }}
{POPOVER_RESET}"
    )
}

/// GTK puts a menu button's popover under it in the CSS tree, so every `.reader-bar …` rule above also reaches the
/// Display and mode popovers, which keep the app theme's surface: put the app's own colours back inside them.
const POPOVER_RESET: &str = ".reader-bar popover label, .reader-bar popover checkbutton { color: @qa_text; }
.reader-bar popover button { color: @qa_text; background: @qa_well; }
.reader-bar popover button:hover, .reader-bar popover button:checked { color: @qa_text; background: mix(@qa_well, @qa_text, 0.08); }
.reader-bar popover dropdown > button { background: @qa_view; box-shadow: inset 0 0 0 1px @qa_edge; }
.reader-bar popover scale > trough { background: @qa_rule; }
.reader-bar popover scale > trough > highlight { background: @qa_accent; }
.reader-bar popover scale > trough > slider { background: @qa_raised; }
";

#[cfg(test)]
mod surface_tests {
    #[test]
    fn dark_surfaces_get_charcoal_bars() {
        assert!(super::surface_bar_css("blackout").contains("#292826"));
        assert!(super::surface_bar_css("lamp").contains("#F8F7F3"));
        assert!(super::surface_bar_css("theme").is_empty());
        // Text on a fixed surface uses that surface's ink, not the app theme's.
        assert!(super::surface_bar_css("charcoal").contains(".reader-page label.eyebrow { color: #ABA496; }"));
        assert!(super::smart_bg_css([250, 250, 250]).contains("color: #2B2925"));
        assert!(super::smart_bg_css([10, 10, 10]).contains("color: #DAD4C8"));
        // Popovers hanging off the bars keep the app theme's colours, after (so over) the surface's bar rules.
        let css = super::surface_bar_css("paper");
        assert!(css.find(".reader-bar popover label").unwrap() > css.find(".reader-bar label").unwrap());
    }
}

/// "Page 12 of 40" / "Pages 12–13 of 40" for a placeholder (`shown` are 0-based indices).
fn page_caption(shown: &[usize], n: usize) -> String {
    if n == 0 {
        return "Opening chapter…".into(); // nothing loaded yet: "Page 1 of 0" would be nonsense
    }
    match shown {
        [a, b, ..] => format!("Pages {}–{} of {n}", a + 1, b + 1),
        [a] => format!("Page {} of {n}", a + 1),
        [] => "Loading…".into(),
    }
}

/// Page placeholder (Quiet Atelier): a page-shaped, faintly tinted silhouette with 3 px corners, a spinner and an
/// italic folio while the image loads; on failure it says which page failed and why, and offers Retry.
#[derive(Clone)]
struct PageSlot {
    root: gtk::Box,
    spinner: gtk::Spinner,
    caption: gtk::Label,
    detail: gtk::Label,
    retry: gtk::Button,
}

impl PageSlot {
    /// `silhouette`: paged modes draw a fixed 2:3 page shape centred in the view; vertical mode fills the page's slot.
    fn new(silhouette: bool) -> Self {
        let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).valign(gtk::Align::Fill).build();
        root.add_css_class("page-placeholder");
        if silhouette {
            root.set_size_request(240, 360);
            root.set_halign(gtk::Align::Center);
            root.set_valign(gtk::Align::Center);
        }
        let inner = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).valign(gtk::Align::Center).vexpand(true).halign(gtk::Align::Center).margin_start(16).margin_end(16).build();
        let spinner = gtk::Spinner::builder().width_request(32).height_request(32).halign(gtk::Align::Center).build();
        let caption = gtk::Label::builder().justify(gtk::Justification::Center).wrap(true).build();
        caption.add_css_class("folio");
        let detail = gtk::Label::builder().justify(gtk::Justification::Center).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).max_width_chars(24).visible(false).build();
        detail.add_css_class("caption");
        let retry = gtk::Button::builder().label("Retry").halign(gtk::Align::Center).visible(false).build();
        retry.add_css_class("compact");
        for w in [spinner.upcast_ref::<gtk::Widget>(), caption.upcast_ref(), detail.upcast_ref(), retry.upcast_ref()] {
            inner.append(w);
        }
        root.append(&inner);
        root.set_visible(false);
        PageSlot { root, spinner, caption, detail, retry }
    }

    fn loading(&self, caption: &str) {
        self.caption.set_label(caption);
        self.spinner.set_spinning(true);
        self.spinner.set_visible(true);
        self.detail.set_visible(false);
        self.retry.set_visible(false);
        self.root.remove_css_class("failed");
        self.root.set_visible(true);
        self.root.update_property(&[gtk::accessible::Property::Label(&format!("Loading {}", caption.to_lowercase()))]);
    }

    fn chapter_failed(&self, err: &str) {
        self.failed(0, err);
        self.caption.set_label("Chapter couldn't open");
    }

    fn failed(&self, i: usize, err: &str) {
        self.caption.set_label(&format!("Page {} couldn't load", i + 1));
        self.detail.set_label(err);
        self.detail.set_visible(!err.is_empty());
        self.spinner.set_spinning(false);
        self.spinner.set_visible(false);
        self.retry.set_visible(true);
        self.root.add_css_class("failed");
        self.root.set_visible(true);
    }

    fn hide(&self) {
        self.spinner.set_spinning(false);
        self.root.set_visible(false);
    }
}

#[cfg(test)]
mod slot_tests {
    #[test]
    fn captions() {
        assert_eq!(super::page_caption(&[11], 40), "Page 12 of 40");
        assert_eq!(super::page_caption(&[11, 12], 40), "Pages 12–13 of 40");
        assert_eq!(super::page_caption(&[0], 0), "Opening chapter…");
    }
}
