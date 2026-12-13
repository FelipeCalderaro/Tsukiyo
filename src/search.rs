//! Multi-source fan-out (Komikku global search, feed, migration search): one `fetchSourceManga` per source, results
//! rendered per source as a horizontal strip of covers as they arrive.
use crate::{Ctx, arr, context_menu, details, s, scrolled};
use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub type Pick = Rc<dyn Fn(&Value, &Value)>; // (manga, source)

pub fn sources(c: &crate::backend::Client) -> crate::backend::Result<Vec<Value>> {
    let mut v: Vec<Value> = arr(&c.gql("{sources{nodes{id displayName lang iconUrl isConfigurable supportsLatest}}}", json!({}))?["sources"]["nodes"]).into_iter().filter(|x| x["id"] != "0").collect();
    v.sort_by_key(|x| s(&x["displayName"]).to_lowercase());
    Ok(v)
}

/// Sources the user pinned in Browse (shown first, and the default set for global search when any exist).
pub fn pinned(ctx: &Ctx) -> Vec<String> {
    serde_json::from_str(&ctx.pref("md.browse.pinned", "[]")).unwrap_or_default()
}

/// "Name [lang]", unless the name already carries its language ("Asura Scans (EN)").
pub fn label(src: &Value) -> String {
    let name = s(&src["displayName"]);
    if name.is_empty() {
        return "Unknown source (not installed)".into(); // the series' extension was removed
    }
    if name.ends_with(')') { name } else { format!("{name} [{}]", s(&src["lang"])) }
}

/// Run `kind` (SEARCH / LATEST / POPULAR) on every source. `token` is bumped by the caller to cancel: sources not yet
/// asked are skipped and results from an older run are dropped. `on_result` gets each source that answered with ≥1
/// manga; `progress(answered, total, hits)`.
/// ponytail: fixed 6 requests in flight — Cloudflare sources queue on the backend's single WebView (20 s each), so an
/// unbounded fan-out starves every other request; tune if searches feel slow.
pub fn fan_out(ctx: &Ctx, targets: Vec<Value>, kind: &'static str, query: Option<String>, token: Rc<Cell<u32>>, on_result: impl Fn(&Value, Vec<Value>) + 'static, progress: impl Fn(usize, usize, usize) + 'static) {
    const IN_FLIGHT: usize = 6;
    let g = token.get();
    let total = targets.len();
    let done: Rc<Cell<(usize, usize)>> = Rc::default();
    let (on_result, progress) = (Rc::new(on_result), Rc::new(progress));
    let queue = Rc::new(RefCell::new(std::collections::VecDeque::from(targets)));
    progress(0, total, 0);
    for _ in 0..IN_FLIGHT.min(total) {
        let (client, token, done, on_result, progress, q, queue) = (ctx.client.clone(), token.clone(), done.clone(), on_result.clone(), progress.clone(), query.clone(), queue.clone());
        glib::spawn_future_local(async move {
            loop {
                let Some(src) = queue.borrow_mut().pop_front() else { return };
                if token.get() != g {
                    return;
                }
                let (client, sid, q) = (client.clone(), s(&src["id"]), q.clone());
                let res = gio::spawn_blocking(move || {
                    client.gql("mutation($s:LongString!,$t:FetchSourceMangaType!,$q:String){fetchSourceManga(input:{source:$s,type:$t,page:1,query:$q}){mangas{id title thumbnailUrl inLibrary}}}", json!({"s": sid, "t": kind, "q": q}))
                })
                .await;
                if token.get() != g {
                    return;
                }
                // Per-source failures (Cloudflare, timeouts, dead sites) are normal in a fan-out: count them, don't toast.
                let list = match res { Ok(Ok(v)) => arr(&v["fetchSourceManga"]["mangas"]), _ => vec![] };
                let (n, k) = done.get();
                done.set((n + 1, k + list.len()));
                if !list.is_empty() {
                    on_result(&src, list);
                }
                let (n, k) = done.get();
                progress(n, total, k);
            }
        });
    }
}

