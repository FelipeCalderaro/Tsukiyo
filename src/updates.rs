//! Updates (Komikku Updates tab): new chapters in library series, grouped by day then by series (J2K-style grouping),
//! with a library-update progress banner and an alert for the series that failed (retry, or migrate them).
use crate::toast::Task;
use crate::{Ctx, alert, arr, boxed_list, column, details, row, s};
use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::{Value, json};
use std::cell::Cell;
use std::rc::Rc;

const Q: &str = "{chapters(filter:{inLibrary:{equalTo:true},fetchedAt:{greaterThan:\"0\"}},order:[{by:FETCHED_AT,byType:DESC},{by:SOURCE_ORDER,byType:DESC}],first:400){nodes{
  id name scanlator fetchedAt isRead isDownloaded isBookmarked lastPageRead pageCount manga{id title thumbnailUrl inLibraryAt}}}}";
const STATUS: &str = "{lastUpdateTimestamp{timestamp} libraryUpdateStatus{jobsInfo{isRunning totalJobs finishedJobs skippedMangasCount} mangaUpdates{status manga{id title}}}}";

fn day_label(ts: i64) -> String {
    let Ok(d) = glib::DateTime::from_unix_local(ts) else { return String::new() };
    let now = glib::DateTime::now_local().unwrap();
    let days = (now.ymd().0 - d.ymd().0) * 366 + now.day_of_year() - d.day_of_year();
    match days {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        2..=6 => format!("{} days ago", days),
        _ => d.format("%Y-%m-%d").map(|g| g.to_string()).unwrap_or_default(),
    }
}

/// Group consecutive chapters by (day, series), keeping order. Chapters fetched when the series was added aren't updates.
fn groups(chapters: Vec<Value>) -> Vec<(String, Vec<Vec<Value>>)> {
    let mut out: Vec<(String, Vec<Vec<Value>>)> = vec![];
    for c in chapters {
        let ts = s(&c["fetchedAt"]).parse::<i64>().unwrap_or(0);
        let added = s(&c["manga"]["inLibraryAt"]).parse::<i64>().unwrap_or(0);
        if ts <= added + 60 {
            continue;
        }
        let day = day_label(ts);
        if out.last().is_none_or(|(d, _)| *d != day) {
            out.push((day, vec![]));
        }
        let series = &mut out.last_mut().unwrap().1;
        match series.iter_mut().find(|g| g[0]["manga"]["id"] == c["manga"]["id"]) {
            Some(g) => g.push(c),
            None => series.push(vec![c]),
        }
    }
    out
}

