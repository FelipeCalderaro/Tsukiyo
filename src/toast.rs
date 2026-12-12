//! Promise toasts (after KokonutUI's promise toast): one card follows a job from start to finish. Its ring spins while
//! the job runs and closes into a check or an error mark; then it offers Undo or Retry and times out. Cards stack, and
//! fan out on hover or keyboard focus (the stylesheet does that part). Plain messages stay `Ctx::toast`.
use crate::Ctx;
use crate::backend::{Client, Result};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::{Cell, RefCell};
use std::f64::consts::{FRAC_PI_2, TAU};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Duration;

/// Reports (done, total) from the worker thread.
pub type Report = dyn Fn(usize, usize) + Send + Sync;
type Work<T> = Arc<dyn Fn(&Client, &Report) -> Result<T> + Send + Sync>;
type Done<T> = Rc<dyn Fn(std::result::Result<T, String>) -> (String, String)>;

pub struct Task {
    pub title: String,
    /// Second line until the job reports progress.
    pub body: String,
    /// ("Checking", "series") reads "Checking 12 of 80 series".
    pub counted: (&'static str, &'static str),
}

/// What the Undo button on a finished job does, and the title once it's undone.
pub struct Undo {
    pub run: Arc<dyn Fn(&Client) -> Result<()> + Send + Sync>,
    pub done: Rc<dyn Fn()>,
    pub title: String,
}

impl Ctx {
    /// Run `work` on a worker thread behind a promise toast. `done` gets the outcome on the GTK thread and returns the
    /// toast's final title and body; it runs again if the user retries, and so does `work`.
    pub fn task<T: Send + 'static>(&self, t: Task, work: impl Fn(&Client, &Report) -> Result<T> + Send + Sync + 'static, done: impl Fn(std::result::Result<T, String>) -> (String, String) + 'static, undo: Option<Undo>) {
        let card = Card::new(self);
        start(self, &card, t, Arc::new(work), Rc::new(done), undo.map(Rc::new));
    }
}

fn start<T: Send + 'static>(ctx: &Ctx, card: &Rc<Card>, t: Task, work: Work<T>, done: Done<T>, undo: Option<Rc<Undo>>) {
    card.begin(&t.title, &t.body);
    let progress: Arc<(AtomicUsize, AtomicUsize)> = Arc::default();
    let (c, p, counted) = (Rc::downgrade(card), progress.clone(), t.counted);
    glib::timeout_add_local(Duration::from_millis(100), move || {
        let Some(c) = c.upgrade().filter(|c| c.state.get() == State::Running) else { return glib::ControlFlow::Break };
        let (n, total) = (p.0.load(Relaxed), p.1.load(Relaxed));
        if total > 0 {
            c.body.set_label(&format!("{} {n} of {total} {}", counted.0, counted.1));
            c.body.set_visible(true);
            c.bar.set_visible(true);
            c.bar.set_fraction(n as f64 / total as f64);
        }
        glib::ControlFlow::Continue
    });
    let (ctx, card, client, w) = (ctx.clone(), card.clone(), ctx.client.clone(), work.clone());
    glib::spawn_future_local(async move {
        let r = gio::spawn_blocking(move || w(&client, &move |n, total| { progress.0.store(n, Relaxed); progress.1.store(total, Relaxed) })).await;
        let r = r.unwrap_or_else(|_| Err("internal error: worker panicked".into())).map_err(|e| e.to_string());
        let ok = r.is_ok();
        let (title, body) = done(r);
        card.settle(&ctx, ok, &title, &body);
        let weak = Rc::downgrade(&card);
        if !ok {
            card.action("Retry", None, move || {
                if let Some(card) = weak.upgrade() {
                    start(&ctx, &card, Task { title: "Trying again".into(), body: String::new(), counted }, work.clone(), done.clone(), undo.clone());
                }
            });
        } else if let Some(u) = undo {
            card.action("Undo", Some(card.life_ring()), move || {
                if let Some(card) = weak.upgrade() {
                    let (run, u) = (u.run.clone(), u.clone());
                    let done: Done<()> = Rc::new(move |r| match r {
                        Ok(()) => {
                            (u.done)();
                            (u.title.clone(), String::new())
                        }
                        Err(e) => ("Couldn't undo".into(), e),
                    });
                    start(&ctx, &card, Task { title: "Undoing".into(), body: String::new(), counted: ("", "") }, Arc::new(move |c: &Client, _: &Report| run(c)), done, None);
                }
            });
        }
    });
}

