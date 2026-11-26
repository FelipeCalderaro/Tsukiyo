//! Manga details: metadata, library/category/tracker actions, chapter list with download and export actions (SPEC §8.3, §13).
use crate::reader::{self, Chapter, Open};
use crate::{Ctx, arr, boxed_list, cache_dir, column, load_cover, row, s, scrolled};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::rc::Rc;

const Q: &str = "query($i:Int!){manga(id:$i){id title author artist description genre status thumbnailUrl inLibrary realUrl meta{key value}
  source{displayName lang} categories{nodes{id}}
  chapters{nodes{id name chapterNumber scanlator uploadDate isRead isDownloaded isBookmarked lastPageRead pageCount sourceOrder}}
  trackRecords{nodes{id title displayScore status lastChapterRead totalChapters remoteUrl tracker{id name scores statuses{name value}}}}}}";

/// Chapters in reading order (oldest → newest). Default is the source order; `md.sort=number` sorts by chapter number.
fn reading_order(manga: &Value) -> Vec<Value> {
    let mut ch = arr(&manga["chapters"]["nodes"]);
    let by_number = arr(&manga["meta"]).iter().any(|m| m["key"] == "md.sort" && m["value"] == "number");
    if by_number {
        ch.sort_by(|a, b| a["chapterNumber"].as_f64().unwrap_or(-1.0).total_cmp(&b["chapterNumber"].as_f64().unwrap_or(-1.0)));
    } else {
        // Backend sourceOrder: larger = newer in v2.4.2373 (verified against MangaDex/MangaPlus).
        ch.sort_by_key(|c| c["sourceOrder"].as_i64().unwrap_or(0));
    }
    ch
}

pub fn reader_open(manga: &Value, index: usize) -> Open {
    let chapters = reading_order(manga)
        .iter()
        .map(|c| Chapter { id: c["id"].as_i64().unwrap_or(0), name: s(&c["name"]), last_page: c["lastPageRead"].as_u64().unwrap_or(0) as usize, is_read: c["isRead"] == true })
        .collect();
    Open { title: s(&manga["title"]), manga_id: manga["id"].as_i64(), chapters, index, local: None }
}

/// Open the reader directly (History "continue").
pub fn read_chapter(ctx: &Ctx, manga_id: i64, chapter_id: i64) {
    let ctx2 = ctx.clone();
    ctx.run(move |c| Ok(c.gql(Q, json!({"i": manga_id}))?["manga"].take()), move |m| {
        let idx = reading_order(&m).iter().position(|c| c["id"].as_i64() == Some(chapter_id)).unwrap_or(0);
        reader::open(&ctx2, reader_open(&m, idx));
    });
}

/// Materialise a downloaded chapter as a CBZ in the cache (backend streams it), for Zathura / export / copy path.
fn chapter_cbz(ctx: &Ctx, id: i64, done: impl FnOnce(PathBuf) + 'static) {
    ctx.run(
        move |c| {
            let dir = cache_dir().join("chapters");
            std::fs::create_dir_all(&dir)?;
            let p = dir.join(format!("{id}.cbz"));
            if !p.exists() {
                let tmp = p.with_extension("part");
                std::fs::write(&tmp, c.bytes(&format!("/api/v1/chapter/{id}/download"))?)?;
                std::fs::rename(&tmp, &p)?;
            }
            Ok(p)
        },
        done,
    );
}

pub fn zathura() -> Option<PathBuf> {
    glib::find_program_in_path("zathura")
}

pub fn launch_zathura(ctx: &Ctx, path: &std::path::Path) {
    match zathura() {
        Some(z) => {
            if let Err(e) = gio::Subprocess::newv(&[z.as_os_str(), path.as_os_str()], gio::SubprocessFlags::NONE) {
                ctx.toast(format!("Zathura failed: {e}"));
            }
        }
        None => ctx.toast("Zathura is not installed"),
    }
}

fn mutate(ctx: &Ctx, q: &'static str, vars: Value, after: impl FnOnce() + 'static) {
    ctx.run(move |c| c.gql(q, vars), move |_| after());
}