/// Add/remove a manga from the library (Komikku: long-press anywhere). `done(in_library)` after the change.
/// Adding warns about a library entry with the same title from another source (Komikku duplicate check).
pub fn toggle_library(ctx: &Ctx, id: i64, in_library: bool, done: impl FnOnce(bool) + 'static) {
    let set = {
        let ctx = ctx.clone();
        move |done: Box<dyn FnOnce(bool)>| {
            let c2 = ctx.clone();
            ctx.run(move |c| c.gql("mutation($i:Int!,$v:Boolean!){updateManga(input:{id:$i,patch:{inLibrary:$v}}){clientMutationId}}", json!({"i": id, "v": !in_library})), move |_| {
                c2.toast(if in_library { "Removed from library" } else { "Added to library" });
                done(!in_library)
            });
        }
    };
    if in_library {
        return set(Box::new(done));
    }
    let c2 = ctx.clone();
    ctx.run(
        move |c| {
            let v = c.gql("query($i:Int!){manga(id:$i){title} mangas(condition:{inLibrary:true}){nodes{id title meta{key value} source{displayName}}}}", json!({"i": id}))?;
            let want = crate::s(&v["manga"]["title"]).trim().to_lowercase();
            Ok(crate::arr(&v["mangas"]["nodes"]).into_iter().find(|m| m["id"].as_i64() != Some(id) && (crate::s(&m["title"]).trim().to_lowercase() == want || crate::title_of(m).trim().to_lowercase() == want)))
        },
        move |dup| {
            let Some(dup) = dup else { return set(Box::new(done)) };
            let d = adw::AlertDialog::new(Some("Already in your library?"), Some(&format!("\"{}\" from {} has the same title.", crate::title_of(&dup), crate::s(&dup["source"]["displayName"]))));
            d.add_responses(&[("cancel", "Cancel"), ("open", "Show existing"), ("add", "Add anyway")]);
            d.set_response_appearance("add", adw::ResponseAppearance::Suggested);
            let done = std::cell::Cell::new(Some(Box::new(done) as Box<dyn FnOnce(bool)>));
            let c3 = c2.clone();
            d.connect_response(None, move |_, r| match r {
                "add" => {
                    if let Some(f) = done.take() {
                        set(f)
                    }
                }
                "open" => crate::details::open(&c3, dup["id"].as_i64().unwrap_or(0)),
                _ => {}
            });
            d.present(Some(&c2.window));
        },
    );
}

/// Cover card wired for browsing: click → `pick` (default: details), right-click/long-press → library toggle.
pub fn manga_card(ctx: &Ctx, m: &Value, src: &Value, pick: Option<Pick>) -> gtk::Widget {
    let id = m["id"].as_i64().unwrap_or(0);
    let in_lib = Rc::new(Cell::new(m["inLibrary"] == true));
    // "In library" as the tile's meta line (words, not a symbol badge).
    let w = crate::cover_card(ctx, &s(&m["title"]), &s(&m["thumbnailUrl"]), None, in_lib.get().then_some("In library"), None);
    let click = gtk::GestureClick::new();
    let (c, mm, sv) = (ctx.clone(), m.clone(), src.clone());
    click.connect_released(move |g, _, _, _| {
        g.set_state(gtk::EventSequenceState::Claimed);
        match &pick {
            Some(p) => p(&mm, &sv),
            None => details::open(&c, id),
        }
    });
    w.add_controller(click);
    let (c, il) = (ctx.clone(), in_lib.clone());
    context_menu(w.upcast_ref(), move || {
        let menu = gio::Menu::new();
        menu.append(Some(if il.get() { "Remove from library" } else { "Add to library" }), Some("card.toggle"));
        menu.append(Some("Open details"), Some("card.open"));
        let g = gio::SimpleActionGroup::new();
        let a = gio::SimpleAction::new("toggle", None);
        let (c2, il2) = (c.clone(), il.clone());
        a.connect_activate(move |_, _| { let il3 = il2.clone(); toggle_library(&c2, id, il2.get(), move |v| il3.set(v)) });
        g.add_action(&a);
        let a = gio::SimpleAction::new("open", None);
        let c2 = c.clone();
        a.connect_activate(move |_, _| details::open(&c2, id));
        g.add_action(&a);
        (menu, g, "card")
    });
    w.upcast()
}