/// The stack the cards live in, newest in front. Sits in the window's bottom corner, clear of plain toasts.
pub fn stack() -> gtk::Box {
    let b = gtk::Box::builder().orientation(gtk::Orientation::Vertical).halign(gtk::Align::End).valign(gtk::Align::End).margin_end(24).margin_bottom(24).visible(false).css_classes(["promise-toasts"]).build();
    b.update_property(&[gtk::accessible::Property::Label("Notifications")]);
    b
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Running,
    Ok,
    Failed,
}

struct Card {
    root: gtk::Overlay,
    ring: gtk::DrawingArea,
    title: gtk::Label,
    body: gtk::Label,
    bar: gtk::ProgressBar,
    actions: gtk::Box,
    state: Cell<State>,
    /// Frame time (µs) the job settled at, for the closing ring.
    settled: Cell<i64>,
    /// 1 → 0 while a settled card waits to leave.
    life: Cell<f64>,
    stack: gtk::Box,
    life_ring: RefCell<Option<gtk::DrawingArea>>,
}

fn animations() -> bool {
    gtk::Settings::default().is_none_or(|s| s.is_gtk_enable_animations())
}

fn ease_out(t: f64) -> f64 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(4)
}

thread_local! {
    /// Moves the card being swiped (GTK has no per-widget transform outside a layout manager).
    static SWIPE: gtk::CssProvider = {
        let p = gtk::CssProvider::new();
        if let Some(d) = gdk::Display::default() {
            gtk::style_context_add_provider_for_display(&d, &p, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 2);
        }
        p
    };
}

impl Card {
    fn new(ctx: &Ctx) -> Rc<Self> {
        let ring = gtk::DrawingArea::builder().content_width(32).content_height(32).valign(gtk::Align::Center).accessible_role(gtk::AccessibleRole::Presentation).build();
        let line = |css: &str| gtk::Label::builder().xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).css_classes([css]).build();
        let (title, body) = (line("heading"), line("toast-body"));
        let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(1).hexpand(true).valign(gtk::Align::Center).build();
        text.append(&title);
        text.append(&body);
        let actions = gtk::Box::builder().valign(gtk::Align::Center).build();
        let close = gtk::Button::builder().icon_name("window-close-symbolic").tooltip_text("Dismiss").valign(gtk::Align::Center).css_classes(["flat", "circular", "toast-close"]).build();
        let row = gtk::Box::builder().spacing(12).css_classes(["toast-row"]).build();
        for w in [ring.upcast_ref::<gtk::Widget>(), text.upcast_ref(), actions.upcast_ref(), close.upcast_ref()] {
            row.append(w);
        }
        let bar = gtk::ProgressBar::builder().valign(gtk::Align::End).visible(false).css_classes(["progress-rule"]).accessible_role(gtk::AccessibleRole::Presentation).build();
        let root = gtk::Overlay::builder().child(&row).overflow(gtk::Overflow::Hidden).css_classes(["promise-toast"]).accessible_role(gtk::AccessibleRole::Status).build();
        root.add_overlay(&bar);
        let card = Rc::new(Card { root, ring, title, body, bar, actions, state: Cell::new(State::Running), settled: Cell::new(0), life: Cell::new(1.0), stack: ctx.tasks.clone(), life_ring: RefCell::default() });

        let c = Rc::downgrade(&card);
        card.ring.set_draw_func(move |a, cr, _, _| if let Some(c) = c.upgrade() { c.draw_ring(a, cr) });
        let c = Rc::downgrade(&card);
        close.connect_clicked(move |_| if let Some(c) = c.upgrade() { c.leave("leaving") });
        let keys = gtk::EventControllerKey::new();
        let c = Rc::downgrade(&card);
        keys.connect_key_pressed(move |_, k, _, _| match c.upgrade() {
            Some(c) if k == gdk::Key::Escape => {
                c.leave("leaving");
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        });
        card.root.add_controller(keys);
        // Swipe right to dismiss: past 100 px, or a quick flick.
        let drag = gtk::GestureDrag::new();
        let place = |x: f64| SWIPE.with(|p| p.load_from_string(&format!(".promise-toasts > .promise-toast.swiping {{ transform: translateX({:.0}px); opacity: {:.2}; transition: none; }}", x, (1.0 - x / 320.0).max(0.2))));
        let c = Rc::downgrade(&card);
        drag.connect_drag_update(move |_, x, _| if let Some(c) = c.upgrade().filter(|_| x > 4.0) {
            place(x);
            c.root.add_css_class("swiping");
        });
        let (c, began) = (Rc::downgrade(&card), Rc::new(Cell::new(0)));
        let b = began.clone();
        drag.connect_drag_begin(move |_, _, _| b.set(glib::monotonic_time()));
        drag.connect_drag_end(move |_, x, _| if let Some(c) = c.upgrade() {
            let speed = x / ((glib::monotonic_time() - began.get()) as f64 / 1e6).max(0.001);
            c.root.remove_css_class("swiping");
            if x > 100.0 || (x > 24.0 && speed > 400.0) {
                c.leave("swiped");
            }
        });
        card.root.add_controller(drag);
        // The widget keeps its card: everything else refers to it weakly.
        let keep = RefCell::new(Some(card.clone()));
        card.root.connect_parent_notify(move |w| if w.parent().is_none() { keep.take(); });
        card.stack.append(&card.root);
        card.stack.set_visible(true);
        card
    }