/// `on_count` receives the number of unread updated chapters (the Updates tab's badge) after every refresh.
pub fn page(ctx: &Ctx, on_count: Rc<dyn Fn(u32)>) -> (gtk::Widget, Rc<dyn Fn()>) {
    let update = gtk::Button::builder().label("Update library").tooltip_text("Check every library series for new chapters (Settings → Library sets which are skipped)").build();
    update.add_css_class("suggested-action");
    let progress = gtk::ProgressBar::builder().hexpand(true).valign(gtk::Align::Center).visible(false).build();
    let status = gtk::Label::builder().xalign(0.0).hexpand(true).build();
    status.add_css_class("dim-label");
    let bar = crate::wrap_bar(12);
    bar.append(&status);
    bar.append(&progress);
    let upcoming = gtk::Button::builder().label("To be updated").tooltip_text("Entries the next library update will check").build();
    let c = ctx.clone();
    upcoming.connect_clicked(move |_| to_be_updated(&c));
    bar.append(&upcoming);
    bar.append(&update);
    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
    let list_box = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
    body.append(&bar);
    body.append(&list_box);
    let empty = adw::StatusPage::builder().icon_name("view-refresh-symbolic").title("No updates yet").description("New chapters of series in your library show up here after a library update.").build();
    list_box.append(&empty);

    let refresh: Rc<dyn Fn()> = {
        let (ctx, list_box, empty) = (ctx.clone(), list_box.clone(), empty.clone());
        Rc::new(move || {
            let (list_box, c2, empty, on_count) = (list_box.clone(), ctx.clone(), empty.clone(), on_count.clone());
            ctx.run(|c| c.gql(Q, json!({})), move |v| {
                while let Some(w) = list_box.first_child() {
                    list_box.remove(&w);
                }
                let gs = groups(arr(&v["chapters"]["nodes"]));
                on_count(gs.iter().flat_map(|(_, series)| series.iter().flatten()).filter(|c| c["isRead"] != true).count() as u32);
                if gs.is_empty() {
                    list_box.append(&empty);
                }
                for (day, series) in gs {
                    let h = gtk::Label::builder().label(&day).xalign(0.0).build();
                    h.add_css_class("eyebrow");
                    list_box.append(&h);
                    let lb = boxed_list();
                    for chs in series {
                        lb.append(&series_row(&c2, &chs));
                    }
                    list_box.append(&lb);
                }
            });
        })
    };

    let errors = alert::UpdateAlert::new(ctx, refresh.clone());
    body.insert_child_after(&errors.root, Some(&bar));
    #[cfg(debug_assertions)]
    if std::env::var("MD_DIALOG").as_deref() == Ok("alert") {
        // Dev only: made-up failures. Ids that don't exist, so Retry fails without fetching anything.
        let f = ["Blink Master of the Magic Academy", "A Series Whose Source Went Away"].iter().enumerate().map(|(i, t)| json!({"manga": {"id": -1 - i as i64, "title": t}})).collect::<Vec<_>>();
        errors.show("demo", &f.iter().collect::<Vec<_>>(), 80);
    }

    // Poll libraryUpdateStatus while an update runs: progress banner, then errors + refreshed list.
    let polling = Rc::new(Cell::new(false));
    let poll: Rc<dyn Fn()> = {
        let (ctx, progress, status, update, errors, refresh, polling) = (ctx.clone(), progress.clone(), status.clone(), update.clone(), errors.clone(), refresh.clone(), polling.clone());
        Rc::new(move || {
            if polling.replace(true) {
                return;
            }
            let (ctx2, progress, status, update, errors, refresh, polling) = (ctx.clone(), progress.clone(), status.clone(), update.clone(), errors.clone(), refresh.clone(), polling.clone());
            glib::timeout_add_local(std::time::Duration::from_millis(1000), move || {
                let (progress, status, update, errors, refresh, p2) = (progress.clone(), status.clone(), update.clone(), errors.clone(), refresh.clone(), polling.clone());
                ctx2.run(|c| c.gql(STATUS, json!({})), move |v| {
                    let j = &v["libraryUpdateStatus"]["jobsInfo"];
                    let (total, done) = (j["totalJobs"].as_f64().unwrap_or(0.0), j["finishedJobs"].as_f64().unwrap_or(0.0));
                    let running = j["isRunning"] == true;
                    progress.set_visible(running);
                    update.set_sensitive(!running);
                    if running {
                        progress.set_fraction(if total > 0.0 { done / total } else { 0.0 });
                        status.set_label(&format!("Updating library… {done}/{total}"));
                        return;
                    }
                    p2.set(false);
                    let failed = alert::failed(&v);
                    let skipped = j["skippedMangasCount"].as_i64().unwrap_or(0);
                    status.set_label(&if total > 0.0 { format!("Last update: {done}/{total} checked · {} failed · {skipped} skipped", failed.len()) } else { String::new() });
                    if cfg!(not(debug_assertions)) || std::env::var("MD_DIALOG").as_deref() != Ok("alert") {
                        errors.show(&s(&v["lastUpdateTimestamp"]["timestamp"]), &failed.iter().collect::<Vec<_>>(), total as i64);
                    }
                    refresh();
                });
                if polling.get() { glib::ControlFlow::Continue } else { glib::ControlFlow::Break }
            });
        })
    };
    let (c, p) = (ctx.clone(), poll.clone());
    update.connect_clicked(move |b| {
        b.set_sensitive(false);
        let p = p.clone();
        c.run(|cl| cl.gql("mutation{updateLibrary(input:{}){clientMutationId}}", json!({})), move |_| {
            crate::library_update_started();
            p()
        });
    });
    let (r, p) = (refresh.clone(), poll.clone());
    let on_show: Rc<dyn Fn()> = Rc::new(move || {
        r();
        p(); // picks up an update already running (scheduled or started from Library)
    });
    (column(&body).upcast(), on_show)
}

/// Start a library (or category) update and follow it in a promise toast.
pub fn check_library(ctx: &Ctx, title: &str, mutation: &'static str, vars: Value, done: impl Fn() + 'static) {
    crate::library_update_started();
    ctx.task(
        Task { title: title.into(), body: "Starting…".into(), counted: ("Checking", "series") },
        move |c, report| {
            c.gql(mutation, vars.clone())?;
            let mut seen = false;
            for i in 0.. {
                std::thread::sleep(std::time::Duration::from_secs(1));
                let v = c.gql(STATUS, json!({}))?;
                let j = &v["libraryUpdateStatus"]["jobsInfo"];
                if j["isRunning"] == true {
                    seen = true;
                    report(j["finishedJobs"].as_u64().unwrap_or(0) as usize, j["totalJobs"].as_u64().unwrap_or(0) as usize);
                } else if seen || i >= 4 {
                    // Never seen running: it had nothing to do, or finished between two polls.
                    return Ok(v);
                }
            }
            unreachable!()
        },
        move |r| match r {
            Ok(v) => {
                done();
                let (n, failed) = (v["libraryUpdateStatus"]["jobsInfo"]["finishedJobs"].as_i64().unwrap_or(0), alert::failed(&v).len());
                ("Library checked".into(), if failed > 0 { format!("{n} series, {failed} failed: see Updates") } else { format!("{n} series") })
            }
            Err(e) => ("Library update failed".into(), e),
        },
        None,
    );
}

