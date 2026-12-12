//! Bulk source migration (Komikku Library → Source migration): choose target sources in priority order, auto-match
//! every series (exact title first, else the first result by priority), review/adjust/skip, then migrate or copy.
use crate::toast::Task;
use crate::details::{self, Transfer};
use crate::{Ctx, arr, boxed_list, row, s, scrolled, search};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// Lowercase alphanumerics only, for title matching across sources ("Blink: Master…" == "blink master…").
pub fn norm(t: &str) -> String {
    t.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Best match for `title` given per-source results in priority order.
pub fn best(title: &str, by_source: &[(Value, Vec<Value>)]) -> Option<(Value, Value)> {
    let n = norm(title);
    by_source
        .iter()
        .find_map(|(src, ms)| ms.iter().find(|m| norm(&s(&m["title"])) == n).map(|m| (m.clone(), src.clone())))
        .or_else(|| by_source.iter().find_map(|(src, ms)| ms.first().map(|m| (m.clone(), src.clone()))))
}

struct Entry {
    old: Value, // {id title source{id displayName lang}}
    target: RefCell<Option<(Value, Value)>>, // (manga, source)
    row: adw::ActionRow,
    skip: gtk::CheckButton,
}

/// Start a bulk migration for these library series (each: {id title thumbnailUrl source{id displayName lang}}).
pub fn start(ctx: &Ctx, mangas: Vec<Value>, done: Rc<dyn Fn()>) {
    if mangas.is_empty() {
        return ctx.toast("Nothing selected to migrate");
    }
    let ctx2 = ctx.clone();
    ctx.run(|c| search::sources(&c), move |sources| choose_targets(&ctx2, mangas, sources, done));
}

/// Step 1: target sources, in priority order (order of checking). Defaults to pinned sources.
fn choose_targets(ctx: &Ctx, mangas: Vec<Value>, sources: Vec<Value>, done: Rc<dyn Fn()>) {
    // Default: last migration's targets, else pinned sources; never the source being migrated away from.
    let from: Vec<String> = mangas.iter().map(|m| s(&m["source"]["id"])).collect();
    let last: Vec<String> = serde_json::from_str(&ctx.pref("md.migrate.targets", "[]")).unwrap_or_default();
    let base = if last.is_empty() { search::pinned(ctx) } else { last };
    let order: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(base.into_iter().filter(|p| !from.contains(p)).collect()));
    let lang_default = mangas.first().map(|m| s(&m["source"]["lang"])).unwrap_or_default();
    let filter = gtk::SearchEntry::builder().placeholder_text("Filter sources").hexpand(true).build();
    let same_lang = gtk::ToggleButton::builder().label(format!("Only [{lang_default}]")).active(true).build();
    let top = gtk::Box::builder().spacing(6).build();
    top.append(&filter);
    top.append(&same_lang);
    let lb = boxed_list();
    let marks: Rc<RefCell<Vec<(String, gtk::Label)>>> = Rc::default();
    let renumber = {
        let (order, marks) = (order.clone(), marks.clone());
        Rc::new(move || {
            for (id, l) in marks.borrow().iter() {
                l.set_label(&order.borrow().iter().position(|x| x == id).map_or(String::new(), |i| format!("#{}", i + 1)));
            }
        })
    };
    for src in &sources {
        let id = s(&src["id"]);
        let cb = gtk::CheckButton::builder().active(order.borrow().contains(&id)).valign(gtk::Align::Center).build();
        let r = adw::ActionRow::builder().title(search::label(src)).subtitle(s(&src["lang"])).use_markup(false).activatable_widget(&cb).build();
        r.add_prefix(&cb);
        let rank = gtk::Label::new(None);
        rank.add_css_class("mono");
        r.add_suffix(&rank);
        marks.borrow_mut().push((id.clone(), rank));
        let (o, rn) = (order.clone(), renumber.clone());
        cb.connect_toggled(move |b| {
            o.borrow_mut().retain(|x| *x != id);
            if b.is_active() {
                o.borrow_mut().push(id.clone());
            }
            rn();
        });
        lb.append(&r);
    }
    renumber();
    let (f2, sl2, ld) = (filter.clone(), same_lang.clone(), lang_default.clone());
    lb.set_filter_func(move |row| {
        let q = f2.text().to_lowercase();
        let Some(r) = row.downcast_ref::<adw::ActionRow>() else { return true };
        (!sl2.is_active() || r.subtitle().unwrap_or_default() == ld) && (q.is_empty() || r.title().to_lowercase().contains(&q))
    });
    let lb2 = lb.clone();
    filter.connect_search_changed(move |_| lb2.invalidate_filter());
    let lb2 = lb.clone();
    same_lang.connect_toggled(move |_| lb2.invalidate_filter());
    let hint = gtk::Label::builder().label("Check the sources to search, in priority order: each series takes an exact title match from the highest source that has one, else the first result.").wrap(true).xalign(0.0).build();
    hint.add_css_class("dim-label");
    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).margin_start(12).margin_end(12).margin_bottom(12).build();
    body.append(&hint);
    body.append(&top);
    body.append(&scrolled(&lb));
    let next = gtk::Button::with_label("Find matches");
    next.add_css_class("suggested-action");
    let header = adw::HeaderBar::new();
    header.pack_end(&next);
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&header);
    tv.set_content(Some(&body));
    let dialog = adw::Dialog::builder().title(format!("Migrate {} series", mangas.len())).content_width(560).content_height(720).child(&tv).build();
    let (c, d) = (ctx.clone(), dialog.clone());
    next.connect_clicked(move |_| {
        let ids = order.borrow().clone();
        if ids.is_empty() {
            return c.toast("Check at least one target source");
        }
        let targets: Vec<Value> = ids.iter().filter_map(|id| sources.iter().find(|x| s(&x["id"]) == *id).cloned()).collect();
        c.set_pref("md.migrate.targets", &serde_json::to_string(&ids).unwrap_or_default());
        d.close();
        review(&c, mangas.clone(), targets, done.clone());
    });
    dialog.present(Some(&ctx.window));
}