    fn begin(self: &Rc<Self>, title: &str, body: &str) {
        self.state.set(State::Running);
        self.bar.set_visible(false);
        self.clear_actions();
        self.say(title, body);
        self.ring.set_css_classes(&["tag-run"]);
        self.animate_ring();
    }

    fn settle(self: &Rc<Self>, ctx: &Ctx, ok: bool, title: &str, body: &str) {
        self.state.set(if ok { State::Ok } else { State::Failed });
        self.settled.set(glib::monotonic_time());
        self.bar.set_visible(false);
        self.say(title, body);
        self.ring.set_css_classes(&[if ok { "tag-ok" } else { "tag-err" }]);
        self.animate_ring();
        self.life.set(1.0);
        // An error stays twice as long: there is something to read and to press.
        let stay = if ok { 5.0 } else { 10.0 };
        let (c, win, at) = (Rc::downgrade(self), ctx.window.clone(), self.settled.get());
        glib::timeout_add_local(Duration::from_millis(100), move || {
            let Some(c) = c.upgrade().filter(|c| c.settled.get() == at && c.state.get() != State::Running) else { return glib::ControlFlow::Break };
            // Reading it, or away from the window: wait.
            if c.stack.state_flags().intersects(gtk::StateFlags::PRELIGHT | gtk::StateFlags::FOCUS_WITHIN) || !win.is_active() {
                return glib::ControlFlow::Continue;
            }
            c.life.set(c.life.get() - 0.1 / stay);
            if let Some(r) = &*c.life_ring.borrow() {
                r.queue_draw();
            }
            if c.life.get() > 0.0 {
                return glib::ControlFlow::Continue;
            }
            c.leave("leaving");
            glib::ControlFlow::Break
        });
    }

    fn say(&self, title: &str, body: &str) {
        self.title.set_label(title);
        self.body.set_label(body);
        self.body.set_visible(!body.is_empty());
        self.root.set_tooltip_text(Some(body).filter(|b| b.chars().count() > 44)); // cut off on the card
        self.root.update_property(&[gtk::accessible::Property::Label(&format!("{title}. {body}"))]);
    }

    fn clear_actions(&self) {
        while let Some(w) = self.actions.first_child() {
            self.actions.remove(&w);
        }
        self.life_ring.take();
    }

    fn action(&self, label: &str, ring: Option<gtk::DrawingArea>, f: impl Fn() + 'static) {
        let b = gtk::Box::builder().spacing(6).build();
        if let Some(r) = ring {
            b.append(&r);
        }
        b.append(&gtk::Label::new(Some(label)));
        let b = gtk::Button::builder().child(&b).css_classes(["compact"]).build();
        b.connect_clicked(move |_| f());
        self.actions.append(&b);
    }

    /// The ring in Undo that drains as the card's time runs out.
    fn life_ring(self: &Rc<Self>) -> gtk::DrawingArea {
        let a = gtk::DrawingArea::builder().content_width(16).content_height(16).valign(gtk::Align::Center).build();
        let c = Rc::downgrade(self);
        a.set_draw_func(move |a, cr, _, _| {
            let Some(card) = c.upgrade() else { return };
            let c = a.color();
            cr.set_line_width(2.0);
            for (alpha, part) in [(0.25, 1.0), (1.0, card.life.get())] {
                cr.set_source_rgba(c.red().into(), c.green().into(), c.blue().into(), alpha);
                cr.arc(8.0, 8.0, 6.0, -FRAC_PI_2, -FRAC_PI_2 + TAU * part);
                let _ = cr.stroke();
            }
        });
        *self.life_ring.borrow_mut() = Some(a.clone());
        a
    }

