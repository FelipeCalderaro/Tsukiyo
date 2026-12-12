//! Platform picker (after KokonutUI's platform picker) for Settings → Tracking: pick a tracker from a grid, log in
//! without leaving the page, and come back to the grid with it counted.
use crate::{Ctx, arr, s};
use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

const OAUTH: &str = "mutation($t:Int!,$u:String!){loginTrackerOAuth(input:{trackerId:$t,callbackUrl:$u}){isLoggedIn}}";

struct Picker {
    ctx: Ctx,
    stack: gtk::Stack,
    grid: gtk::FlowBox,
    meter: gtk::Label,
    bar: gtk::ProgressBar,
    /// The tracker last opened: its tile takes the focus back.
    last: RefCell<Option<i64>>,
}

/// The tracker panel and the function that (re)loads it.
pub fn trackers(ctx: &Ctx) -> (gtk::Widget, Rc<dyn Fn()>) {
    let grid = gtk::FlowBox::builder().homogeneous(true).selection_mode(gtk::SelectionMode::None).min_children_per_line(1).max_children_per_line(2).column_spacing(6).row_spacing(6).valign(gtk::Align::Start).css_classes(["picker-page"]).build();
    let stack = gtk::Stack::builder().transition_duration(180).vhomogeneous(false).interpolate_size(true).build();
    stack.add_named(&grid, Some("pick"));
    let meter = gtk::Label::builder().xalign(0.0).hexpand(true).css_classes(["caption", "dim-label"]).build();
    let bar = gtk::ProgressBar::builder().width_request(80).valign(gtk::Align::Center).accessible_role(gtk::AccessibleRole::Presentation).build();
    let foot = gtk::Box::builder().spacing(12).css_classes(["picker-meter"]).build();
    foot.append(&meter);
    foot.append(&bar);
    let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["platform-picker"]).build();
    root.append(&stack);
    root.append(&foot);
    let p = Rc::new(Picker { ctx: ctx.clone(), stack, grid, meter, bar, last: Default::default() });
    (root.upcast(), Rc::new(move || p.load()))
}

impl Picker {
    fn load(self: &Rc<Self>) {
        let me = self.clone();
        self.ctx.run(|c| c.gql("{trackers{nodes{id name icon isLoggedIn isTokenExpired authUrl}}}", json!({})), move |v| {
            let ts = arr(&v["trackers"]["nodes"]);
            me.grid.remove_all();
            for t in &ts {
                let tile = me.tile(t);
                me.grid.append(&tile);
                if let Some(c) = tile.parent() {
                    c.set_focusable(false); // the button inside is the one tab stop
                }
                if *me.last.borrow() == t["id"].as_i64() {
                    tile.grab_focus();
                }
            }
            let on = ts.iter().filter(|t| t["isLoggedIn"] == true).count();
            me.meter.set_label(&format!("{on} of {} trackers connected", ts.len()));
            me.bar.set_fraction(on as f64 / ts.len().max(1) as f64);
        });
    }

    fn back(self: &Rc<Self>) {
        self.stack.set_transition_type(gtk::StackTransitionType::SlideRight);
        self.stack.set_visible_child_name("pick");
        self.load();
    }