/// One source's results: heading + horizontally scrolling covers.
pub fn strip(ctx: &Ctx, src: &Value, mangas: &[Value], pick: Option<Pick>) -> gtk::Box {
    let b = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).build();
    let head = gtk::Label::builder().label(format!("{} · {}", label(src), mangas.len())).xalign(0.0).build();
    head.add_css_class("heading");
    b.append(&head);
    let row = gtk::Box::builder().spacing(12).margin_bottom(6).build();
    for m in mangas {
        row.append(&manga_card(ctx, m, src, pick.clone()));
    }
    b.append(&gtk::ScrolledWindow::builder().child(&row).vscrollbar_policy(gtk::PolicyType::Never).build());
    b
}

/// Global search panel (entry + language + pinned toggle + per-source strips). Returns (widget, run(query)).
pub fn global(ctx: &Ctx, pick: Option<Pick>, initial: &str, lang_hint: Option<String>) -> (gtk::Widget, Rc<dyn Fn(&str)>) {
    let entry = gtk::SearchEntry::builder().placeholder_text("Search every source").text(initial).hexpand(true).build();
    let lang = gtk::DropDown::from_strings(&["All languages"]);
    let pinned_only = gtk::ToggleButton::builder().label("Pinned only").tooltip_text("Search only sources pinned in Browse").active(!pinned(ctx).is_empty()).build();
    let status = gtk::Label::builder().xalign(0.0).build();
    status.add_css_class("dim-label");
    let results = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(24).margin_top(8).margin_bottom(48).build();
    let bar = crate::wrap_bar(6);
    bar.set_margin_top(24);
    bar.append(&entry);
    bar.append(&lang);
    bar.append(&pinned_only);
    let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
    root.append(&bar);
    root.append(&status);
    let empty = adw::StatusPage::builder().icon_name("system-search-symbolic").title("Search every source").description("Results appear per source as they arrive. Pin sources in Browse to search only those.").vexpand(true).build();
    let stack = gtk::Stack::new();
    stack.add_named(&empty, Some("empty"));
    stack.add_named(&scrolled(&results), Some("results"));
    root.append(&stack);

    let all: Rc<RefCell<Vec<Value>>> = Rc::default();
    let langs: Rc<RefCell<Vec<String>>> = Rc::default();
    let token: Rc<Cell<u32>> = Rc::default();
    // A query asked for before the source list arrives runs once it has loaded.
    let loaded = Rc::new(Cell::new(false));
    let pending: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new((!initial.is_empty()).then(|| initial.to_string())));
    let run: Rc<dyn Fn(&str)> = {
        let (ctx, all, langs, lang, pinned_only, status, results, token, stack, entry, loaded, pending) = (ctx.clone(), all.clone(), langs.clone(), lang.clone(), pinned_only.clone(), status.clone(), results.clone(), token.clone(), stack.clone(), entry.clone(), loaded.clone(), pending.clone());
        Rc::new(move |q: &str| {
            if entry.text() != q {
                entry.set_text(q);
            }
            if !loaded.get() {
                *pending.borrow_mut() = Some(q.to_string());
                return status.set_label("Loading sources…");
            }
            while let Some(w) = results.first_child() {
                results.remove(&w);
            }
            token.set(token.get().wrapping_add(1));
            if q.trim().is_empty() {
                stack.set_visible_child_name("empty");
                return status.set_label("");
            }
            stack.set_visible_child_name("results");
            let l = (lang.selected() > 0).then(|| langs.borrow().get(lang.selected() as usize).cloned()).flatten();
            let pins = pinned(&ctx);
            let targets: Vec<Value> = all
                .borrow()
                .iter()
                .filter(|x| l.as_ref().is_none_or(|l| *l == s(&x["lang"])) && (!pinned_only.is_active() || pins.contains(&s(&x["id"]))))
                .cloned()
                .collect();
            if targets.is_empty() {
                return status.set_label("No sources match (check the language, or turn off Pinned only)");
            }
            let (ctx2, results2, pick, status2) = (ctx.clone(), results.clone(), pick.clone(), status.clone());
            fan_out(&ctx, targets, "SEARCH", Some(q.to_string()), token.clone(), move |src, list| results2.append(&strip(&ctx2, src, &list, pick.clone())), move |n, total, k| {
                status2.set_label(&if n < total { format!("Searching… {n}/{total} sources answered, {k} results") } else { format!("{k} results from {total} sources") });
            });
        })
    };
    let r = run.clone();
    entry.connect_activate(move |e| r(&e.text()));
    // Leaving the page (another tab, a result's details) stops the search: queued sources aren't asked.
    let (t2, st2) = (token.clone(), status.clone());
    root.connect_unmap(move |_| {
        t2.set(t2.get().wrapping_add(1));
        if st2.label().starts_with("Searching") {
            st2.set_label("Search stopped when you left the page. Press Enter to search again.");
        }
    });
    for w in [lang.upcast_ref::<glib::Object>(), pinned_only.upcast_ref()] {
        let (r, e) = (run.clone(), entry.clone());
        if let Some(dd) = w.downcast_ref::<gtk::DropDown>() {
            dd.connect_selected_notify(move |_| r(&e.text()));
        } else if let Some(t) = w.downcast_ref::<gtk::ToggleButton>() {
            t.connect_toggled(move |_| r(&e.text()));
        }
    }
    // Load sources once; then run the initial query if any.
    let (all2, langs2, lang2, r) = (all.clone(), langs.clone(), lang.clone(), run.clone());
    ctx.run(|c| sources(&c), move |list| {
        let mut ls: Vec<String> = list.iter().map(|x| s(&x["lang"])).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
        ls.insert(0, "All languages".into());
        lang2.set_model(Some(&gtk::StringList::new(&ls.iter().map(String::as_str).collect::<Vec<_>>())));
        if let Some(i) = lang_hint.and_then(|h| ls.iter().position(|l| *l == h)) {
            lang2.set_selected(i as u32);
        }
        *langs2.borrow_mut() = ls;
        *all2.borrow_mut() = list;
        loaded.set(true);
        let q = pending.borrow_mut().take();
        if let Some(q) = q {
            r(&q);
        }
    });
    let (b, st, r) = (bar.clone(), status.clone(), results.clone());
    (crate::narrow_bin(&root, 600.0, move |bp| crate::page_margins(bp, &[b.upcast_ref(), st.upcast_ref(), r.upcast_ref()])).upcast(), run)
}

