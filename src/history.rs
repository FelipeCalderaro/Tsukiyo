//! Reading history (SPEC §14.1): backend chapters by lastReadAt, plus recently opened local files.
use crate::{Ctx, arr, boxed_list, column, details, library, row, s, scrolled};
use adw::prelude::*;
use gtk::glib;
use serde_json::json;
use std::rc::Rc;

/// Suwayomi can't reset lastReadAt, so "remove from history" hides reads up to a timestamp:
/// per series in manga meta, everything in a global pref (Komikku: remove / clear history).
const CLEARED: &str = "md.history.cleared";

pub fn page(ctx: &Ctx) -> (gtk::Widget, Rc<dyn Fn()>) {
    let search = gtk::SearchEntry::builder().placeholder_text("Search history").hexpand(true).build();
    let clear = gtk::Button::builder().label("Clear history").build();
    clear.add_css_class("destructive-action");
    let bar = crate::wrap_bar(6);
    bar.append(&search);
    bar.append(&clear);
    let list = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).build();
    let local_title = gtk::Label::builder().label("Local files").xalign(0.0).margin_top(12).build();
    local_title.add_css_class("eyebrow");
    let local = boxed_list();
    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
    body.append(&bar);
    body.append(&list);
    body.append(&local_title);
    body.append(&local);
    let self_ref: Rc<std::cell::RefCell<Option<Rc<dyn Fn()>>>> = Rc::default();
    let refresh: Rc<dyn Fn()> = {
        let (ctx, list, local, local_title, search, self_ref) = (ctx.clone(), list.clone(), local.clone(), local_title.clone(), search.clone(), self_ref.clone());
        Rc::new(move || {
            local.remove_all();
            let files: Vec<String> = serde_json::from_str(&ctx.pref("md.recent_files", "[]")).unwrap_or_default();
            local_title.set_visible(!files.is_empty());
            for f in files {
                let p = std::path::PathBuf::from(&f);
                let r = row(&p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), &f);
                r.set_activatable(p.exists());
                let c = ctx.clone();
                r.connect_activated(move |_| library::open_local(&c, p.clone()));
                local.append(&r);
            }
            let (list, c2, q, again) = (list.clone(), ctx.clone(), search.text().to_lowercase(), self_ref.borrow().clone());
            let cleared_all = ctx.pref(CLEARED, "0").parse::<i64>().unwrap_or(0);
            ctx.run(
                |c| c.gql("{chapters(filter:{lastReadAt:{greaterThan:\"0\"}},order:[{by:LAST_READ_AT,byType:DESC}],first:500){nodes{id name lastPageRead pageCount isRead lastReadAt manga{id title thumbnailUrl meta{key value}}}}}", json!({})),
                move |v| {
                    while let Some(w) = list.first_child() {
                        list.remove(&w);
                    }
                    let mut seen = std::collections::HashSet::new();
                    let mut day = String::new();
                    let mut group = boxed_list();
                    for ch in arr(&v["chapters"]["nodes"]) {
                        let ts = s(&ch["lastReadAt"]).parse::<i64>().unwrap_or(0);
                        let mid = ch["manga"]["id"].as_i64().unwrap_or(0);
                        let cleared = arr(&ch["manga"]["meta"]).iter().find(|m| m["key"] == CLEARED).and_then(|m| s(&m["value"]).parse::<i64>().ok()).unwrap_or(0);
                        // One entry per series (its latest read chapter), like Komikku.
                        if ts <= cleared.max(cleared_all) || !seen.insert(mid) {
                            continue;
                        }
                        let title = crate::title_of(&ch["manga"]);
                        if !q.is_empty() && !format!("{title} {}", s(&ch["name"])).to_lowercase().contains(&q) {
                            continue;
                        }
                        // Suwayomi stores lastReadAt in seconds.
                        let dt = glib::DateTime::from_unix_local(ts).ok();
                        let fmt = |f: &str| dt.as_ref().and_then(|d| d.format(f).ok()).map(|g| g.to_string()).unwrap_or_default();
                        if fmt("%Y-%m-%d") != day {
                            day = fmt("%Y-%m-%d");
                            let h = gtk::Label::builder().label(fmt("%A, %e %B %Y")).xalign(0.0).margin_top(6).build();
                            h.add_css_class("eyebrow");
                            list.append(&h);
                            group = boxed_list();
                            list.append(&group);
                        }
                        let progress = if ch["isRead"] == true { "Read".to_string() } else { crate::page_progress(&ch["lastPageRead"], &ch["pageCount"]) };
                        let r = row(&format!("{title} · {}", s(&ch["name"])), &format!("{} · {progress}", fmt("%H:%M")));
                        let pic = crate::thumb(&c2, &s(&ch["manga"]["thumbnailUrl"]), 32, 48, gtk::ContentFit::Cover);
                        pic.add_css_class("cover");
                        pic.set_overflow(gtk::Overflow::Hidden);
                        pic.set_valign(gtk::Align::Center);
                        r.add_prefix(&pic);
                        r.set_activatable(true);
                        let (c, cid) = (c2.clone(), ch["id"].as_i64().unwrap_or(0));
                        r.connect_activated(move |_| details::read_chapter(&c, mid, cid));
                        let rm = gtk::Button::builder().icon_name("user-trash-symbolic").tooltip_text("Remove from history").valign(gtk::Align::Center).build();
                        rm.add_css_class("flat");
                        let (c, again) = (c2.clone(), again.clone());
                        rm.connect_clicked(move |_| {
                            let again = again.clone();
                            c.run(move |cl| cl.gql("mutation($m:Int!,$v:String!){setMangaMeta(input:{meta:{mangaId:$m,key:\"md.history.cleared\",value:$v}}){clientMutationId}}", json!({"m": mid, "v": ts.to_string()})), move |_| { if let Some(f) = &again { f() } });
                        });
                        r.add_suffix(&rm);
                        let info = gtk::Button::builder().icon_name("go-next-symbolic").tooltip_text("Manga details").valign(gtk::Align::Center).build();
                        info.add_css_class("flat");
                        let c = c2.clone();
                        info.connect_clicked(move |_| details::open(&c, mid));
                        r.add_suffix(&info);
                        group.append(&r);
                    }
                    if list.first_child().is_none() {
                        list.append(&row("Nothing read yet", ""));
                    }
                },
            );
        })
    };
    *self_ref.borrow_mut() = Some(refresh.clone());
    let r = refresh.clone();
    search.connect_search_changed(move |_| r());
    let (c, r) = (ctx.clone(), refresh.clone());
    clear.connect_clicked(move |_| {
        let d = adw::AlertDialog::new(Some("Clear history?"), Some("Read progress is kept; entries just leave this list."));
        d.add_responses(&[("cancel", "Cancel"), ("clear", "Clear")]);
        d.set_response_appearance("clear", adw::ResponseAppearance::Destructive);
        let (c2, r) = (c.clone(), r.clone());
        d.connect_response(Some("clear"), move |_, _| {
            c2.set_pref(CLEARED, &glib::real_time().div_euclid(1_000_000).to_string());
            c2.set_pref("md.recent_files", "[]");
            r()
        });
        d.present(Some(&c.window));
    });
    (scrolled(&column(&body)).upcast(), refresh)
}
