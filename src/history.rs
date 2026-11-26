//! Reading history (SPEC §14.1): backend chapters by lastReadAt, plus recently opened local files.
use crate::{Ctx, arr, boxed_list, column, details, library, row, s, scrolled};
use adw::prelude::*;
use gtk::glib;
use serde_json::json;
use std::rc::Rc;

pub fn page(ctx: &Ctx) -> (gtk::Widget, Rc<dyn Fn()>) {
    let list = boxed_list();
    let local_title = gtk::Label::builder().label("Local files").xalign(0.0).margin_top(12).build();
    local_title.add_css_class("heading");
    let local = boxed_list();
    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
    body.append(&list);
    body.append(&local_title);
    body.append(&local);
    let refresh: Rc<dyn Fn()> = {
        let (ctx, list, local, local_title) = (ctx.clone(), list.clone(), local.clone(), local_title.clone());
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
            let (list, c2) = (list.clone(), ctx.clone());
            ctx.run(
                |c| c.gql("{chapters(filter:{lastReadAt:{greaterThan:\"0\"}},order:[{by:LAST_READ_AT,byType:DESC}],first:100){nodes{id name lastPageRead pageCount isRead lastReadAt manga{id title}}}}", json!({})),
                move |v| {
                    list.remove_all();
                    let items = arr(&v["chapters"]["nodes"]);
                    if items.is_empty() {
                        list.append(&row("Nothing read yet", ""));
                    }
                    for ch in items {
                        let ts = s(&ch["lastReadAt"]).parse::<i64>().unwrap_or(0);
                        // Suwayomi stores lastReadAt in seconds.
                        let when = glib::DateTime::from_unix_local(ts).ok().and_then(|d| d.format("%Y-%m-%d %H:%M").ok()).map(|g| g.to_string()).unwrap_or_default();
                        let progress = if ch["isRead"] == true { "[OK] read".to_string() } else { crate::page_progress(&ch["lastPageRead"], &ch["pageCount"]) };
                        let r = row(&format!("{} — {}", s(&ch["manga"]["title"]), s(&ch["name"])), &format!("{when} · {progress}"));
                        r.set_activatable(true);
                        let (c, mid, cid) = (c2.clone(), ch["manga"]["id"].as_i64().unwrap_or(0), ch["id"].as_i64().unwrap_or(0));
                        r.connect_activated(move |_| details::read_chapter(&c, mid, cid));
                        let info = gtk::Button::builder().icon_name("go-next-symbolic").tooltip_text("Manga details").valign(gtk::Align::Center).build();
                        info.add_css_class("flat");
                        let c = c2.clone();
                        info.connect_clicked(move |_| details::open(&c, mid));
                        r.add_suffix(&info);
                        list.append(&r);
                    }
                },
            );
        })
    };
    (scrolled(&column(&body)).upcast(), refresh)
}