/// Fill `dialog` with a global search where clicking a cover calls `pick`, and show it. The dialog has its own
/// navigation, so "Open details" opens inside it (with Back to the results) instead of unseen in the window behind.
pub fn present_picker(ctx: &Ctx, dialog: &adw::Dialog, pick: Pick, query: &str, lang: String) {
    let nav = adw::NavigationView::new();
    let inner = Ctx { nav: nav.clone(), ..ctx.clone() };
    let (w, _) = global(&inner, Some(pick), query, Some(lang));
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&adw::HeaderBar::new());
    tv.set_content(Some(&w));
    nav.push(&adw::NavigationPage::builder().title(dialog.title()).child(&tv).build());
    dialog.set_child(Some(&nav));
    // Pages clean up after themselves (reader: save, release fullscreen) when they leave the navigation.
    dialog.connect_closed(move |_| nav.replace(&[]));
    dialog.present(Some(&ctx.window));
}

/// Feed: latest updates from the sources the user added to the feed (Komikku "Feed" tab).
pub fn feed(ctx: &Ctx) -> (gtk::Widget, Rc<dyn Fn()>) {
    let results = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(24).margin_top(8).margin_bottom(48).build();
    let status = gtk::Label::builder().xalign(0.0).hexpand(true).build();
    status.add_css_class("dim-label");
    let edit = gtk::Button::with_label("Edit feed…");
    let refresh = gtk::Button::builder().icon_name("view-refresh-symbolic").tooltip_text("Refresh feed").build();
    // A plain row: a wrapping bar would keep a slot (and spacing) for the status label even while it's empty.
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    bar.set_margin_top(24);
    bar.append(&status);
    bar.append(&refresh);
    bar.append(&edit);
    let empty = adw::StatusPage::builder().icon_name("view-list-symbolic").title("Your feed is empty").description("Add sources to see their latest updates side by side.").vexpand(true).build();
    let add = gtk::Button::builder().label("Add sources…").halign(gtk::Align::Center).build();
    add.add_css_class("suggested-action");
    empty.set_child(Some(&add));
    let stack = gtk::Stack::new();
    stack.add_named(&empty, Some("empty"));
    stack.add_named(&scrolled(&results), Some("results"));
    let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
    root.append(&bar);
    root.append(&stack);
    let token: Rc<Cell<u32>> = Rc::default();
    let load: Rc<dyn Fn()> = {
        let (ctx, results, status, stack, token) = (ctx.clone(), results.clone(), status.clone(), stack.clone(), token.clone());
        Rc::new(move || {
            let ids: Vec<String> = serde_json::from_str(&ctx.pref("md.feed.sources", "[]")).unwrap_or_default();
            while let Some(w) = results.first_child() {
                results.remove(&w);
            }
            token.set(token.get().wrapping_add(1));
            if ids.is_empty() {
                stack.set_visible_child_name("empty");
                return status.set_label("");
            }
            stack.set_visible_child_name("results");
            let (ctx2, results2, status2, token2) = (ctx.clone(), results.clone(), status.clone(), token.clone());
            ctx.run(|c| sources(&c), move |list| {
                // Keep the user's order; LATEST where supported, else POPULAR.
                let targets: Vec<Value> = ids.iter().filter_map(|id| list.iter().find(|x| s(&x["id"]) == *id).cloned()).collect();
                let (latest, popular): (Vec<Value>, Vec<Value>) = targets.into_iter().partition(|x| x["supportsLatest"] != false);
                for (set, kind) in [(latest, "LATEST"), (popular, "POPULAR")] {
                    if set.is_empty() {
                        continue;
                    }
                    let (c3, r3, s3) = (ctx2.clone(), results2.clone(), status2.clone());
                    fan_out(&ctx2, set, kind, None, token2.clone(), move |src, l| r3.append(&strip(&c3, src, &l, None)), move |n, total, _| {
                        s3.set_label(&if n < total { format!("Loading… {n}/{total}") } else { String::new() });
                    });
                }
            });
        })
    };
    let edit_dialog = {
        let (ctx, load) = (ctx.clone(), load.clone());
        move || {
            let (ctx2, load) = (ctx.clone(), load.clone());
            ctx.run(|c| sources(&c), move |list| source_picker(&ctx2, "Feed sources", "md.feed.sources", &list, load.clone()))
        }
    };
    let e = edit_dialog.clone();
    edit.connect_clicked(move |_| e());
    add.connect_clicked(move |_| edit_dialog());
    let l = load.clone();
    refresh.connect_clicked(move |_| l());
    let (b, r) = (bar.clone(), results.clone());
    (crate::narrow_bin(&root, 600.0, move |bp| crate::page_margins(bp, &[b.upcast_ref(), r.upcast_ref()])).upcast(), load)
}