/// Step 2: search, auto-match, review, run.
fn review(ctx: &Ctx, mangas: Vec<Value>, targets: Vec<Value>, done: Rc<dyn Fn()>) {
    let lb = boxed_list();
    let entries: Rc<Vec<Rc<Entry>>> = Rc::new(
        mangas
            .into_iter()
            .map(|old| {
                let r = row(&s(&old["title"]), "Searching…");
                let pic = crate::thumb(ctx, &s(&old["thumbnailUrl"]), 42, 60, gtk::ContentFit::Cover);
                r.add_prefix(&pic);
                let skip = gtk::CheckButton::builder().label("Skip").valign(gtk::Align::Center).build();
                let change = gtk::Button::builder().label("Change…").valign(gtk::Align::Center).build();
                r.add_suffix(&change);
                r.add_suffix(&skip);
                lb.append(&r);
                let e = Rc::new(Entry { old, target: RefCell::new(None), row: r, skip });
                let (c, e2) = (ctx.clone(), e.clone());
                change.connect_clicked(move |_| pick_manually(&c, e2.clone()));
                e
            })
            .collect(),
    );
    let status = gtk::Label::builder().xalign(0.0).hexpand(true).build();
    status.add_css_class("dim-label");
    let opts = gtk::Box::builder().spacing(12).build();
    let check = |l: &str| {
        let c = gtk::CheckButton::builder().label(l).active(true).build();
        opts.append(&c);
        c
    };
    let (ch, cat, tr, set) = (check("Chapters"), check("Categories"), check("Tracking"), check("Settings"));
    let copy = gtk::Button::with_label("Copy");
    copy.set_tooltip_text(Some("Add the matches to the library and keep the old entries"));
    let go = gtk::Button::with_label("Migrate");
    go.add_css_class("suggested-action");
    go.set_tooltip_text(Some("Move to the matches; old entries leave the library"));
    for b in [&copy, &go] {
        b.set_sensitive(false);
    }
    let foot = gtk::ActionBar::new();
    foot.pack_start(&opts);
    foot.pack_end(&go);
    foot.pack_end(&copy);
    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).margin_start(12).margin_end(12).margin_bottom(12).build();
    body.append(&status);
    body.append(&scrolled(&lb));
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&adw::HeaderBar::new());
    tv.set_content(Some(&body));
    tv.add_bottom_bar(&foot);
    let dialog = adw::Dialog::builder().title("Review matches").content_width(820).content_height(760).child(&tv).build();
    // Search one series at a time (each fans out over the targets) so big migrations don't flood the sources.
    let idx = Rc::new(Cell::new(0usize));
    let token: Rc<Cell<u32>> = Rc::default();
    let step: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::default();
    let f: Rc<dyn Fn()> = {
        let (ctx, entries, targets, status, idx, token, step, copy, go) = (ctx.clone(), entries.clone(), targets.clone(), status.clone(), idx.clone(), token.clone(), step.clone(), copy.clone(), go.clone());
        Rc::new(move || {
            let i = idx.get();
            let Some(e) = entries.get(i).cloned() else {
                let found = entries.iter().filter(|e| e.target.borrow().is_some()).count();
                status.set_label(&format!("Matched {found} of {} · review, Change… or Skip, then Migrate", entries.len()));
                copy.set_sensitive(true);
                go.set_sensitive(true);
                return;
            };
            status.set_label(&format!("Searching {}/{}: {}", i + 1, entries.len(), s(&e.old["title"])));
            let results: Rc<RefCell<Vec<(Value, Vec<Value>)>>> = Rc::default();
            let (r2, e2, idx2, step2, results2) = (results.clone(), e.clone(), idx.clone(), step.clone(), results.clone());
            let order: Vec<String> = targets.iter().map(|t| s(&t["id"])).collect();
            search::fan_out(&ctx, targets.clone(), "SEARCH", Some(s(&e.old["title"])), token.clone(), move |src, list| r2.borrow_mut().push((src.clone(), list)), move |n, total, _| {
                if n < total {
                    return;
                }
                let mut by = results2.borrow().clone();
                by.sort_by_key(|(src, _)| order.iter().position(|o| *o == s(&src["id"])).unwrap_or(usize::MAX));
                set_target(&e2, best(&s(&e2.old["title"]), &by));
                idx2.set(idx2.get() + 1);
                if let Some(next) = step2.borrow().clone() {
                    glib::idle_add_local_once(move || next());
                }
            });
            let _ = results;
        })
    };
    *step.borrow_mut() = Some(f.clone());
    f();
    let run = {
        let (ctx, entries, dialog, done) = (ctx.clone(), entries.clone(), dialog.clone(), done.clone());
        move |keep_old: bool| {
            let t = Transfer { chapters: ch.is_active(), categories: cat.is_active(), tracking: tr.is_active(), settings: set.is_active() };
            let jobs: Vec<(i64, i64)> = entries
                .iter()
                .filter(|e| !e.skip.is_active())
                .filter_map(|e| e.target.borrow().as_ref().map(|(m, _)| (e.old["id"].as_i64().unwrap_or(0), m["id"].as_i64().unwrap_or(0))))
                .filter(|(a, b)| a != b)
                .collect();
            if jobs.is_empty() {
                return ctx.toast("Nothing to migrate");
            }
            let n = jobs.len();
            let (done, verb) = (done.clone(), if keep_old { "Copied" } else { "Migrated" });
            // Out of the way: the toast follows it from here. Retry goes on with the ones that failed.
            dialog.close();
            let jobs = std::sync::Mutex::new(jobs);
            ctx.task(
                Task { title: format!("{} {n} series", if keep_old { "Copying" } else { "Migrating" }), body: String::new(), counted: ("Moving", "series") },
                move |c, report| {
                    let mut jobs = jobs.lock().unwrap_or_else(|e| e.into_inner());
                    let (total, mut i) = (jobs.len(), 0);
                    let mut last = String::new();
                    jobs.retain(|(old, new)| {
                        report(i, total);
                        i += 1;
                        details::migrate_entry(c, *old, *new, t, keep_old).map_err(|e| last = e.to_string()).is_err()
                    });
                    if jobs.is_empty() { Ok(()) } else { Err(format!("{} of {n} failed: {last}", jobs.len()).into()) }
                },
                move |r| {
                    done();
                    match r {
                        Ok(()) => (format!("{verb} {n} series"), String::new()),
                        Err(e) => ("Some series didn't move".into(), e),
                    }
                },
                None,
            );
        }
    };
    let run = Rc::new(run);
    let r = run.clone();
    copy.connect_clicked(move |_| r(true));
    go.connect_clicked(move |_| run(false));
    let tk = token.clone();
    dialog.connect_closed(move |_| tk.set(tk.get().wrapping_add(1))); // stop pending searches
    dialog.present(Some(&ctx.window));
}