pub fn open(ctx: &Ctx, manga_id: i64) {
    let content = gtk::Box::new(gtk::Orientation::Vertical, 18);
    let spinner = gtk::Spinner::builder().spinning(true).width_request(32).height_request(32).margin_top(48).build();
    content.append(&spinner);
    let tv = adw::ToolbarView::new();
    let header = adw::HeaderBar::new();
    tv.add_top_bar(&header);
    tv.set_content(Some(&scrolled(&column(&content))));
    let page = adw::NavigationPage::builder().title("Manga").tag("details").child(&tv).build();
    let keys = gtk::EventControllerKey::new();
    let nav = ctx.nav.clone();
    keys.connect_key_pressed(move |_, k, _, _| {
        if k == gtk::gdk::Key::Escape {
            nav.pop();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    tv.add_controller(keys);
    ctx.nav.push(&page);

    let reload: Rc<std::cell::RefCell<Option<Rc<dyn Fn(bool)>>>> = Rc::default();
    let (ctx2, r2, page2) = (ctx.clone(), reload.clone(), page.clone());
    let f: Rc<dyn Fn(bool)> = Rc::new(move |online: bool| {
        let (ctx3, content, r3, page) = (ctx2.clone(), content.clone(), r2.clone(), page2.clone());
        ctx2.run(
            move |c| {
                if online {
                    c.gql("mutation($i:Int!){fetchMangaAndChapters(input:{id:$i,fetchManga:true,fetchChapters:true}){clientMutationId}}", json!({"i": manga_id}))?;
                }
                let m = c.gql(Q, json!({"i": manga_id}))?["manga"].take();
                let cats = c.gql("{categories{nodes{id name default}} trackers{nodes{id name isLoggedIn}}}", json!({}))?;
                Ok((m, cats))
            },
            move |(m, cats)| {
                page.set_title(&s(&m["title"]));
                let reload = r3.borrow().clone().unwrap();
                fill(&ctx3, &content, &m, &cats, reload);
            },
        );
    });
    *reload.borrow_mut() = Some(f.clone());
    let refresh = gtk::Button::builder().icon_name("view-refresh-symbolic").tooltip_text("Refresh from source").build();
    let f2 = f.clone();
    refresh.connect_clicked(move |_| f2(true));
    header.pack_end(&refresh);
    // The `shown` handler below loads what the backend has (works offline); refresh from the source if never fetched.
    let (ctx4, f3) = (ctx.clone(), f.clone());
    ctx.run(move |c| Ok(c.gql("query($i:Int!){manga(id:$i){initialized chapters{totalCount}}}", json!({"i": manga_id}))?), move |v| {
        if v["manga"]["initialized"] != true || v["manga"]["chapters"]["totalCount"] == 0 {
            f3(true);
        }
        let _ = ctx4;
    });
    // Coming back from the reader: reload so read state, saved pages and "Continue ch.N" are current.
    let r2 = reload.clone();
    page.connect_shown(move |_| {
        let f = r2.borrow().clone();
        if let Some(f) = f {
            f(false);
        }
    });
    // Drop the reload closure (it references widgets) when the page goes away.
    page.connect_hidden(move |p| {
        if p.parent().is_none() {
            reload.borrow_mut().take();
        }
    });
}

fn fill(ctx: &Ctx, content: &gtk::Box, m: &Value, extra: &Value, reload: Rc<dyn Fn(bool)>) {
    let cats = &extra["categories"]["nodes"];
    while let Some(c) = content.first_child() {
        content.remove(&c);
    }
    let id = m["id"].as_i64().unwrap_or(0);
    let chapters = reading_order(m);

    // ---- header: cover + metadata
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 18);
    let cover = gtk::Picture::builder().width_request(200).height_request(285).content_fit(gtk::ContentFit::Cover).can_shrink(true).alternative_text(s(&m["title"])).valign(gtk::Align::Start).build();
    cover.add_css_class("card");
    load_cover(ctx, &s(&m["thumbnailUrl"]), &cover);
    top.append(&cover);
    let info = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).hexpand(true).build();
    let title = gtk::Label::builder().label(s(&m["title"])).wrap(true).xalign(0.0).selectable(true).build();
    title.add_css_class("title-1");
    info.append(&title);
    let by: Vec<String> = [s(&m["author"]), s(&m["artist"])].into_iter().filter(|x| !x.is_empty()).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    let status = s(&m["status"]).replace('_', " ").to_lowercase();
    for line in [by.join(" · "), format!("{} [{}] · {status}", s(&m["source"]["displayName"]), s(&m["source"]["lang"]))] {
        if !line.trim().is_empty() {
            let l = gtk::Label::builder().label(line).wrap(true).xalign(0.0).build();
            l.add_css_class("dim-label");
            info.append(&l);
        }
    }
    let genres: Vec<String> = arr(&m["genre"]).iter().map(s).collect();
    if !genres.is_empty() {
        info.append(&gtk::Label::builder().label(genres.join(", ")).wrap(true).xalign(0.0).build());
    }

    // ---- actions
    let actions = gtk::Box::builder().spacing(6).margin_top(6).build();
    let in_lib = m["inLibrary"] == true;
    let fav = gtk::Button::builder().label(if in_lib { "In library" } else { "Add to library" }).build();
    // One primary per view (design system): "Continue / Start reading" is it.
    let (c2, r) = (ctx.clone(), reload.clone());
    fav.connect_clicked(move |_| mutate(&c2, "mutation($i:Int!,$v:Boolean!){updateManga(input:{id:$i,patch:{inLibrary:$v}}){clientMutationId}}", json!({"i": id, "v": !in_lib}), { let r = r.clone(); move || r(false) }));
    actions.append(&fav);

    let next = chapters.iter().position(|c| c["isRead"] != true).unwrap_or(0);
    let started = chapters.iter().any(|c| c["isRead"] == true || c["lastPageRead"].as_i64().unwrap_or(0) > 0);
    let next_no = chapters.get(next).and_then(|c| c["chapterNumber"].as_f64()).filter(|&n| n >= 0.0);
    let resume_label = match (started, next_no) {
        (true, Some(n)) => format!("Continue ch.{}", if n.fract() == 0.0 { format!("{n:.0}") } else { n.to_string() }),
        (true, None) => "Continue".into(),
        _ => "Start reading".into(),
    };
    let resume = gtk::Button::builder().label(resume_label).sensitive(!chapters.is_empty()).build();
    resume.add_css_class("suggested-action");
    let (c2, mm) = (ctx.clone(), m.clone());
    resume.connect_clicked(move |_| reader::open(&c2, reader_open(&mm, next)));
    actions.append(&resume);

    // Per-series reading mode; "Default" follows Settings → Reader (Auto unless changed).
    const MODE_KEYS: [&str; 5] = ["", "auto", "single", "double", "vertical"];
    let cur_mode = arr(&m["meta"]).iter().find(|x| x["key"] == "md.mode").map(|x| s(&x["value"])).unwrap_or_default();
    let mode_dd = gtk::DropDown::from_strings(&["Mode: default", "Mode: auto", "Mode: single page", "Mode: double page", "Mode: vertical"]);
    mode_dd.set_selected(MODE_KEYS.iter().position(|k| *k == cur_mode).unwrap_or(0) as u32);
    mode_dd.set_tooltip_text(Some("How this series opens in the reader"));
    let c2 = ctx.clone();
    mode_dd.connect_selected_notify(move |d| {
        let key = MODE_KEYS[d.selected() as usize];
        if key.is_empty() {
            mutate(&c2, "mutation($i:Int!){deleteMangaMeta(input:{mangaId:$i,key:\"md.mode\"}){clientMutationId}}", json!({"i": id}), || ());
        } else {
            mutate(&c2, "mutation($i:Int!,$v:String!){setMangaMeta(input:{meta:{mangaId:$i,key:\"md.mode\",value:$v}}){clientMutationId}}", json!({"i": id, "v": key}), || ());
        }
    });
    actions.append(&mode_dd);

    // Categories
    let cat_box = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).margin_top(6).margin_bottom(6).margin_start(6).margin_end(6).build();
    let mine: Vec<i64> = arr(&m["categories"]["nodes"]).iter().filter_map(|c| c["id"].as_i64()).collect();
    for cat in arr(&cats).iter().filter(|c| c["id"].as_i64() != Some(0)) {
        let cid = cat["id"].as_i64().unwrap_or(0);
        let cb = gtk::CheckButton::builder().label(s(&cat["name"])).active(mine.contains(&cid)).build();
        let c2 = ctx.clone();
        cb.connect_toggled(move |b| {
            let patch = if b.is_active() { json!({"addToCategories": [cid]}) } else { json!({"removeFromCategories": [cid]}) };
            mutate(&c2, "mutation($i:Int!,$p:UpdateMangaCategoriesPatchInput!){updateMangaCategories(input:{id:$i,patch:$p}){clientMutationId}}", json!({"i": id, "p": patch}), || ());
        });
        cat_box.append(&cb);
    }
    if cat_box.first_child().is_none() {
        cat_box.append(&gtk::Label::new(Some("No categories yet (Settings → Categories)")));
    }
    actions.append(&gtk::MenuButton::builder().label("Categories").popover(&gtk::Popover::builder().child(&cat_box).build()).build());

    // Bulk chapter actions
    let more = gio::Menu::new();
    more.append(Some("Download unread"), Some("details.dl-unread"));
    more.append(Some("Download all"), Some("details.dl-all"));
    more.append(Some("Mark all read"), Some("details.read-all"));
    more.append(Some("Mark all unread"), Some("details.unread-all"));
    more.append(Some("Sort by chapter number / source order"), Some("details.toggle-sort"));
    more.append(Some("Track…"), Some("details.track"));
    if !s(&m["realUrl"]).is_empty() {
        more.append(Some("Open in browser"), Some("details.web"));
    }
    let group = gio::SimpleActionGroup::new();
    let ids = |pred: fn(&Value) -> bool| -> Vec<i64> { chapters.iter().filter(|c| pred(c)).filter_map(|c| c["id"].as_i64()).collect() };
    let bulk: [(&str, &'static str, Vec<i64>, Value); 4] = [
        ("dl-unread", "mutation($ids:[Int!]!){enqueueChapterDownloads(input:{ids:$ids}){clientMutationId}}", ids(|c| c["isRead"] != true && c["isDownloaded"] != true), json!(null)),
        ("dl-all", "mutation($ids:[Int!]!){enqueueChapterDownloads(input:{ids:$ids}){clientMutationId}}", ids(|c| c["isDownloaded"] != true), json!(null)),
        ("read-all", "mutation($ids:[Int!]!,$p:UpdateChapterPatchInput!){updateChapters(input:{ids:$ids,patch:$p}){clientMutationId}}", ids(|_| true), json!({"isRead": true})),
        ("unread-all", "mutation($ids:[Int!]!,$p:UpdateChapterPatchInput!){updateChapters(input:{ids:$ids,patch:$p}){clientMutationId}}", ids(|_| true), json!({"isRead": false, "lastPageRead": 0})),
    ];
    for (name, q, ids, patch) in bulk {
        let a = gio::SimpleAction::new(name, None);
        let (c2, r) = (ctx.clone(), reload.clone());
        a.connect_activate(move |_, _| {
            let vars = if patch.is_null() { json!({"ids": ids}) } else { json!({"ids": ids, "p": patch}) };
            let (r, c3, dl) = (r.clone(), c2.clone(), q.contains("enqueue"));
            let n = ids.len();
            mutate(&c2, q, vars, move || {
                if !dl {
                    c3.run(move |c| c.track_progress(id), |_| ());
                }
                if dl {
                    c3.run(|c| c.gql("mutation{startDownloader(input:{}){clientMutationId}}", json!({})).or_else(|e| if e.to_string().contains("Timed out") { Ok(json!(null)) } else { Err(e) }), |_| ());
                    c3.toast(format!("Queued {n} chapter(s)"));
                }
                r(false)
            });
        });
        group.add_action(&a);
    }
    let a = gio::SimpleAction::new("toggle-sort", None);
    let by_number = arr(&m["meta"]).iter().any(|x| x["key"] == "md.sort" && x["value"] == "number");
    let (c2, r) = (ctx.clone(), reload.clone());
    a.connect_activate(move |_, _| mutate(&c2, "mutation($i:Int!,$v:String!){setMangaMeta(input:{meta:{mangaId:$i,key:\"md.sort\",value:$v}}){clientMutationId}}", json!({"i": id, "v": if by_number { "source" } else { "number" }}), { let r = r.clone(); move || r(false) }));
    group.add_action(&a);
    let a = gio::SimpleAction::new("track", None);
    let (c2, mm, r) = (ctx.clone(), m.clone(), reload.clone());
    a.connect_activate(move |_, _| track_dialog(&c2, &mm, r.clone(), None));
    group.add_action(&a);
    let a = gio::SimpleAction::new("web", None);
    let (url, win) = (s(&m["realUrl"]), ctx.window.clone());
    a.connect_activate(move |_, _| gtk::UriLauncher::new(&url).launch(Some(&win), gio::Cancellable::NONE, |_| ()));
    group.add_action(&a);
    content.insert_action_group("details", Some(&group));
    actions.append(&gtk::MenuButton::builder().icon_name("view-more-symbolic").menu_model(&more).build());
    info.append(&actions);
    top.append(&info);
    content.append(&top);

    let desc = s(&m["description"]);
    if !desc.is_empty() {
        let d = gtk::Label::builder().label(desc).wrap(true).xalign(0.0).selectable(true).build();
        content.append(&d);
    }

    // ---- tracking: edit status / score / progress on the tracker (AniList…) straight from here
    tracking_panel(ctx, content, m, &arr(&extra["trackers"]["nodes"]), reload.clone());

    // ---- chapters
    let oldest_first = ctx.pref("md.chapters.oldest_first", "false") == "true";
    let head = gtk::Box::builder().spacing(6).build();
    let heading = gtk::Label::builder().label(format!("{} chapters", chapters.len())).xalign(0.0).hexpand(true).build();
    heading.add_css_class("heading");
    let order = gtk::Button::builder().label(if oldest_first { "Oldest first ↑" } else { "Newest first ↓" }).tooltip_text("Reverse chapter order").build();
    order.add_css_class("flat");
    let (c2, rl) = (ctx.clone(), reload.clone());
    order.connect_clicked(move |_| {
        c2.set_pref("md.chapters.oldest_first", if oldest_first { "false" } else { "true" });
        rl(false);
    });
    head.append(&heading);
    head.append(&order);
    content.append(&head);
    let list = boxed_list();
    let has_zathura = zathura().is_some();
    let ordered: Vec<(usize, &Value)> = if oldest_first { chapters.iter().enumerate().collect() } else { chapters.iter().enumerate().rev().collect() };
    for (idx, c) in ordered {
        let cid = c["id"].as_i64().unwrap_or(0);
        let read = c["isRead"] == true;
        let downloaded = c["isDownloaded"] == true;
        let mut sub = vec![];
        if !s(&c["scanlator"]).is_empty() {
            sub.push(s(&c["scanlator"]));
        }
        if let Some(ts) = c["uploadDate"].as_str().and_then(|v| v.parse::<i64>().ok()).filter(|&v| v > 0) {
            if let Ok(d) = glib::DateTime::from_unix_local(ts / 1000) {
                sub.push(d.format("%Y-%m-%d").map(|g| g.to_string()).unwrap_or_default());
            }
        }
        let lp = c["lastPageRead"].as_i64().unwrap_or(0);
        if !read && lp > 0 {
            sub.push(crate::page_progress(&c["lastPageRead"], &c["pageCount"]));
        }
        if c["isBookmarked"] == true {
            sub.push("★ bookmarked".into());
        }
        let r = row(&s(&c["name"]), &sub.join(" · "));
        r.set_activatable(true);
        if read {
            r.add_css_class("dim-label");
        }
        let (c2, mm) = (ctx.clone(), m.clone());
        r.connect_activated(move |_| reader::open(&c2, reader_open(&mm, idx)));

        if downloaded {
            r.add_suffix(&gtk::Image::builder().icon_name("object-select-symbolic").tooltip_text("Downloaded").build());
        } else {
            let b = gtk::Button::builder().icon_name("folder-download-symbolic").tooltip_text("Download").valign(gtk::Align::Center).build();
            b.add_css_class("flat");
            let (c2, rl) = (ctx.clone(), reload.clone());
            b.connect_clicked(move |b| {
                b.set_sensitive(false);
                let rl = rl.clone();
                c2.run(move |c| c.download(cid), move |_| rl(false));
            });
            r.add_suffix(&b);
        }
        // Per-chapter menu
        let menu = gio::Menu::new();
        menu.append(Some(if read { "Mark unread" } else { "Mark read" }), Some("ch.read"));
        menu.append(Some(if c["isBookmarked"] == true { "Remove bookmark" } else { "Bookmark" }), Some("ch.bookmark"));
        if downloaded {
            if has_zathura {
                menu.append(Some("Open with Zathura"), Some("ch.zathura"));
            }
            menu.append(Some("Export CBZ…"), Some("ch.export"));
            menu.append(Some("Reveal in file manager"), Some("ch.reveal"));
            menu.append(Some("Copy chapter path"), Some("ch.copy"));
            menu.append(Some("Delete download"), Some("ch.delete"));
        }
        let g = gio::SimpleActionGroup::new();
        let add = |name: &str, f: Box<dyn Fn()>| {
            let a = gio::SimpleAction::new(name, None);
            a.connect_activate(move |_, _| f());
            g.add_action(&a);
        };
        let (c2, rl) = (ctx.clone(), reload.clone());
        add("read", Box::new(move || {
            let rl = rl.clone();
            let patch = if read { json!({"isRead": false, "lastPageRead": 0}) } else { json!({"isRead": true}) };
            c2.run(move |c| {
                c.gql("mutation($i:Int!,$p:UpdateChapterPatchInput!){updateChapter(input:{id:$i,patch:$p}){clientMutationId}}", json!({"i": cid, "p": patch}))?;
                c.track_progress(id)
            }, move |_| rl(false))
        }));
        let (c2, rl, bm) = (ctx.clone(), reload.clone(), c["isBookmarked"] == true);
        add("bookmark", Box::new(move || mutate(&c2, "mutation($i:Int!,$b:Boolean!){updateChapter(input:{id:$i,patch:{isBookmarked:$b}}){clientMutationId}}", json!({"i": cid, "b": !bm}), { let rl = rl.clone(); move || rl(false) })));
        let c2 = ctx.clone();
        add("zathura", Box::new(move || { let c3 = c2.clone(); chapter_cbz(&c2, cid, move |p| launch_zathura(&c3, &p)) }));
        let c2 = ctx.clone();
        let fname = format!("{} - {}.cbz", s(&m["title"]), s(&c["name"])).replace('/', "_");
        add("export", Box::new(move || {
            let (c3, fname) = (c2.clone(), fname.clone());
            chapter_cbz(&c2, cid, move |src| {
                let dlg = gtk::FileDialog::builder().title("Export CBZ").initial_name(&fname).build();
                let c4 = c3.clone();
                dlg.save(Some(&c3.window), gio::Cancellable::NONE, move |res| {
                    if let Ok(dst) = res {
                        // Copy, never move: the cached original stays untouched (SPEC §13.4).
                        match dst.path().map(|d| std::fs::copy(&src, d)) {
                            Some(Ok(_)) => c4.toast("Exported"),
                            Some(Err(e)) => c4.toast(format!("Export failed: {e}")),
                            None => {}
                        }
                    }
                });
            })
        }));
        let c2 = ctx.clone();
        add("reveal", Box::new(move || { let c3 = c2.clone(); chapter_cbz(&c2, cid, move |p| gtk::FileLauncher::new(Some(&gio::File::for_path(&p))).open_containing_folder(Some(&c3.window), gio::Cancellable::NONE, |_| ())) }));
        let c2 = ctx.clone();
        add("copy", Box::new(move || { let c3 = c2.clone(); chapter_cbz(&c2, cid, move |p| { gdk::Display::default().unwrap().clipboard().set_text(&p.display().to_string()); c3.toast("Path copied") }) }));
        let (c2, rl) = (ctx.clone(), reload.clone());
        add("delete", Box::new(move || {
            let _ = std::fs::remove_file(cache_dir().join("chapters").join(format!("{cid}.cbz")));
            mutate(&c2, "mutation($i:Int!){deleteDownloadedChapter(input:{id:$i}){clientMutationId}}", json!({"i": cid}), { let rl = rl.clone(); move || rl(false) })
        }));
        r.insert_action_group("ch", Some(&g));
        let mb = gtk::MenuButton::builder().icon_name("view-more-symbolic").menu_model(&menu).valign(gtk::Align::Center).build();
        mb.add_css_class("flat");
        r.add_suffix(&mb);
        list.append(&r);
    }
    content.append(&list);
}

/// Tracker search + bind (SPEC OBJ-11). Only trackers the user is logged into (Settings → Trackers).
fn track_dialog(ctx: &Ctx, m: &Value, reload: Rc<dyn Fn(bool)>, prefer: Option<i64>) {
    let id = m["id"].as_i64().unwrap_or(0);
    let title = s(&m["title"]);
    let ctx2 = ctx.clone();
    ctx.run(|c| Ok(c.gql("{trackers{nodes{id name isLoggedIn}}}", json!({}))?["trackers"]["nodes"].take()), move |trackers| {
        let logged: Vec<Value> = arr(&trackers).into_iter().filter(|t| t["isLoggedIn"] == true).collect();
        if logged.is_empty() {
            return ctx2.toast("Log into a tracker first (Settings → Trackers)");
        }
        let names: Vec<String> = logged.iter().map(|t| s(&t["name"])).collect();
        let tracker = gtk::DropDown::from_strings(&names.iter().map(String::as_str).collect::<Vec<_>>());
        if let Some(i) = prefer.and_then(|p| logged.iter().position(|t| t["id"].as_i64() == Some(p))) {
            tracker.set_selected(i as u32);
        }
        let entry = gtk::SearchEntry::builder().text(&title).hexpand(true).build();
        let results = boxed_list();
        let top = gtk::Box::builder().spacing(6).build();
        top.append(&tracker);
        top.append(&entry);
        let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).margin_start(12).margin_end(12).margin_bottom(12).build();
        body.append(&top);
        body.append(&scrolled(&results));
        let tv = adw::ToolbarView::new();
        tv.add_top_bar(&adw::HeaderBar::new());
        tv.set_content(Some(&body));
        let dialog = adw::Dialog::builder().title("Track").content_width(600).content_height(600).child(&tv).build();
        let (c3, d2) = (ctx2.clone(), dialog.clone());
        let search = move |e: &gtk::SearchEntry| {
            let tid = logged[tracker.selected() as usize]["id"].as_i64().unwrap_or(0);
            let (q, results, c4, d3, reload) = (e.text().to_string(), results.clone(), c3.clone(), d2.clone(), reload.clone());
            c3.run(move |c| Ok(c.gql("query($t:Int!,$q:String!){searchTracker(input:{trackerId:$t,query:$q}){trackSearches{remoteId title publishingStatus totalChapters}}}", json!({"t": tid, "q": q}))?), move |v| {
                results.remove_all();
                for t in arr(&v["searchTracker"]["trackSearches"]) {
                    let r = row(&s(&t["title"]), &format!("{} · {} chapters", s(&t["publishingStatus"]), t["totalChapters"]));
                    r.set_activatable(true);
                    let (c5, d4, rl, remote) = (c4.clone(), d3.clone(), reload.clone(), s(&t["remoteId"]));
                    r.connect_activated(move |_| {
                        let (d5, rl) = (d4.clone(), rl.clone());
                        mutate(&c5, "mutation($m:Int!,$t:Int!,$r:LongString!){bindTrack(input:{mangaId:$m,trackerId:$t,remoteId:$r}){clientMutationId}}", json!({"m": id, "t": tid, "r": remote}), move || { d5.close(); rl(false) });
                    });
                    results.append(&r);
                }
            });
        };
        entry.connect_activate(search.clone());
        search(&entry);
        dialog.present(Some(&ctx2.window));
    });
}