/// Checklist of sources saved as a JSON id list in pref `key` (feed sources, pinned sources).
pub fn source_picker(ctx: &Ctx, title: &str, key: &'static str, list: &[Value], done: Rc<dyn Fn()>) {
    let chosen: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(serde_json::from_str(&ctx.pref(key, "[]")).unwrap_or_default()));
    let filter = gtk::SearchEntry::builder().placeholder_text("Filter sources").build();
    let lb = crate::boxed_list();
    for src in list {
        let id = s(&src["id"]);
        let cb = gtk::CheckButton::builder().active(chosen.borrow().contains(&id)).valign(gtk::Align::Center).build();
        let r = adw::ActionRow::builder().title(s(&src["displayName"])).subtitle(s(&src["lang"])).use_markup(false).activatable_widget(&cb).build();
        r.add_prefix(&cb);
        let ch = chosen.clone();
        cb.connect_toggled(move |b| {
            let mut v = ch.borrow_mut();
            v.retain(|x| *x != id);
            if b.is_active() {
                v.push(id.clone());
            }
        });
        lb.append(&r);
    }
    let f2 = filter.clone();
    lb.set_filter_func(move |row| {
        let q = f2.text().to_lowercase();
        q.is_empty() || row.downcast_ref::<adw::ActionRow>().is_some_and(|r| format!("{} {}", r.title(), r.subtitle().unwrap_or_default()).to_lowercase().contains(&q))
    });
    let lb2 = lb.clone();
    filter.connect_search_changed(move |_| lb2.invalidate_filter());
    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).margin_start(12).margin_end(12).margin_bottom(12).build();
    body.append(&filter);
    body.append(&scrolled(&lb));
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&adw::HeaderBar::new());
    tv.set_content(Some(&body));
    let dialog = adw::Dialog::builder().title(title).content_width(480).content_height(640).child(&tv).build();
    let c = ctx.clone();
    dialog.connect_closed(move |_| {
        c.set_pref(key, &serde_json::to_string(&*chosen.borrow()).unwrap_or_default());
        done();
    });
    dialog.present(Some(&ctx.window));
}