/// One series with its new chapters: expander with cover; chapters inside open the reader.
fn series_row(ctx: &Ctx, chs: &[Value]) -> gtk::Widget {
    let m = &chs[0]["manga"];
    let mid = m["id"].as_i64().unwrap_or(0);
    let unread = chs.iter().filter(|c| c["isRead"] != true).count();
    let names: Vec<String> = chs.iter().take(3).map(|c| s(&c["name"])).collect();
    let more = if chs.len() > 3 { format!(" +{}", chs.len() - 3) } else { String::new() };
    let pic = crate::thumb(ctx, &s(&m["thumbnailUrl"]), 42, 60, gtk::ContentFit::Cover);
    let sub = format!("{} new · {unread} unread · {}{more}", chs.len(), names.join(", "));
    let r: gtk::Widget = if chs.len() == 1 {
        let r = row(&s(&m["title"]), &sub);
        r.add_prefix(&pic);
        chapter_suffixes(ctx, &r, &chs[0]);
        r.set_activatable(true);
        let (c, cid) = (ctx.clone(), chs[0]["id"].as_i64().unwrap_or(0));
        r.connect_activated(move |_| details::read_chapter(&c, mid, cid));
        r.upcast()
    } else {
        let exp = adw::ExpanderRow::builder().title(s(&m["title"])).subtitle(&sub).use_markup(false).build();
        exp.add_prefix(&pic);
        let info = gtk::Button::builder().icon_name("go-next-symbolic").tooltip_text("Series details").valign(gtk::Align::Center).build();
        info.add_css_class("flat");
        let c = ctx.clone();
        info.connect_clicked(move |_| details::open(&c, mid));
        exp.add_suffix(&info);
        for ch in chs {
            let mut sub = vec![];
            if !s(&ch["scanlator"]).is_empty() {
                sub.push(s(&ch["scanlator"]));
            }
            if ch["isRead"] != true && ch["lastPageRead"].as_i64().unwrap_or(0) > 0 {
                sub.push(crate::page_progress(&ch["lastPageRead"], &ch["pageCount"]));
            }
            let cr = row(&s(&ch["name"]), &sub.join(" · "));
            if ch["isRead"] == true {
                cr.add_css_class("dim-label");
            }
            cr.set_activatable(true);
            let (c, cid) = (ctx.clone(), ch["id"].as_i64().unwrap_or(0));
            cr.connect_activated(move |_| details::read_chapter(&c, mid, cid));
            chapter_suffixes(ctx, &cr, ch);
            exp.add_row(&cr);
        }
        exp.upcast()
    };
    r
}