fn set_target(e: &Entry, t: Option<(Value, Value)>) {
    match &t {
        Some((m, src)) => {
            let exact = norm(&s(&m["title"])) == norm(&s(&e.old["title"]));
            e.row.set_subtitle(&format!("{} → {} · {}{}", s(&e.old["source"]["displayName"]), s(&m["title"]), search::label(src), if exact { "" } else { " · not an exact title match" }));
            e.skip.set_active(false);
        }
        None => {
            e.row.set_subtitle("No match found · use Change… to search manually");
            e.skip.set_active(true);
        }
    }
    *e.target.borrow_mut() = t;
}

/// Komikku "Search manually": global search for this series, pick the target.
fn pick_manually(ctx: &Ctx, e: Rc<Entry>) {
    let dialog = adw::Dialog::builder().title(format!("Match for “{}”", s(&e.old["title"]))).content_width(900).content_height(720).build();
    let (d2, e2) = (dialog.clone(), e.clone());
    let pick: search::Pick = Rc::new(move |m: &Value, src: &Value| {
        set_target(&e2, Some((m.clone(), src.clone())));
        d2.close();
    });
    let (w, _) = search::global(ctx, Some(pick), &s(&e.old["title"]), Some(s(&e.old["source"]["lang"])));
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&adw::HeaderBar::new());
    tv.set_content(Some(&w));
    dialog.set_child(Some(&tv));
    dialog.present(Some(&ctx.window));
}