/// Tracking panel: one expander per tracker record (status, score, chapters read, open, stop tracking), plus a
/// "Track" row for each logged-in tracker this series isn't on yet. Changes go to the tracker immediately.
fn tracking_panel(ctx: &Ctx, content: &gtk::Box, m: &Value, trackers: &[Value], reload: Rc<dyn Fn(bool)>) {
    let records = arr(&m["trackRecords"]["nodes"]);
    let logged: Vec<&Value> = trackers.iter().filter(|t| t["isLoggedIn"] == true).collect();
    if records.is_empty() && logged.is_empty() {
        return;
    }
    let heading = gtk::Label::builder().label("Tracking").xalign(0.0).build();
    heading.add_css_class("heading");
    content.append(&heading);
    let list = boxed_list();
    let update = |ctx: &Ctx, record: i64, field: &'static str, value: Value| {
        let c = ctx.clone();
        ctx.run(
            move |cl| cl.gql(&format!("mutation($r:Int!,$v:{}){{updateTrack(input:{{recordId:$r,{field}:$v}}){{trackRecord{{id}}}}}}", match field { "status" => "Int", "lastChapterRead" => "Float", _ => "String" }), json!({"r": record, "v": value})),
            move |_| c.toast("[OK] Tracker updated"),
        );
    };
    for t in &records {
        let rid = t["id"].as_i64().unwrap_or(0);
        let tracker = &t["tracker"];
        let exp = adw::ExpanderRow::builder().title(format!("{} — {}", s(&tracker["name"]), s(&t["title"]))).use_markup(false).expanded(true).build();
        let total = t["totalChapters"].as_i64().filter(|&n| n > 0);
        let read = t["lastChapterRead"].as_f64().unwrap_or(0.0);
        let read = if read.fract() == 0.0 { format!("{read:.0}") } else { read.to_string() };
        exp.set_subtitle(&format!("{read} / {} read · score {}", total.map_or("?".into(), |n| n.to_string()), s(&t["displayScore"])));

        let statuses = arr(&tracker["statuses"]);
        let names: Vec<String> = statuses.iter().map(|x| s(&x["name"])).collect();
        let status = adw::ComboRow::builder().title("Status").model(&gtk::StringList::new(&names.iter().map(String::as_str).collect::<Vec<_>>())).build();
        status.set_selected(statuses.iter().position(|x| x["value"] == t["status"]).unwrap_or(0) as u32);
        let (c, vals) = (ctx.clone(), statuses.iter().map(|x| x["value"].clone()).collect::<Vec<_>>());
        status.connect_selected_notify(move |r| update(&c, rid, "status", vals[r.selected() as usize].clone()));
        exp.add_row(&status);

        let scores: Vec<String> = arr(&tracker["scores"]).iter().map(s).collect();
        if !scores.is_empty() {
            let score = adw::ComboRow::builder().title("Score").model(&gtk::StringList::new(&scores.iter().map(String::as_str).collect::<Vec<_>>())).build();
            score.set_selected(scores.iter().position(|x| *x == s(&t["displayScore"])).unwrap_or(0) as u32);
            let c = ctx.clone();
            score.connect_selected_notify(move |r| update(&c, rid, "scoreString", json!(scores[r.selected() as usize])));
            exp.add_row(&score);
        }

        let progress = adw::SpinRow::with_range(0.0, total.map_or(100_000.0, |n| n as f64), 1.0);
        progress.set_title("Chapters read");
        progress.set_value(t["lastChapterRead"].as_f64().unwrap_or(0.0));
        let c = ctx.clone();
        // Only push when the user stops changing it (spin buttons fire per step).
        let pending: Rc<std::cell::Cell<u32>> = Rc::default();
        progress.connect_value_notify(move |r| {
            let n = pending.get().wrapping_add(1);
            pending.set(n);
            let (c, v, pending) = (c.clone(), r.value(), pending.clone());
            glib::timeout_add_local_once(std::time::Duration::from_millis(700), move || {
                if pending.get() == n {
                    update(&c, rid, "lastChapterRead", json!(v));
                }
            });
        });
        exp.add_row(&progress);

        let links = adw::ActionRow::builder().title("Tracker entry").build();
        let url = s(&t["remoteUrl"]);
        if !url.is_empty() {
            let open = gtk::Button::builder().label("Open").valign(gtk::Align::Center).build();
            let win = ctx.window.clone();
            open.connect_clicked(move |_| gtk::UriLauncher::new(&url).launch(Some(&win), gio::Cancellable::NONE, |_| ()));
            links.add_suffix(&open);
        }
        let stop = gtk::Button::builder().label("Stop tracking").valign(gtk::Align::Center).build();
        stop.add_css_class("destructive-action");
        let (c, rl) = (ctx.clone(), reload.clone());
        stop.connect_clicked(move |_| {
            let rl = rl.clone();
            mutate(&c, "mutation($r:Int!){unbindTrack(input:{recordId:$r}){clientMutationId}}", json!({"r": rid}), move || rl(false));
        });
        links.add_suffix(&stop);
        exp.add_row(&links);
        list.append(&exp);
    }
    for tr in logged.iter().filter(|tr| !records.iter().any(|r| r["tracker"]["id"] == tr["id"])) {
        let r = row(&s(&tr["name"]), "Not tracking this series");
        let b = gtk::Button::builder().label(format!("Track on {}", s(&tr["name"]))).valign(gtk::Align::Center).build();
        let (c, mm, rl, tid) = (ctx.clone(), m.clone(), reload.clone(), tr["id"].as_i64());
        b.connect_clicked(move |_| track_dialog(&c, &mm, rl.clone(), tid));
        r.add_suffix(&b);
        list.append(&r);
    }
    content.append(&list);
}
