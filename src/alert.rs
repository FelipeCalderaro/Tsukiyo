//! Inline alert (after KokonutUI's inline alert) for the Updates page: the series the last library update couldn't
//! refresh. Retry runs them again one at a time, and the card wipes from red to green as they pass.
use crate::{Ctx, arr, details, s};
use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

struct Check {
    id: i64,
    row: gtk::Box,
    glyph: gtk::Stack,
    word: gtk::Label,
    detail: gtk::Label,
    ok: Cell<bool>,
}

impl Check {
    fn set(&self, state: &str) {
        self.glyph.set_visible_child_name(state);
        self.word.set_label(match state { "ok" => "Updated", "run" => "Checking", _ => "Failed" });
        self.ok.set(state == "ok");
    }
}

/// Glyphs for one state machine: failed, running, passed; cross-fading.
fn glyphs(size: i32) -> gtk::Stack {
    let st = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).transition_duration(180).valign(gtk::Align::Center).halign(gtk::Align::Center).build();
    let icon = |name: &str| gtk::Image::builder().icon_name(name).pixel_size(size).build();
    st.add_named(&icon("dialog-warning-symbolic"), Some("err"));
    st.add_named(&gtk::Spinner::builder().spinning(true).width_request(size).height_request(size).build(), Some("run"));
    st.add_named(&icon("object-select-symbolic"), Some("ok"));
    st
}

pub struct UpdateAlert {
    ctx: Ctx,
    pub root: gtk::Revealer,
    card: gtk::Overlay,
    wipe: gtk::DrawingArea,
    /// 0 (red) to 1 (green), as drawn.
    green: Rc<Cell<f64>>,
    badge: gtk::Stack,
    title: gtk::Label,
    message: gtk::Label,
    list: gtk::Box,
    open: gtk::Revealer,
    toggle: gtk::Button,
    retry: gtk::Button,
    checks: RefCell<Vec<Rc<Check>>>,
    total: Cell<i64>,
    /// Which update is shown, so a dismissed or fixed alert stays gone until the next one.
    shown: RefCell<Option<String>>,
    reload: Rc<dyn Fn()>,
}