/// Download state/button + mark read for one chapter row.
fn chapter_suffixes(ctx: &Ctx, r: &adw::ActionRow, ch: &Value) {
    let cid = ch["id"].as_i64().unwrap_or(0);
    if ch["isDownloaded"] == true {
        r.add_suffix(&gtk::Image::builder().icon_name("object-select-symbolic").tooltip_text("Downloaded").build());
    } else {
        let b = gtk::Button::builder().icon_name("folder-download-symbolic").tooltip_text("Download").valign(gtk::Align::Center).build();
        b.update_property(&[gtk::accessible::Property::Label("Download chapter")]);
        b.add_css_class("flat");
        let c = ctx.clone();
        b.connect_clicked(move |b| {
            b.set_sensitive(false);
            let c2 = c.clone();
            c.run(move |cl| cl.download(cid), move |_| c2.toast("Queued"));
        });
        r.add_suffix(&b);
    }
    let read = ch["isRead"] == true;
    let menu = gio::Menu::new();
    menu.append(Some(if read { "Mark unread" } else { "Mark read" }), Some("up.read"));
    let g = gio::SimpleActionGroup::new();
    let a = gio::SimpleAction::new("read", None);
    let (c, rr) = (ctx.clone(), r.clone());
    a.connect_activate(move |_, _| {
        let rr = rr.clone();
        let patch = if read { json!({"isRead": false, "lastPageRead": 0}) } else { json!({"isRead": true}) };
        c.run(move |cl| cl.gql("mutation($i:Int!,$p:UpdateChapterPatchInput!){updateChapter(input:{id:$i,patch:$p}){clientMutationId}}", json!({"i": cid, "p": patch})), move |_| {
            if read { rr.remove_css_class("dim-label") } else { rr.add_css_class("dim-label") }
        });
    });
    g.add_action(&a);
    r.insert_action_group("up", Some(&g));
    let mb = gtk::MenuButton::builder().icon_name("view-more-symbolic").menu_model(&menu).valign(gtk::Align::Center).tooltip_text("More").build();
    mb.add_css_class("flat");
    r.add_suffix(&mb);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_by_day_and_series_skipping_initial_fetch() {
        let now = glib::DateTime::now_local().unwrap().to_unix();
        let ch = |id: i64, m: i64, at: i64| json!({"id": id, "fetchedAt": at.to_string(), "manga": {"id": m, "inLibraryAt": "100"}});
        let g = groups(vec![ch(1, 7, now), ch(2, 8, now), ch(3, 7, now), ch(4, 7, now - 86400 * 9), ch(5, 9, 120)]);
        assert_eq!(g.len(), 2, "two days; the chapter fetched at add time is dropped");
        assert_eq!(g[0].0, "Today");
        assert_eq!(g[0].1.iter().map(|s| s.len()).collect::<Vec<_>>(), [2, 1], "series 7 grouped");
    }
}

/// Komikku "to be updated": library entries the next update checks, after the server's skip rules and the
/// categories excluded from updates (mirrors Suwayomi's updater filters).
fn to_be_updated(ctx: &Ctx) {
    let list = crate::boxed_list();
    let status = gtk::Label::builder().xalign(0.0).build();
    status.add_css_class("dim-label");
    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
    body.append(&status);
    body.append(&list);
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&adw::HeaderBar::new());
    tv.set_content(Some(&crate::column(&body)));
    ctx.nav.push(&adw::NavigationPage::builder().title("To be updated").child(&tv).build());
    let c2 = ctx.clone();
    ctx.run(
        |c| c.gql("{settings{excludeUnreadChapters excludeNotStarted excludeCompleted} categories{nodes{id includeInUpdate}}
            mangas(condition:{inLibrary:true}){nodes{id title meta{key value} status unreadCount updateStrategy latestReadChapter{id} source{displayName} categories{nodes{id}}}}}", json!({})),
        move |v| {
            let st = &v["settings"];
            let excluded: Vec<i64> = arr(&v["categories"]["nodes"]).iter().filter(|c| c["includeInUpdate"] == "EXCLUDE").filter_map(|c| c["id"].as_i64()).collect();
            let included: Vec<i64> = arr(&v["categories"]["nodes"]).iter().filter(|c| c["includeInUpdate"] == "INCLUDE").filter_map(|c| c["id"].as_i64()).collect();
            let all = arr(&v["mangas"]["nodes"]);
            let mut skipped = 0;
            let mut items: Vec<(String, String, i64)> = vec![];
            for m in &all {
                let cats: Vec<i64> = arr(&m["categories"]["nodes"]).iter().filter_map(|c| c["id"].as_i64()).collect();
                let in_cat = if included.is_empty() { !cats.iter().any(|c| excluded.contains(c)) } else { cats.iter().any(|c| included.contains(c)) && !cats.iter().any(|c| excluded.contains(c)) };
                let skip = !in_cat
                    || m["updateStrategy"] == "ONLY_FETCH_ONCE"
                    || (st["excludeUnreadChapters"] == true && m["unreadCount"].as_i64().unwrap_or(0) > 0)
                    || (st["excludeNotStarted"] == true && m["latestReadChapter"].is_null())
                    || (st["excludeCompleted"] == true && s(&m["status"]) == "COMPLETED");
                if skip {
                    skipped += 1;
                } else {
                    items.push((crate::title_of(m), s(&m["source"]["displayName"]), m["id"].as_i64().unwrap_or(0)));
                }
            }
            items.sort_by_key(|x| x.0.to_lowercase());
            status.set_text(&format!("{} of {} entries will be checked; {skipped} skipped by Settings → Library updates or category options.", items.len(), all.len()));
            for (title, src, id) in items {
                let r = crate::row(&title, &src);
                r.set_activatable(true);
                let c = c2.clone();
                r.connect_activated(move |_| crate::details::open(&c, id));
                list.append(&r);
            }
        },
    );
}

#[cfg(debug_assertions)]
pub fn debug_upcoming(ctx: &Ctx) {
    to_be_updated(ctx)
}