    fn animate_ring(self: &Rc<Self>) {
        self.ring.queue_draw();
        if !animations() {
            return;
        }
        let (c, state) = (Rc::downgrade(self), self.state.get());
        self.ring.add_tick_callback(move |a, _| {
            a.queue_draw();
            let Some(c) = c.upgrade().filter(|c| c.state.get() == state) else { return glib::ControlFlow::Break };
            if state == State::Running || glib::monotonic_time() - c.settled.get() < 600_000 { glib::ControlFlow::Continue } else { glib::ControlFlow::Break }
        });
    }

    fn draw_ring(&self, a: &gtk::DrawingArea, cr: &gtk::cairo::Context) {
        let c = a.color();
        cr.set_source_rgba(c.red().into(), c.green().into(), c.blue().into(), c.alpha().into());
        cr.set_line_width(2.5);
        cr.set_line_cap(gtk::cairo::LineCap::Round);
        cr.set_line_join(gtk::cairo::LineJoin::Round);
        let now = glib::monotonic_time();
        let state = self.state.get();
        let ms = if state == State::Running { 0.0 } else if animations() { (now - self.settled.get()) as f64 / 1e3 } else { f64::MAX };
        // A third of a circle, one turn per 0.9 s; it closes over 350 ms, then the mark draws itself.
        let turn = if state == State::Running && animations() { (now % 900_000) as f64 / 900_000.0 } else { 0.0 };
        let arc = 0.3 + 0.7 * ease_out(ms / 350.0);
        cr.arc(16.0, 16.0, 13.0, TAU * turn - FRAC_PI_2, TAU * (turn + arc) - FRAC_PI_2);
        let _ = cr.stroke();
        let t = ease_out((ms - 200.0) / 250.0);
        if t <= 0.0 {
            return;
        }
        if state == State::Ok {
            // The short leg is about a third of the check.
            let (p, q, r) = ((10.5, 16.5), (14.1, 20.0), (21.5, 12.4));
            let (u, v) = ((t / 0.33).min(1.0), ((t - 0.33) / 0.67).max(0.0));
            cr.move_to(p.0, p.1);
            cr.line_to(p.0 + (q.0 - p.0) * u, p.1 + (q.1 - p.1) * u);
            if v > 0.0 {
                cr.line_to(q.0 + (r.0 - q.0) * v, q.1 + (r.1 - q.1) * v);
            }
        } else {
            cr.move_to(16.0, 10.0);
            cr.line_to(16.0, 10.0 + 7.5 * t);
            cr.move_to(16.0, 21.6);
            cr.line_to(16.0, 21.7);
        }
        let _ = cr.stroke();
    }

    /// Play the stylesheet's exit (`leaving` drops and fades, `swiped` carries on to the right), then remove the card.
    fn leave(self: &Rc<Self>, how: &str) {
        self.root.add_css_class(how);
        let (root, stack) = (self.root.clone(), self.stack.clone());
        glib::timeout_add_local_once(Duration::from_millis(if animations() { 180 } else { 0 }), move || {
            if root.parent().is_some() {
                stack.remove(&root);
                stack.set_visible(stack.first_child().is_some());
            }
        });
    }
}

/// Dev only (MD_DIALOG=toasts): every state at once, without touching the backend.
#[cfg(debug_assertions)]
pub fn debug_demo(ctx: &Ctx) {
    let sleep = |ms| std::thread::sleep(Duration::from_millis(ms));
    let t = |title: &str, body: &str| Task { title: title.into(), body: body.into(), counted: ("Checking", "series") };
    ctx.task(t("Migrating", "2 series"), move |_, _| { sleep(900); Err::<(), _>("The source timed out".into()) }, |r| ("Migration failed".into(), r.err().unwrap_or_default()), None);
    ctx.task(t("Removing", "3 series"), move |_, _| { sleep(1200); Ok(()) }, |_| ("Removed 3 series".into(), "Read progress is kept".into()), Some(Undo { run: Arc::new(|_| Ok(())), done: Rc::new(|| ()), title: "Back in the library".into() }));
    ctx.task(t("Checking library", "Starting…"), move |_, report| { for i in 0..200 { report(i, 200); sleep(100) } Ok(()) }, |_| ("Library checked".into(), "200 series".into()), None);
}