/// Library "Source migration…": pick a source with library series, migrate all of them.
pub fn by_source(ctx: &Ctx, done: Rc<dyn Fn()>) {
    let c2 = ctx.clone();
    ctx.run(|c| c.gql("{mangas(condition:{inLibrary:true}){nodes{id title thumbnailUrl source{id displayName lang}}}}", json!({})), move |v| {
        let all = arr(&v["mangas"]["nodes"]);
        let mut by: Vec<(Value, Vec<Value>)> = vec![];
        for m in all {
            match by.iter_mut().find(|(s2, _)| s2["id"] == m["source"]["id"]) {
                Some((_, l)) => l.push(m),
                None => by.push((m["source"].clone(), vec![m])),
            }
        }
        by.sort_by_key(|(src, _)| s(&src["displayName"]).to_lowercase());
        let lb = boxed_list();
        let dialog = adw::Dialog::builder().title("Source migration").content_width(520).content_height(640).build();
        for (src, list) in by {
            let r = row(&search::label(&src), &format!("{} series", list.len()));
            r.set_activatable(true);
            r.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
            let (c, d, done) = (c2.clone(), dialog.clone(), done.clone());
            r.connect_activated(move |_| {
                d.close();
                start(&c, list.clone(), done.clone());
            });
            lb.append(&r);
        }
        let hint = gtk::Label::builder().label("Pick the source to move away from. All its library series are matched on the sources you choose next.").wrap(true).xalign(0.0).build();
        hint.add_css_class("dim-label");
        let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).margin_start(12).margin_end(12).margin_bottom(12).build();
        body.append(&hint);
        body.append(&scrolled(&lb));
        let tv = adw::ToolbarView::new();
        tv.add_top_bar(&adw::HeaderBar::new());
        tv.set_content(Some(&body));
        dialog.set_child(Some(&tv));
        dialog.present(Some(&c2.window));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_prefers_exact_title_by_priority() {
        let src = |id: &str| json!({"id": id});
        let m = |t: &str| json!({"title": t});
        let by = vec![(src("a"), vec![m("Blink Something Else")]), (src("b"), vec![m("Other"), m("Blink: Master of the Magic Academy")])];
        let (hit, from) = best("Blink Master of the Magic Academy", &by).unwrap();
        assert_eq!((s(&hit["title"]), s(&from["id"])), ("Blink: Master of the Magic Academy".into(), "b".into()));
        let (hit, _) = best("Nothing like it", &by).unwrap();
        assert_eq!(s(&hit["title"]), "Blink Something Else", "falls back to the first result by priority");
        assert!(best("x", &[]).is_none());
    }
}