    fn tile(self: &Rc<Self>, t: &Value) -> gtk::Button {
        let b = gtk::Box::builder().spacing(12).build();
        b.append(&self.mark(t, 28));
        b.append(&gtk::Label::builder().label(s(&t["name"])).xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).build());
        let state = match (t["isLoggedIn"] == true, t["isTokenExpired"] == true) {
            (true, true) => Some(("Login expired", "tag-warn")),
            (true, false) => Some(("Connected", "dim-label")),
            _ => None,
        };
        match state {
            Some((text, css)) => b.append(&gtk::Label::builder().label(text).css_classes(["caption", css]).build()),
            None => b.append(&gtk::Image::builder().icon_name("go-next-symbolic").css_classes(["tile-arrow"]).build()),
        }
        let tile = gtk::Button::builder().child(&b).width_request(230).css_classes(["platform-tile"]).build();
        let (me, t) = (Rc::downgrade(self), t.clone());
        tile.connect_clicked(move |_| if let Some(me) = me.upgrade() { me.open(&t) });
        tile
    }

    fn mark(&self, t: &Value, size: i32) -> gtk::Widget {
        let w = crate::thumb(&self.ctx, &s(&t["icon"]), size, size, gtk::ContentFit::Contain);
        w.add_css_class("platform-mark");
        w
    }

    /// The connect step: what logging in takes, or Log out for one that's connected.
    fn open(self: &Rc<Self>, t: &Value) {
        let (id, name) = (t["id"].as_i64().unwrap_or(0), s(&t["name"]));
        *self.last.borrow_mut() = Some(id);
        let connected = t["isLoggedIn"] == true && t["isTokenExpired"] != true;
        let page = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["picker-page"]).build();
        let back = gtk::Button::builder().child(&adw::ButtonContent::builder().icon_name("go-previous-symbolic").label("All trackers").build()).halign(gtk::Align::Start).css_classes(["flat", "compact"]).build();
        // Weak throughout: these buttons live inside the picker.
        let me = Rc::downgrade(self);
        back.connect_clicked(move |_| if let Some(me) = me.upgrade() { me.back() });
        let head = gtk::Box::builder().spacing(12).margin_top(12).build();
        head.append(&self.mark(t, 40));
        head.append(&gtk::Label::builder().label(if connected { name.clone() } else { format!("Connect {name}") }).css_classes(["title-4"]).build());
        page.append(&back);
        page.append(&head);
        let hint = |text: &str| page.append(&gtk::Label::builder().label(text).xalign(0.0).wrap(true).margin_top(12).css_classes(["dim-label"]).build());
        let auth = s(&t["authUrl"]);
        if connected {
            hint("Chapters you finish are sent here, and progress recorded there comes back to your library.");
            let out = gtk::Button::builder().label("Log out").halign(gtk::Align::End).margin_top(20).css_classes(["destructive-action"]).build();
            let me = Rc::downgrade(self);
            out.connect_clicked(move |b| {
                let Some(me) = me.upgrade() else { return };
                b.set_sensitive(false);
                let (me2, b) = (me.clone(), b.clone());
                me.ctx.run_or(move |cl| cl.gql("mutation($t:Int!){logoutTracker(input:{trackerId:$t}){clientMutationId}}", json!({"t": id})), move |_| me2.back(), move |_| b.set_sensitive(true));
            });
            page.append(&out);
        } else if auth.is_empty() {
            hint(&format!("Log in with your {name} account. The password goes to {name} through the backend and isn't kept by Tsukiyo."));
            self.credentials(&page, id, &name);
        } else {
            hint(&format!("You'll sign in on {name} and come straight back. If the browser doesn't return here, copy the address you end up on and paste it below."));
            self.oauth(&page, id, &name, auth);
        }
        if let Some(old) = self.stack.child_by_name("connect") {
            self.stack.remove(&old);
        }
        self.stack.add_named(&page, Some("connect"));
        self.stack.set_transition_type(gtk::StackTransitionType::SlideLeft);
        self.stack.set_visible_child_name("connect");
    }

    /// "Continue with …", which turns into a spinner while the login runs.
    fn go_button(name: &str) -> (gtk::Button, Rc<dyn Fn(bool)>) {
        let spin = gtk::Spinner::builder().spinning(true).visible(false).build();
        let label = gtk::Label::new(None);
        let b = gtk::Box::builder().spacing(8).halign(gtk::Align::Center).build();
        b.append(&spin);
        b.append(&label);
        let go = gtk::Button::builder().child(&b).halign(gtk::Align::End).margin_top(20).css_classes(["suggested-action"]).build();
        let (g, idle) = (go.downgrade(), format!("Continue with {name}"));
        let busy: Rc<dyn Fn(bool)> = Rc::new(move |on| {
            if let Some(g) = g.upgrade() {
                g.set_sensitive(!on);
            }
            spin.set_visible(on);
            label.set_label(if on { "Connecting…" } else { &idle });
        });
        busy(false);
        (go, busy)
    }

    fn oauth(self: &Rc<Self>, page: &gtk::Box, id: i64, name: &str, auth: String) {
        let list = crate::boxed_list();
        list.set_margin_top(16);
        let cb = adw::EntryRow::builder().title("Callback address").show_apply_button(true).build();
        list.append(&cb);
        page.append(&list);
        let me = Rc::downgrade(self);
        cb.connect_apply(move |e| {
            let Some(me) = me.upgrade() else { return };
            let (url, me2) = (e.text().to_string(), me.clone());
            me.ctx.run(move |cl| cl.gql(OAUTH, json!({"t": id, "u": url})), move |_| me2.back());
        });
        let (go, busy) = Self::go_button(name);
        page.append(&go);
        // Leaving this step (Back, or Settings closing) stops the loopback listener.
        let cancel = Arc::new(AtomicBool::new(false));
        let c = cancel.clone();
        page.connect_unrealize(move |_| c.store(true, Relaxed));
        let (me, name) = (Rc::downgrade(self), name.to_string());
        go.connect_clicked(move |_| {
            let Some(me) = me.upgrade() else { return };
            let (listener, url) = match crate::oauth::prepare(&auth, id, &name) {
                Ok(v) => v,
                Err(e) => return me.ctx.toast(e.to_string()),
            };
            gtk::UriLauncher::new(&url).launch(Some(&me.ctx.window), gio::Cancellable::NONE, |_| ());
            busy(true);
            let (stop, stopped, me2, busy, ctx) = (cancel.clone(), cancel.clone(), me.clone(), busy.clone(), me.ctx.clone());
            let client = ctx.client.clone();
            glib::spawn_future_local(async move {
                let r = gio::spawn_blocking(move || client.gql(OAUTH, json!({"t": id, "u": crate::oauth::wait(listener, stop)?}))).await;
                match r.unwrap_or_else(|_| Err("internal error: worker panicked".into())) {
                    _ if stopped.load(Relaxed) => (), // the user went back: nothing to report
                    Ok(_) => me2.back(),
                    Err(e) => {
                        ctx.toast(e.to_string());
                        busy(false);
                    }
                }
            });
        });
    }

    fn credentials(self: &Rc<Self>, page: &gtk::Box, id: i64, name: &str) {
        let list = crate::boxed_list();
        list.set_margin_top(16);
        let user = adw::EntryRow::builder().title("Username / e-mail").build();
        let pass = adw::PasswordEntryRow::builder().title("Password").build();
        list.append(&user);
        list.append(&pass);
        page.append(&list);
        let (go, busy) = Self::go_button(name);
        page.append(&go);
        let g = go.downgrade();
        pass.connect_entry_activated(move |_| if let Some(g) = g.upgrade() { g.emit_clicked() });
        let me = Rc::downgrade(self);
        go.connect_clicked(move |_| {
            let Some(me) = me.upgrade() else { return };
            let (un, pw) = (user.text().to_string(), pass.text().to_string());
            if un.is_empty() || pw.is_empty() {
                return me.ctx.toast("Enter a username and password");
            }
            busy(true);
            let (me2, busy) = (me.clone(), busy.clone());
            me.ctx.run_or(
                move |cl| cl.gql("mutation($t:Int!,$u:String!,$p:String!){loginTrackerCredentials(input:{trackerId:$t,username:$u,password:$p}){isLoggedIn}}", json!({"t": id, "u": un, "p": pw})),
                move |_| me2.back(),
                move |_| busy(false),
            );
        });
    }
}