impl UpdateAlert {
    /// `reload` runs after a retry brought in something new.
    pub fn new(ctx: &Ctx, reload: Rc<dyn Fn()>) -> Rc<Self> {
        let green: Rc<Cell<f64>> = Rc::default();
        let wipe = gtk::DrawingArea::builder().css_classes(["alert-wipe"]).accessible_role(gtk::AccessibleRole::Presentation).build();
        let g = green.clone();
        wipe.set_draw_func(move |a, cr, w, h| {
            let c = a.color();
            cr.set_source_rgba(c.red().into(), c.green().into(), c.blue().into(), c.alpha().into());
            cr.rectangle(0.0, 0.0, w as f64 * g.get(), h as f64);
            let _ = cr.fill();
        });
        let badge = glyphs(16);
        badge.add_css_class("alert-badge");
        badge.set_valign(gtk::Align::Start);
        let label = |css: &str| gtk::Label::builder().xalign(0.0).wrap(true).css_classes([css]).build();
        let (title, message) = (label("heading"), label("alert-message"));
        let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).hexpand(true).build();
        text.append(&title);
        text.append(&message);
        let close = gtk::Button::builder().icon_name("window-close-symbolic").tooltip_text("Dismiss").valign(gtk::Align::Start).css_classes(["flat", "circular", "toast-close"]).build();
        let head = gtk::Box::builder().spacing(12).build();
        head.append(&text);
        head.append(&close);
        let list = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).margin_top(12).build();
        let open = gtk::Revealer::builder().child(&list).transition_duration(300).build();
        let retry = gtk::Button::builder().css_classes(["compact", "suggested-action"]).build();
        let toggle = gtk::Button::builder().css_classes(["compact"]).build();
        let actions = gtk::Box::builder().spacing(8).margin_top(12).build();
        actions.append(&retry);
        actions.append(&toggle);
        let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).build();
        for w in [head.upcast_ref::<gtk::Widget>(), open.upcast_ref(), actions.upcast_ref()] {
            body.append(w);
        }
        let content = gtk::Box::builder().spacing(12).css_classes(["alert-content"]).build();
        content.append(&badge);
        content.append(&body);
        let card = gtk::Overlay::builder().child(&wipe).overflow(gtk::Overflow::Hidden).css_classes(["inline-alert"]).accessible_role(gtk::AccessibleRole::Alert).build();
        card.add_overlay(&content);
        card.set_measure_overlay(&content, true);
        let root = gtk::Revealer::builder().child(&card).transition_type(gtk::RevealerTransitionType::Crossfade).transition_duration(250).visible(false).build();
        let me = Rc::new(UpdateAlert { ctx: ctx.clone(), root, card, wipe, green, badge, title, message, list, open, toggle, retry, checks: Default::default(), total: Cell::new(0), shown: Default::default(), reload });
        let m = Rc::downgrade(&me);
        close.connect_clicked(move |_| if let Some(m) = m.upgrade() { m.hide() });
        let m = Rc::downgrade(&me);
        me.toggle.connect_clicked(move |_| if let Some(m) = m.upgrade() { m.unfold(!m.open.reveals_child()) });
        let m = Rc::downgrade(&me);
        me.retry.connect_clicked(move |_| if let Some(m) = m.upgrade() { m.run_again() });
        me
    }

    fn hide(&self) {
        self.root.set_reveal_child(false);
        self.root.set_visible(false);
    }

    fn unfold(&self, on: bool) {
        self.open.set_reveal_child(on);
        self.toggle.set_label(if on { "Hide series" } else { "Show series" });
        self.toggle.update_state(&[gtk::accessible::State::Expanded(Some(on))]);
    }

    /// Show the failures of the update identified by `key` (nothing to do when they're already up, or dismissed).
    pub fn show(self: &Rc<Self>, key: &str, failed: &[&Value], total: i64) {
        if self.shown.borrow().as_deref() == Some(key) {
            return;
        }
        *self.shown.borrow_mut() = Some(key.to_string());
        while let Some(w) = self.list.first_child() {
            self.list.remove(&w);
        }
        self.checks.borrow_mut().clear();
        if failed.is_empty() {
            return self.hide();
        }
        for u in failed {
            let c = self.check(u["manga"]["id"].as_i64().unwrap_or(0), &s(&u["manga"]["title"]));
            self.list.append(&c.row);
            self.checks.borrow_mut().push(c);
        }
        self.total.set(total.max(failed.len() as i64));
        self.green.set(0.0);
        self.unfold(failed.len() <= 6);
        self.settle();
        self.root.set_visible(true);
        self.root.set_reveal_child(true);
    }

    fn check(&self, id: i64, name: &str) -> Rc<Check> {
        let glyph = glyphs(16);
        glyph.add_css_class("alert-glyph");
        glyph.set_valign(gtk::Align::Start);
        let title = gtk::Label::builder().label(name).xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).tooltip_text(name).css_classes(["alert-name"]).build();
        let detail = gtk::Label::builder().xalign(0.0).wrap(true).wrap_mode(gtk::pango::WrapMode::WordChar).visible(false).css_classes(["mono", "alert-detail"]).build();
        let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).valign(gtk::Align::Center).build();
        text.append(&title);
        text.append(&detail);
        let word = gtk::Label::builder().css_classes(["alert-word"]).build();
        let row = gtk::Box::builder().spacing(10).build();
        glyph.set_valign(gtk::Align::Center);
        row.append(&glyph);
        row.append(&text);
        row.append(&word);
        let action = |label: &str, tip: &str, f: fn(&Ctx, i64)| {
            let b = gtk::Button::builder().label(label).tooltip_text(tip).valign(gtk::Align::Center).css_classes(["compact"]).build();
            let c = self.ctx.clone();
            b.connect_clicked(move |_| f(&c, id));
            row.append(&b);
        };
        action("Open", "Series details", details::open);
        action("Migrate", "Move to another source", details::migrate_by_id);
        let c = Rc::new(Check { id, row, glyph, word, detail, ok: Cell::new(false) });
        c.set("err");
        c
    }

    fn left(&self) -> usize {
        self.checks.borrow().iter().filter(|c| !c.ok.get()).count()
    }

    /// Wipe to the share of series that are fine again.
    fn turn_green(&self) {
        let n = self.checks.borrow().len();
        let to = (n - self.left()) as f64 / n.max(1) as f64;
        let (g, w) = (self.green.clone(), self.wipe.clone());
        let target = adw::CallbackAnimationTarget::new(move |v| {
            g.set(v);
            w.queue_draw();
        });
        adw::TimedAnimation::builder().widget(&self.wipe).value_from(self.green.get()).value_to(to).duration(600).easing(adw::Easing::EaseOutQuint).target(&target).build().play();
    }

    /// Nothing running: failed, or all clear.
    fn settle(&self) {
        let (left, n) = (self.left(), self.checks.borrow().len());
        let ok = left == 0;
        self.badge.set_visible_child_name(if ok { "ok" } else { "err" });
        self.card.set_css_classes(&["inline-alert", if ok { "ok" } else { "err" }]);
        let series = |n: i64| format!("{n} series");
        self.title.set_label(&if ok { "All caught up".into() } else { format!("{} couldn't update", series(left as i64)) });
        self.message.set_label(&if ok { format!("{} refreshed on the second try", series(n as i64)) } else { format!("{left} of {} failed. The source may be down, or the series moved: migrate it.", self.total.get()) });
        self.retry.set_visible(!ok);
        self.retry.set_label(&format!("Retry {left} failed"));
        self.toggle.set_visible(true);
    }

    fn run_again(self: &Rc<Self>) {
        let queue: Vec<Rc<Check>> = self.checks.borrow().iter().filter(|c| !c.ok.get()).cloned().collect();
        let (me, key) = (self.clone(), self.shown.borrow().clone());
        self.badge.set_visible_child_name("run");
        self.card.set_css_classes(&["inline-alert", "run"]);
        self.title.set_label("Checking again");
        // Not removed: focus stays near where it was.
        self.retry.set_visible(false);
        glib::spawn_future_local(async move {
            let n = queue.len();
            for (i, c) in queue.iter().enumerate() {
                me.message.set_label(&format!("{} left", n - i));
                c.set("run");
                let (client, id) = (me.ctx.client.clone(), c.id);
                let r = gio::spawn_blocking(move || client.gql("mutation($i:Int!){fetchChapters(input:{mangaId:$i}){clientMutationId}}", json!({"i": id})).map(|_| ()).map_err(|e| e.to_string())).await;
                // A newer update replaced the list meanwhile.
                if *me.shown.borrow() != key {
                    return;
                }
                let err = r.unwrap_or_else(|_| Err("internal error: worker panicked".into())).err();
                c.set(if err.is_none() { "ok" } else { "err" });
                c.detail.set_visible(err.is_some());
                c.detail.set_label(&err.unwrap_or_default());
                me.turn_green();
            }
            me.settle();
            if me.left() < n {
                (me.reload)();
            }
        });
    }
}

/// The failed series of a `libraryUpdateStatus` result.
pub fn failed(v: &Value) -> Vec<Value> {
    arr(&v["libraryUpdateStatus"]["mangaUpdates"]).into_iter().filter(|u| u["status"] == "FAILED").collect()
}
