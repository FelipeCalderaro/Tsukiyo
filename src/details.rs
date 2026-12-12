//! Manga details: metadata, library/category/tracker actions, chapter list with download and export actions (SPEC §8.3, §13).
use crate::chapters::{self, View};
use crate::reader;
use crate::{Ctx, arr, boxed_list, cache_dir, column, load_cover, row, s, scrolled};
use adw::prelude::*;
use gtk::{gdk, gio, glib};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::rc::Rc;

pub const Q: &str = "query($i:Int!){manga(id:$i){id title author artist description genre status thumbnailUrl inLibrary realUrl meta{key value}
  source{id displayName lang} categories{nodes{id}}
  chapters{nodes{id name chapterNumber scanlator uploadDate isRead isDownloaded isBookmarked lastPageRead pageCount sourceOrder}}
  trackRecords{nodes{id remoteId title displayScore status lastChapterRead totalChapters remoteUrl startDate finishDate private tracker{id name scores statuses{name value}}}}}}";

/// Open the reader directly (History "continue").
pub fn read_chapter(ctx: &Ctx, manga_id: i64, chapter_id: i64) {
    let ctx2 = ctx.clone();
    ctx.run(move |c| Ok(c.gql(Q, json!({"i": manga_id}))?["manga"].take()), move |m| {
        reader::open(&ctx2, chapters::reader_open(&ctx2, &m, chapter_id));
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
    // Fetching from the source can take a while (Cloudflare, slow sites): say so, and offer a retry when it fails.
    let banner = adw::Banner::new("");
    tv.add_top_bar(&banner);
    tv.set_content(Some(&column(&content)));
    let bottom = gtk::ActionBar::builder().revealed(false).build();
    tv.add_bottom_bar(&bottom);
    // Narrow pages put the cover above the info. The header is rebuilt on every reload, so the breakpoint flips a
    // persistent marker and each rebuilt header binds its orientation to it.
    let layout = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    let l2 = layout.clone();
    let bin = crate::narrow_bin(&tv, 560.0, move |bp| bp.add_setter(&l2, "orientation", Some(&gtk::Orientation::Vertical.to_value())));
    let page = adw::NavigationPage::builder().title("Manga").tag("details").child(&bin).build();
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
    let reload: Rc<std::cell::RefCell<Option<Rc<dyn Fn(bool)>>>> = Rc::default();
    // `reload` refers to itself and holds the page: drop it once the page is popped, or neither is ever freed.
    let r = reload.clone();
    page.connect_parent_notify(move |p| if p.parent().is_none() { r.take(); });
    ctx.nav.push(&page);
    let (ctx2, r2, page2) = (ctx.clone(), reload.clone(), page.clone());
    let fetching: Rc<std::cell::Cell<u32>> = Rc::default();
    let (refresh_spin, banner2) = (gtk::Spinner::builder().spinning(true).visible(false).build(), banner.clone());
    let rs = refresh_spin.clone();
    let f: Rc<dyn Fn(bool)> = Rc::new(move |online: bool| {
        let (ctx3, content, r3, page, bottom, layout) = (ctx2.clone(), content.clone(), r2.clone(), page2.clone(), bottom.clone(), layout.clone());
        // Online fetches show the banner + header spinner until the last one finishes; a failure keeps the banner.
        let end: Rc<dyn Fn(Option<String>)> = {
            let (fetching, banner, spin) = (fetching.clone(), banner2.clone(), rs.clone());
            if online {
                fetching.set(fetching.get() + 1);
                banner.set_title("Fetching chapters from the source…");
                banner.set_button_label(None);
                banner.set_revealed(true);
                spin.set_visible(true);
            }
            Rc::new(move |err: Option<String>| {
                if !online {
                    return;
                }
                fetching.set(fetching.get().saturating_sub(1));
                if let Some(e) = err {
                    banner.set_title(&glib::markup_escape_text(&format!("Couldn't fetch from the source: {e}")));
                    banner.set_button_label(Some("Retry"));
                } else if fetching.get() == 0 {
                    banner.set_revealed(false);
                }
                spin.set_visible(fetching.get() > 0);
            })
        };
        let end2 = end.clone();
        ctx2.run_or(
            move |c| {
                if online {
                    c.gql("mutation($i:Int!){fetchMangaAndChapters(input:{id:$i,fetchManga:true,fetchChapters:true}){clientMutationId}}", json!({"i": manga_id}))?;
                }
                if online {
                    pull_tracking(&c, manga_id)?;
                }
                let mut m = c.gql(Q, json!({"i": manga_id}))?["manga"].take();
                merge_chapters(&c, &mut m, online)?;
                let cats = c.gql("{categories{nodes{id name default}} trackers{nodes{id name isLoggedIn}}}", json!({}))?;
                Ok((m, cats))
            },
            move |(m, cats)| {
                if online {
                    crate::forget_covers(); // the source may have sent a new one
                }
                end(None);
                page.set_title(&s(&m["title"]));
                let Some(reload) = r3.borrow().clone() else { return };
                fill(&ctx3, &content, &bottom, &m, &cats, reload, &layout);
            },
            move |e| end2(Some(e)),
        );
    });
    *reload.borrow_mut() = Some(f.clone());
    let refresh = gtk::Button::builder().icon_name("view-refresh-symbolic").tooltip_text("Refresh from source").build();
    // Through `reload`, so these don't keep the closure (and so the page) alive themselves.
    let again = { let r = reload.clone(); move || { let f = r.borrow().clone(); if let Some(f) = f { f(true) } } };
    let a = again.clone();
    refresh.connect_clicked(move |_| a());
    banner.connect_button_clicked(move |_| again());
    header.pack_end(&refresh);
    header.pack_end(&refresh_spin);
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
}

fn fill(ctx: &Ctx, content: &gtk::Box, bottom: &gtk::ActionBar, m: &Value, extra: &Value, reload: Rc<dyn Fn(bool)>, layout: &gtk::Box) {
    let cats = &extra["categories"]["nodes"];
    while let Some(c) = content.first_child() {
        content.remove(&c);
    }
    let id = m["id"].as_i64().unwrap_or(0);
    let view = View::of(ctx, m);
    let chapters = chapters::visible(&view, m);

    // ---- header: cover + metadata
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 18);
    let cover = gtk::Picture::builder().width_request(200).height_request(285).content_fit(gtk::ContentFit::Cover).can_shrink(true).alternative_text(s(&m["title"])).valign(gtk::Align::Start).build();
    cover.add_css_class("cover");
    // Komikku panorama cover: a wide cover is shown whole instead of cropped to portrait.
    let accent_target = content.downgrade();
    cover.connect_paintable_notify(move |p| {
        // Komikku auto theme colour: the primary button takes the cover's dominant edge colour.
        if let Some(t) = p.paintable().and_downcast::<gdk::Texture>() {
            // Quiet Atelier keeps one quiet accent: the cover colour is muted (40% toward grey) and darkened to a
            // matte ink tone so light text on it always passes 4.5:1.
            let [r, g, b] = muted_ink(crate::reader::accent_color(&t));
            ACCENT.with(|a| a.load_from_string(&format!(".cover-accent button.suggested-action {{ background: rgb({r},{g},{b}); color: #F8F7F3; }}")));
            if let Some(c) = accent_target.upgrade() {
                c.add_css_class("cover-accent");
            }
        }
        if p.paintable().is_some_and(|t| t.intrinsic_width() > t.intrinsic_height()) {
            p.set_content_fit(gtk::ContentFit::Contain);
            p.set_width_request(320);
        }
    });
    // After the handler above: a cached cover is set right away. 320 wide covers the panorama case too.
    load_cover(ctx, &s(&m["thumbnailUrl"]), &cover, Some((320, 285)));
    top.append(&cover);
    let info = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).hexpand(true).build();
    let title = gtk::Label::builder().label(crate::title_of(m)).wrap(true).xalign(0.0).selectable(true).build();
    title.add_css_class("title-1");
    info.append(&title);
    let f = |k: &str| crate::field_of(m, k);
    let by: Vec<String> = [f("author"), f("artist")].into_iter().filter(|x| !x.is_empty()).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    let status_raw = f("status");
    for line in [by.join(" · "), format!("{} · {}", s(&m["source"]["displayName"]), s(&m["source"]["lang"]).to_uppercase())] {
        if !line.trim().is_empty() {
            let l = gtk::Label::builder().label(line).wrap(true).xalign(0.0).build();
            l.add_css_class("dim-label");
            info.append(&l);
        }
    }
    // Status uses words, tinted by meaning (Quiet Atelier chips & badges).
    if !status_raw.is_empty() && status_raw != "UNKNOWN" {
        let mut word = status_raw.replace('_', " ").to_lowercase();
        word[..1].make_ascii_uppercase();
        let pill = gtk::Label::builder().label(word).halign(gtk::Align::Start).build();
        pill.add_css_class("status-pill");
        pill.add_css_class(match status_raw.as_str() {
            "ONGOING" | "COMPLETED" | "PUBLISHING_FINISHED" => "ok",
            "ON_HIATUS" => "warn",
            "CANCELLED" => "err",
            _ => "neutral",
        });
        info.append(&pill);
    }
    let genres = clean_tags(genres_of(m));
    if !genres.is_empty() {
        // Tags are outlined links that open a search (Komikku: tapping a tag searches for it); long lists show the
        // first few, then "+N more".
        let tags = crate::wrap_bar(6);
        tags.set_margin_top(4);
        let open_tag = {
            let (c, lang) = (ctx.clone(), s(&m["source"]["lang"]));
            Rc::new(move |g: &str| {
                let (w, run) = crate::search::global(&c, None, g, Some(lang.clone()));
                let tv = adw::ToolbarView::new();
                tv.add_top_bar(&adw::HeaderBar::new());
                tv.set_content(Some(&w));
                c.nav.push(&adw::NavigationPage::builder().title(format!("Search: {g}")).child(&tv).build());
                run(g);
            })
        };
        let add = |tags: &gtk::FlowBox, g: &str, hidden: bool| {
            let b = gtk::Button::builder().label(g).tooltip_text(format!("Search all sources for {g}")).build();
            b.add_css_class("tag");
            let (o, g) = (open_tag.clone(), g.to_string());
            b.connect_clicked(move |_| o(&g));
            tags.append(&b);
            if hidden {
                if let Some(p) = b.parent() {
                    p.set_visible(false);
                }
            }
        };
        for (i, g) in genres.iter().enumerate() {
            add(&tags, g, i >= TAGS_SHOWN);
        }
        if genres.len() > TAGS_SHOWN {
            let more = gtk::Button::builder().label(format!("+{} more", genres.len() - TAGS_SHOWN)).build();
            more.add_css_class("small-link");
            let t = tags.clone();
            more.connect_clicked(move |b| {
                let mut i = 0;
                while let Some(child) = t.child_at_index(i) {
                    child.set_visible(true);
                    i += 1;
                }
                if let Some(p) = b.parent() {
                    p.set_visible(false);
                }
            });
            tags.append(&more);
        }
        info.append(&tags);
    }
    // Cover viewer (Komikku: tap cover → full size, save, share).
    let cover_click = gtk::GestureClick::new();
    let (c, url) = (ctx.clone(), s(&m["thumbnailUrl"]));
    cover_click.connect_released(move |_, _, _, _| cover_dialog(&c, &url));
    cover.add_controller(cover_click);
    cover.set_cursor_from_name(Some("pointer"));

    // ---- actions
    // Wraps on narrow windows instead of overflowing.
    let actions = gtk::FlowBox::builder().selection_mode(gtk::SelectionMode::None).column_spacing(6).row_spacing(6).max_children_per_line(10).margin_top(6).build();
    let in_lib = m["inLibrary"] == true;
    let fav = gtk::Button::builder().label(if in_lib { "In library" } else { "Add to library" }).build();
    // One primary per view (design system): "Continue / Start reading" is it.
    let (c2, r) = (ctx.clone(), reload.clone());
    fav.connect_clicked(move |_| { let r = r.clone(); crate::search::toggle_library(&c2, id, in_lib, move |_| r(false)) });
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
    let next_id = chapters.get(next).and_then(|c| c["id"].as_i64()).unwrap_or(0);
    resume.connect_clicked(move |_| reader::open(&c2, chapters::reader_open(&c2, &mm, next_id)));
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
    let dl = gio::Menu::new();
    for n in [1, 5, 10, 25] {
        dl.append(Some(&format!("Next {n} unread")), Some(&format!("details.dl-next{n}")));
    }
    dl.append(Some("All unread"), Some("details.dl-unread"));
    dl.append(Some("All"), Some("details.dl-all"));
    more.append_section(Some("Download"), &dl);
    let mark = gio::Menu::new();
    mark.append(Some("Mark all read"), Some("details.read-all"));
    mark.append(Some("Mark all unread"), Some("details.unread-all"));
    more.append_section(None, &mark);
    more.append(Some("Recommendations"), Some("details.recs"));
    more.append(Some(if merged_ids(m).is_empty() { "Merge with…" } else { "Unmerge" }), Some("details.merge"));
    more.append(Some("Edit info…"), Some("details.edit"));
    more.append(Some("Copy link"), Some("details.copy-link"));
    more.append(Some("Track…"), Some("details.track"));
    more.append(Some("Migrate to another source…"), Some("details.migrate"));
    if !s(&m["realUrl"]).is_empty() {
        more.append(Some("Open in browser"), Some("details.web"));
    }
    let group = gio::SimpleActionGroup::new();
    let ids = |pred: fn(&Value) -> bool| -> Vec<i64> { chapters.iter().filter(|c| pred(c)).filter_map(|c| c["id"].as_i64()).collect() };
    // Next N: unread, not downloaded, from the first unread chapter on (reading order, current filters).
    let next_n = |n: usize| -> Vec<i64> { chapters.iter().skip(next).filter(|c| c["isRead"] != true && c["isDownloaded"] != true).take(n).filter_map(|c| c["id"].as_i64()).collect() };
    let bulk: [(String, &'static str, Vec<i64>, Value); 8] = [
        ("dl-next1".into(), "mutation($ids:[Int!]!){enqueueChapterDownloads(input:{ids:$ids}){clientMutationId}}", next_n(1), json!(null)),
        ("dl-next5".into(), "mutation($ids:[Int!]!){enqueueChapterDownloads(input:{ids:$ids}){clientMutationId}}", next_n(5), json!(null)),
        ("dl-next10".into(), "mutation($ids:[Int!]!){enqueueChapterDownloads(input:{ids:$ids}){clientMutationId}}", next_n(10), json!(null)),
        ("dl-next25".into(), "mutation($ids:[Int!]!){enqueueChapterDownloads(input:{ids:$ids}){clientMutationId}}", next_n(25), json!(null)),
        ("dl-unread".into(), "mutation($ids:[Int!]!){enqueueChapterDownloads(input:{ids:$ids}){clientMutationId}}", ids(|c| c["isRead"] != true && c["isDownloaded"] != true), json!(null)),
        ("dl-all".into(), "mutation($ids:[Int!]!){enqueueChapterDownloads(input:{ids:$ids}){clientMutationId}}", ids(|c| c["isDownloaded"] != true), json!(null)),
        ("read-all".into(), "mutation($ids:[Int!]!,$p:UpdateChapterPatchInput!){updateChapters(input:{ids:$ids,patch:$p}){clientMutationId}}", ids(|_| true), json!({"isRead": true})),
        ("unread-all".into(), "mutation($ids:[Int!]!,$p:UpdateChapterPatchInput!){updateChapters(input:{ids:$ids,patch:$p}){clientMutationId}}", ids(|_| true), json!({"isRead": false, "lastPageRead": 0})),
    ];
    for (name, q, ids, patch) in bulk {
        let a = gio::SimpleAction::new(&name, None);
        let (c2, r) = (ctx.clone(), reload.clone());
        a.connect_activate(move |_, _| {
            if ids.is_empty() {
                return c2.toast("Nothing to do");
            }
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
    let a = gio::SimpleAction::new("merge", None);
    let (c2, mm, r) = (ctx.clone(), m.clone(), reload.clone());
    a.connect_activate(move |_, _| merge_dialog(&c2, &mm, r.clone()));
    group.add_action(&a);
    let a = gio::SimpleAction::new("recs", None);
    let (c2, mm) = (ctx.clone(), m.clone());
    a.connect_activate(move |_, _| recommendations(&c2, &mm));
    group.add_action(&a);
    let a = gio::SimpleAction::new("edit", None);
    let (c2, mm, r) = (ctx.clone(), m.clone(), reload.clone());
    a.connect_activate(move |_, _| edit_dialog(&c2, &mm, r.clone()));
    group.add_action(&a);
    let a = gio::SimpleAction::new("copy-link", None);
    let (c2, url) = (ctx.clone(), s(&m["realUrl"]));
    a.connect_activate(move |_, _| {
        c2.window.clipboard().set_text(&url);
        c2.toast(if url.is_empty() { "This source has no web link" } else { "Link copied" });
    });
    group.add_action(&a);
    let a = gio::SimpleAction::new("track", None);
    let (c2, mm, r) = (ctx.clone(), m.clone(), reload.clone());
    a.connect_activate(move |_, _| track_dialog(&c2, &mm, r.clone(), None));
    group.add_action(&a);
    let a = gio::SimpleAction::new("migrate", None);
    let (c2, mm) = (ctx.clone(), m.clone());
    a.connect_activate(move |_, _| migrate_dialog(&c2, &mm));
    group.add_action(&a);
    let a = gio::SimpleAction::new("web", None);
    let (url, win) = (s(&m["realUrl"]), ctx.window.clone());
    a.connect_activate(move |_, _| gtk::UriLauncher::new(&url).launch(Some(&win), gio::Cancellable::NONE, |_| ()));
    group.add_action(&a);
    content.insert_action_group("details", Some(&group));
    actions.append(&gtk::MenuButton::builder().icon_name("view-more-symbolic").tooltip_text("More actions").menu_model(&more).build());
    // FlowBox stretches children to its column width; keep buttons their natural size.
    let mut child = actions.first_child();
    while let Some(c) = child {
        c.set_halign(gtk::Align::Start);
        child = c.next_sibling();
    }
    info.append(&actions);
    top.append(&info);
    // Narrow pages: cover above the info instead of beside it (see `layout` in open()).
    cover.set_halign(gtk::Align::Start);
    layout.bind_property("orientation", &top, "orientation").sync_create().build();
    content.append(&top);

    let desc = crate::field_of(m, "description");
    if !desc.is_empty() {
        // Collapsed to a 3-line preview so the chapter list stays in view; "More" shows it all. Pango's line limit is
        // per paragraph, so the preview is the text flattened to one paragraph.
        let full = tidy_description(&desc);
        let preview = full.split_whitespace().collect::<Vec<_>>().join(" ");
        let long = preview.chars().count() > 280 || full.lines().count() > 3;
        let d = gtk::Label::builder().label(if long { &preview } else { &full }).wrap(true).xalign(0.0).selectable(true).build();
        d.add_css_class("description");
        if long {
            d.set_lines(3);
            d.set_ellipsize(gtk::pango::EllipsizeMode::End);
            let more = gtk::Button::builder().label("More").halign(gtk::Align::Start).build();
            more.add_css_class("flat");
            more.add_css_class("small-link");
            let dd = d.clone();
            more.connect_clicked(move |b| {
                let open = dd.ellipsize() == gtk::pango::EllipsizeMode::End;
                dd.set_ellipsize(if open { gtk::pango::EllipsizeMode::None } else { gtk::pango::EllipsizeMode::End });
                dd.set_label(if open { &full } else { &preview });
                b.set_label(if open { "Less" } else { "More" });
            });
            let bx = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).build();
            bx.append(&d);
            bx.append(&more);
            content.append(&bx);
        } else {
            content.append(&d);
        }
    }

    // ---- tracking: edit status / score / progress on the tracker (AniList…) straight from here
    tracking_panel(ctx, content, m, &arr(&extra["trackers"]["nodes"]), reload.clone());

    // ---- chapters
    bottom.set_revealed(false);
    let head = crate::wrap_bar(6);
    let total = arr(&m["chapters"]["nodes"]).len();
    let count = if chapters.len() == total { format!("{total} chapters") } else { format!("{} of {total} chapters", chapters.len()) };
    let heading = gtk::Label::builder().label(count).xalign(0.0).hexpand(true).build();
    heading.add_css_class("heading");
    head.append(&heading);
    let order = gtk::Button::builder().label(if view.desc { "Newest first ↓" } else { "Oldest first ↑" }).tooltip_text("Reverse chapter order").build();
    order.add_css_class("flat");
    let (c2, rl, desc) = (ctx.clone(), reload.clone(), view.desc);
    order.connect_clicked(move |_| mutate(&c2, "mutation($i:Int!,$v:String!){setMangaMeta(input:{meta:{mangaId:$i,key:\"md.sort.dir\",value:$v}}){clientMutationId}}", json!({"i": id, "v": if desc { "asc" } else { "desc" }}), { let rl = rl.clone(); move || rl(false) }));
    head.append(&order);
    let select = gtk::ToggleButton::builder().icon_name("selection-mode-symbolic").tooltip_text("Select chapters").build();
    select.update_property(&[gtk::accessible::Property::Label("Select chapters")]);
    head.append(&select);
    let active = view.active(m);
    let filter = gtk::Button::builder().label(if active > 0 { format!("Filter & sort · {active}") } else { "Filter & sort".into() }).tooltip_text("Filter by scanlator, read, downloaded or bookmarked; sort; chapter titles").build();
    if active > 0 {
        filter.add_css_class("accent");
    }
    let (c2, mm, rl) = (ctx.clone(), m.clone(), reload.clone());
    filter.connect_clicked(move |_| chapters::dialog(&c2, &mm, rl.clone()));
    // Dev hook (see main.rs debug_hooks): MD_CHAPTER_DIALOG=1 opens this dialog once.
    #[cfg(debug_assertions)]
    {
        static SHOWN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if std::env::var_os("MD_CHAPTER_DIALOG").is_some() && !SHOWN.swap(true, std::sync::atomic::Ordering::Relaxed) {
            chapters::dialog(ctx, m, reload.clone());
        }
    }
    head.append(&filter);
    content.append(&head);
    if chapters.is_empty() && total > 0 {
        let l = gtk::Label::builder().label("No chapters match the filters").margin_top(12).build();
        l.add_css_class("dim-label");
        content.append(&l);
    }

    // Selection mode: checkboxes on rows + a bottom bar of bulk actions. Any action reloads, which ends it.
    let checks: Rc<std::cell::RefCell<Vec<(i64, gtk::CheckButton)>>> = Rc::default();
    let selected = gtk::Label::new(Some("0 selected"));
    let picked = { let checks = checks.clone(); move || -> Vec<i64> { checks.borrow().iter().filter(|(_, cb)| cb.is_active()).map(|(id, _)| *id).collect() } };
    let bar = gtk::Box::builder().spacing(6).build();
    let tool = |icon: &str, tip: &str| {
        let b = gtk::Button::builder().icon_name(icon).tooltip_text(tip).build();
        b.update_property(&[gtk::accessible::Property::Label(tip)]);
        b.add_css_class("flat");
        bar.append(&b);
        b
    };
    let (all, invert, range) = (tool("edit-select-all-symbolic", "Select all"), tool("object-flip-horizontal-symbolic", "Invert selection"), tool("format-justify-fill-symbolic", "Select everything between the first and last selected"));
    bar.append(&gtk::Separator::new(gtk::Orientation::Vertical));
    bar.append(&selected);
    bar.append(&gtk::Separator::new(gtk::Orientation::Vertical));
    let upd = "mutation($ids:[Int!]!,$p:UpdateChapterPatchInput!){updateChapters(input:{ids:$ids,patch:$p}){clientMutationId}}";
    let sel_actions: [(&str, &str, &'static str, Value); 7] = [
        ("checkbox-checked-symbolic", "Mark read", upd, json!({"isRead": true})),
        ("checkbox-symbolic", "Mark unread", upd, json!({"isRead": false, "lastPageRead": 0})),
        ("starred-symbolic", "Bookmark", upd, json!({"isBookmarked": true})),
        ("non-starred-symbolic", "Remove bookmark", upd, json!({"isBookmarked": false})),
        ("folder-download-symbolic", "Download", "mutation($ids:[Int!]!){enqueueChapterDownloads(input:{ids:$ids}){clientMutationId}}", json!(null)),
        ("user-trash-symbolic", "Delete downloads", "mutation($ids:[Int!]!){deleteDownloadedChapters(input:{ids:$ids}){clientMutationId}}", json!(null)),
        ("go-previous-symbolic", "Mark previous as read", upd, json!({"isRead": true})),
    ];
    for (icon, tip, q, patch) in sel_actions {
        let b = tool(icon, tip);
        let (c2, rl, picked, chs) = (ctx.clone(), reload.clone(), picked.clone(), chapters.clone());
        b.connect_clicked(move |_| {
            let mut ids = picked();
            if tip == "Mark previous as read" {
                // Everything before the earliest selected chapter in reading order.
                let first = chs.iter().position(|c| c["id"].as_i64().is_some_and(|i| ids.contains(&i)));
                ids = first.map_or(vec![], |f| chs[..f].iter().filter(|c| c["isRead"] != true).filter_map(|c| c["id"].as_i64()).collect());
            }
            if ids.is_empty() {
                return c2.toast("Nothing to do");
            }
            let (rl, c3, n, patch) = (rl.clone(), c2.clone(), ids.len(), patch.clone());
            let run = move || {
                if tip == "Delete downloads" {
                    for i in &ids {
                        let _ = std::fs::remove_file(cache_dir().join("chapters").join(format!("{i}.cbz")));
                    }
                }
                let vars = if patch.is_null() { json!({"ids": ids}) } else { json!({"ids": ids, "p": patch}) };
                let (rl, c4) = (rl.clone(), c3.clone());
                c3.run(move |c| {
                    c.gql(q, vars)?;
                    if q.contains("enqueue") {
                        let _ = c.gql("mutation{startDownloader(input:{}){clientMutationId}}", json!({}));
                    } else if q == upd {
                        c.track_progress(id)?;
                    }
                    Ok(())
                }, move |_| { c4.toast(tip.to_string()); rl(false) });
            };
            if tip == "Delete downloads" {
                crate::confirm(&c2, &format!("Delete {n} downloaded chapter{}?", if n == 1 { "" } else { "s" }), "The files are removed from this computer. You can download them again.", "Delete", run);
            } else {
                run();
            }
        });
    }
    // Scrolls rather than forcing a minimum window width (a hidden revealer still reserves its width).
    bottom.set_center_widget(Some(&gtk::ScrolledWindow::builder().child(&bar).vscrollbar_policy(gtk::PolicyType::Never).propagate_natural_width(true).build()));
    let count_selected = { let (picked, selected) = (picked.clone(), selected.clone()); Rc::new(move || selected.set_label(&format!("{} selected", picked().len()))) };
    let c2 = checks.clone();
    all.connect_clicked(move |_| c2.borrow().iter().for_each(|(_, cb)| cb.set_active(true)));
    let c2 = checks.clone();
    invert.connect_clicked(move |_| c2.borrow().iter().for_each(|(_, cb)| cb.set_active(!cb.is_active())));
    let c2 = checks.clone();
    range.connect_clicked(move |_| {
        let v = c2.borrow();
        let on: Vec<usize> = v.iter().enumerate().filter(|(_, (_, cb))| cb.is_active()).map(|(i, _)| i).collect();
        if let (Some(&a), Some(&b)) = (on.first(), on.last()) {
            v[a..=b].iter().for_each(|(_, cb)| cb.set_active(true));
        }
    });
    let (c2, bottom2) = (checks.clone(), bottom.clone());
    select.connect_toggled(move |b| {
        let on = b.is_active();
        bottom2.set_revealed(on);
        for (_, cb) in c2.borrow().iter() {
            cb.set_visible(on);
            if !on {
                cb.set_active(false);
            }
        }
    });

    let list = boxed_list();
    let has_zathura = zathura().is_some();
    let ordered: Vec<(usize, &Value)> = if view.desc { chapters.iter().enumerate().rev().collect() } else { chapters.iter().enumerate().collect() };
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
        let reading = !read && lp > 0;
        if c["isBookmarked"] == true {
            sub.push("Bookmarked".into());
        }
        // Quiet Atelier chapter row: number column, read rows drop to Text 2, the one in progress takes
        // accent-soft and an italic folio so the reader finds their place at a glance.
        let r = row(&chapters::title(&view, c), &sub.join(" · "));
        r.set_activatable(true);
        r.add_css_class("chapter");
        r.add_css_class(if read { "read" } else if reading { "reading" } else { "unread" });
        let cb = gtk::CheckButton::builder().visible(false).valign(gtk::Align::Center).build();
        let cs = count_selected.clone();
        cb.connect_toggled(move |_| cs());
        r.add_prefix(&cb);
        if let Some(n) = c["chapterNumber"].as_f64().filter(|n| *n >= 0.0) {
            let num = gtk::Label::builder().label(format!("{n}")).xalign(0.0).valign(gtk::Align::Center).build();
            num.add_css_class("chapter-num");
            r.add_prefix(&num);
        }
        if reading {
            let folio = gtk::Label::builder().label(match c["pageCount"].as_i64().filter(|n| *n > 0) { Some(n) => format!("p. {} / {n}", lp + 1), None => format!("p. {}", lp + 1) }).valign(gtk::Align::Center).build();
            folio.add_css_class("folio");
            r.add_suffix(&folio);
        }
        checks.borrow_mut().push((cid, cb.clone()));
        let (c2, mm, sel) = (ctx.clone(), m.clone(), select.clone());
        r.connect_activated(move |_| if sel.is_active() { cb.set_active(!cb.is_active()) } else { reader::open(&c2, chapters::reader_open(&c2, &mm, cid)) });

        if downloaded {
            r.add_suffix(&gtk::Image::builder().icon_name("object-select-symbolic").tooltip_text("Downloaded").css_classes(["done"]).build());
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
        if idx > 0 {
            menu.append(Some("Mark previous as read"), Some("ch.prev-read"));
        }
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
        let (c2, rl) = (ctx.clone(), reload.clone());
        let prev: Vec<i64> = chapters[..idx].iter().filter(|c| c["isRead"] != true).filter_map(|c| c["id"].as_i64()).collect();
        add("prev-read", Box::new(move || {
            let (rl, prev) = (rl.clone(), prev.clone());
            c2.run(move |c| {
                c.gql("mutation($ids:[Int!]!){updateChapters(input:{ids:$ids,patch:{isRead:true}}){clientMutationId}}", json!({"ids": prev}))?;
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
            let (c3, rl) = (c2.clone(), rl.clone());
            crate::confirm(&c2, "Delete this download?", "The file is removed from this computer. You can download it again.", "Delete", move || {
                let _ = std::fs::remove_file(cache_dir().join("chapters").join(format!("{cid}.cbz")));
                mutate(&c3, "mutation($i:Int!){deleteDownloadedChapter(input:{id:$i}){clientMutationId}}", json!({"i": cid}), { let rl = rl.clone(); move || rl(false) })
            })
        }));
        r.insert_action_group("ch", Some(&g));
        let mb = gtk::MenuButton::builder().icon_name("view-more-symbolic").tooltip_text("Chapter actions").menu_model(&menu).valign(gtk::Align::Center).build();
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
    heading.add_css_class("eyebrow");
    content.append(&heading);
    let list = boxed_list();
    let update = |ctx: &Ctx, record: i64, field: &'static str, value: Value| {
        let c = ctx.clone();
        ctx.run(
            move |cl| cl.gql(&format!("mutation($r:Int!,$v:{}){{updateTrack(input:{{recordId:$r,{field}:$v}}){{trackRecord{{id}}}}}}", match field { "status" => "Int", "lastChapterRead" => "Float", "startDate" | "finishDate" => "LongString", "private" => "Boolean", _ => "String" }), json!({"r": record, "v": value})),
            move |_| c.toast("Tracker updated"),
        );
    };
    for t in &records {
        let rid = t["id"].as_i64().unwrap_or(0);
        let tracker = &t["tracker"];
        let exp = adw::ExpanderRow::builder().title(format!("{} — {}", s(&tracker["name"]), s(&t["title"]))).use_markup(false).expanded(false).build();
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

        // Komikku start / finish dates (ms since epoch; 0 = unset).
        for (field, title) in [("startDate", "Started reading"), ("finishDate", "Finished reading")] {
            let ms = s(&t[field]).parse::<i64>().unwrap_or(0);
            let text = if ms > 0 { glib::DateTime::from_unix_local(ms / 1000).ok().and_then(|d| d.format("%Y-%m-%d").ok()).map(|g| g.to_string()).unwrap_or_default() } else { String::new() };
            let e = adw::EntryRow::builder().title(format!("{title} (YYYY-MM-DD, empty = unset)")).text(text).show_apply_button(true).build();
            let c = ctx.clone();
            e.connect_apply(move |e| {
                let txt = e.text().trim().to_string();
                let parts: Vec<i32> = txt.split('-').filter_map(|x| x.parse().ok()).collect();
                let ms = match parts[..] {
                    [y, m, d] => match glib::DateTime::from_local(y, m, d, 0, 0, 0.0) {
                        Ok(dt) => dt.to_unix() * 1000,
                        Err(_) => return c.toast("Invalid date"),
                    },
                    _ if txt.is_empty() => 0,
                    _ => return c.toast("Use YYYY-MM-DD"),
                };
                update(&c, rid, field, json!(ms.to_string()));
            });
            exp.add_row(&e);
        }
        let private = adw::SwitchRow::builder().title("Private").subtitle("Hide this entry on the tracker profile (if supported)").active(t["private"] == true).build();
        let c = ctx.clone();
        private.connect_active_notify(move |r| update(&c, rid, "private", json!(r.is_active())));
        exp.add_row(&private);

        let links = adw::ActionRow::builder().title("Tracker entry").build();
        let url = s(&t["remoteUrl"]);
        if !url.is_empty() {
            let open = gtk::Button::builder().label("Open").valign(gtk::Align::Center).build();
            let win = ctx.window.clone();
            open.connect_clicked(move |_| gtk::UriLauncher::new(&url).launch(Some(&win), gio::Cancellable::NONE, |_| ()));
            links.add_suffix(&open);
        }
        let refresh = gtk::Button::builder().icon_name("view-refresh-symbolic").tooltip_text("Refresh from tracker").valign(gtk::Align::Center).build();
        let (c, rl) = (ctx.clone(), reload.clone());
        refresh.connect_clicked(move |_| {
            let rl = rl.clone();
            mutate(&c, "mutation($r:Int!){fetchTrack(input:{recordId:$r}){clientMutationId}}", json!({"r": rid}), move || rl(false));
        });
        links.add_suffix(&refresh);
        let stop = gtk::Button::builder().icon_name("user-trash-symbolic").tooltip_text("Stop tracking").valign(gtk::Align::Center).build();
        stop.update_property(&[gtk::accessible::Property::Label("Stop tracking")]);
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

/// Migrate a series by id (Updates → update errors).
pub fn migrate_by_id(ctx: &Ctx, manga_id: i64) {
    let c2 = ctx.clone();
    ctx.run(move |c| Ok(c.gql(Q, json!({"i": manga_id}))?["manga"].take()), move |m| migrate_dialog(&c2, &m));
}

/// Komikku-style migration: global search for this title (its language preselected), pick the target.
fn migrate_dialog(ctx: &Ctx, m: &Value) {
    let dialog = adw::Dialog::builder().title(format!("Migrate “{}”", s(&m["title"]))).content_width(900).content_height(720).build();
    let (c2, d2, mm) = (ctx.clone(), dialog.clone(), m.clone());
    let pick: crate::search::Pick = Rc::new(move |t: &Value, src: &Value| {
        let new_id = t["id"].as_i64().unwrap_or(0);
        if new_id == mm["id"].as_i64().unwrap_or(-1) {
            return c2.toast("That's this entry — pick one from another source");
        }
        confirm_migrate(&c2, &d2, &mm, new_id, &format!("{} ({})", s(&t["title"]), crate::search::label(src)));
    });
    let (w, _) = crate::search::global(ctx, Some(pick), &s(&m["title"]), Some(s(&m["source"]["lang"])));
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&adw::HeaderBar::new());
    tv.set_content(Some(&w));
    dialog.set_child(Some(&tv));
    dialog.present(Some(&ctx.window));
}

/// What to carry over (Komikku's "choose data to transfer").
#[derive(Clone, Copy)]
pub struct Transfer {
    pub chapters: bool,
    pub categories: bool,
    pub tracking: bool,
    pub settings: bool,
}

/// Bulk migration step: load `old_id` and migrate it onto `new_id`.
pub fn migrate_entry(c: &crate::backend::Client, old_id: i64, new_id: i64, t: Transfer, keep_old: bool) -> crate::backend::Result<()> {
    let old = c.gql(Q, json!({"i": old_id}))?["manga"].take();
    migrate(c, &old, new_id, t, keep_old)
}

fn confirm_migrate(ctx: &Ctx, picker: &adw::Dialog, old: &Value, new_id: i64, title: &str) {
    let ask = adw::AlertDialog::new(Some("Migrate"), Some(&format!("Move to “{title}”.\nMigrate removes the current entry from the library; Copy keeps both. Downloads are not moved.")));
    let opts = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
    let check = |label: &str| {
        let c = gtk::CheckButton::builder().label(label).active(true).build();
        opts.append(&c);
        c
    };
    let (ch, cat, tr, set) = (check("Chapters (read, bookmarks, progress)"), check("Categories"), check("Tracking"), check("Series settings (mode, filters, sort)"));
    ask.set_extra_child(Some(&opts));
    ask.add_responses(&[("cancel", "Cancel"), ("copy", "Copy"), ("migrate", "Migrate")]);
    ask.set_response_appearance("migrate", adw::ResponseAppearance::Suggested);
    ask.set_default_response(Some("migrate"));
    let (ctx2, picker, old) = (ctx.clone(), picker.clone(), old.clone());
    ask.connect_response(None, move |_, r| {
        if r == "cancel" {
            return;
        }
        let keep_old = r == "copy";
        let t = Transfer { chapters: ch.is_active(), categories: cat.is_active(), tracking: tr.is_active(), settings: set.is_active() };
        let (ctx3, picker, old) = (ctx2.clone(), picker.clone(), old.clone());
        ctx2.toast("Migrating…");
        ctx2.run(move |c| migrate(&c, &old, new_id, t, keep_old), move |_| {
            picker.close();
            ctx3.nav.pop();
            open(&ctx3, new_id);
            ctx3.toast(if keep_old { "Copied" } else { "Migrated" });
        });
    });
    ask.present(Some(&ctx.window));
}

/// Chapter ids in `to` whose number satisfies `pick`. Matching is by chapter number: ids differ across sources.
fn matching(to: &[Value], pick: impl Fn(f64) -> bool) -> Vec<i64> {
    to.iter().filter(|c| c["chapterNumber"].as_f64().is_some_and(|n| n >= 0.0 && pick(n))).filter_map(|c| c["id"].as_i64()).collect()
}

/// Copy library state from `old` (a details `Q` result) onto manga `new_id`; drop `old` from the library unless `keep_old`.
fn migrate(c: &crate::backend::Client, old: &Value, new_id: i64, t: Transfer, keep_old: bool) -> crate::backend::Result<()> {
    let chapters = "mutation($i:Int!){fetchMangaAndChapters(input:{id:$i,fetchManga:true,fetchChapters:true}){chapters{id chapterNumber}}}";
    let to = arr(&c.gql(chapters, json!({"i": new_id}))?["fetchMangaAndChapters"]["chapters"]);
    let from = arr(&old["chapters"]["nodes"]);
    let num = |c: &Value| c["chapterNumber"].as_f64().unwrap_or(-1.0);
    let upd = "mutation($ids:[Int!]!,$p:UpdateChapterPatchInput!){updateChapters(input:{ids:$ids,patch:$p}){clientMutationId}}";
    if t.chapters {
        // Read up to the furthest chapter read on the old source (gaps there are usually duplicates, not unread chapters).
        let read_max = from.iter().filter(|c| c["isRead"] == true).map(num).fold(-1.0, f64::max);
        let read = matching(&to, |n| n <= read_max);
        if !read.is_empty() {
            c.gql(upd, json!({"ids": read, "p": {"isRead": true}}))?;
        }
        let marks: Vec<f64> = from.iter().filter(|c| c["isBookmarked"] == true).map(num).collect();
        let marked = matching(&to, |n| marks.contains(&n));
        if !marked.is_empty() {
            c.gql(upd, json!({"ids": marked, "p": {"isBookmarked": true}}))?;
        }
        // Page progress of a half-read chapter (page counts can differ between sources; close enough to resume).
        for ch in from.iter().filter(|c| c["isRead"] != true && c["lastPageRead"].as_i64().unwrap_or(0) > 0 && num(c) > read_max) {
            let n = num(ch);
            for id in matching(&to, |x| x == n) {
                c.gql("mutation($i:Int!,$p:Int!){updateChapter(input:{id:$i,patch:{lastPageRead:$p}}){clientMutationId}}", json!({"i": id, "p": ch["lastPageRead"]}))?;
            }
        }
    }
    let cats: Vec<i64> = arr(&old["categories"]["nodes"]).iter().filter_map(|x| x["id"].as_i64()).collect();
    if t.categories && !cats.is_empty() {
        c.gql("mutation($i:Int!,$p:UpdateMangaCategoriesPatchInput!){updateMangaCategories(input:{id:$i,patch:$p}){clientMutationId}}", json!({"i": new_id, "p": {"addToCategories": cats}}))?;
    }
    if t.settings {
        // Scanlator names rarely match across sources; a stale filter is ignored anyway, but don't carry it.
        for m in arr(&old["meta"]).into_iter().filter(|m| m["key"] != chapters::SCANLATORS) {
            c.gql("mutation($i:Int!,$k:String!,$v:String!){setMangaMeta(input:{meta:{mangaId:$i,key:$k,value:$v}}){clientMutationId}}", json!({"i": new_id, "k": m["key"], "v": m["value"]}))?;
        }
    }
    if t.tracking {
        for tr in arr(&old["trackRecords"]["nodes"]) {
            // Best effort: a tracker that's logged out shouldn't block the move.
            let _ = c.gql("mutation($m:Int!,$t:Int!,$r:LongString!){bindTrack(input:{mangaId:$m,trackerId:$t,remoteId:$r}){clientMutationId}}", json!({"m": new_id, "t": tr["tracker"]["id"], "r": tr["remoteId"]}));
        }
    }
    c.gql("mutation($i:Int!){updateManga(input:{id:$i,patch:{inLibrary:true}}){clientMutationId}}", json!({"i": new_id}))?;
    if !keep_old {
        c.gql("mutation($i:Int!){updateManga(input:{id:$i,patch:{inLibrary:false}}){clientMutationId}}", json!({"i": old["id"]}))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_by_number() {
        let to = [json!({"id": 9, "chapterNumber": 1.0}), json!({"id": 8, "chapterNumber": 2.5}), json!({"id": 7, "chapterNumber": -1.0})];
        assert_eq!(matching(&to, |n| n <= 2.0), [9]);
        assert_eq!(matching(&to, |n| n == 2.5), [8]);
    }
}

const TAGS_SHOWN: usize = 8;

/// Source descriptions often carry markdown links and runs of blank lines: "[MAL](https://…)" → "MAL",
/// at most one blank line between paragraphs, trailing spaces trimmed.
fn tidy_description(d: &str) -> String {
    let mut out = String::new();
    let mut rest = d;
    while let Some(i) = rest.find('[') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        match (tail.find("]("), tail.find(')')) {
            (Some(m), Some(e)) if m < e && !tail[1..m].contains('\n') => {
                out.push_str(&tail[1..m]);
                rest = &tail[e + 1..];
            }
            _ => {
                out.push('[');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    let mut lines: Vec<&str> = vec![];
    for l in out.lines().map(str::trim_end) {
        if !(l.is_empty() && lines.last().is_none_or(|p| p.is_empty())) {
            lines.push(l);
        }
    }
    lines.join("\n").trim().to_string()
}

/// Tidy source tags: "theme:martial_arts" → "Martial arts", drop case-insensitive duplicates, keep order.
fn clean_tags(tags: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    tags.into_iter()
        .map(|t| {
            let t = t.rsplit(':').next().unwrap_or(&t).replace('_', " ").trim().to_string();
            let mut c = t.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        })
        .filter(|t| !t.is_empty() && seen.insert(t.to_lowercase()))
        .collect()
}

/// Genres, preferring the user's edit (comma-separated in `md.edit.genre`).
fn genres_of(m: &Value) -> Vec<String> {
    match arr(&m["meta"]).iter().find(|x| x["key"] == "md.edit.genre") {
        Some(e) => s(&e["value"]).split(',').map(|g| g.trim().to_string()).filter(|g| !g.is_empty()).collect(),
        None => arr(&m["genre"]).iter().map(s).collect(),
    }
}

pub fn cover_dialog(ctx: &Ctx, url: &str) {
    let pic = gtk::Picture::builder().can_shrink(true).content_fit(gtk::ContentFit::Contain).vexpand(true).build();
    load_cover(ctx, url, &pic, None); // Save and Copy need the original
    let save = gtk::Button::builder().label("Save…").build();
    let copy = gtk::Button::builder().label("Copy").build();
    let header = adw::HeaderBar::new();
    header.pack_start(&save);
    header.pack_start(&copy);
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&header);
    tv.set_content(Some(&pic));
    let d = adw::Dialog::builder().title("Cover").content_width(600).content_height(800).child(&tv).build();
    let (c, p) = (ctx.clone(), pic.clone());
    copy.connect_clicked(move |_| {
        if let Some(t) = p.paintable().and_downcast::<gdk::Texture>() {
            c.window.clipboard().set_texture(&t);
            c.toast("Cover copied");
        }
    });
    let (c, p) = (ctx.clone(), pic.clone());
    save.connect_clicked(move |_| {
        let Some(t) = p.paintable().and_downcast::<gdk::Texture>() else { return };
        let c2 = c.clone();
        gtk::FileDialog::builder().initial_name("cover.png").build().save(Some(&c.window), gio::Cancellable::NONE, move |r| {
            if let Some(path) = r.ok().and_then(|f| f.path()) {
                match t.save_to_png(&path) {
                    Ok(()) => c2.toast(format!("Saved {}", path.display())),
                    Err(e) => c2.toast(format!("Save failed: {e}")),
                }
            }
        });
    });
    d.present(Some(&ctx.window));
}

const STATUSES: [(&str, &str); 7] = [("UNKNOWN", "Unknown"), ("ONGOING", "Ongoing"), ("COMPLETED", "Completed"), ("LICENSED", "Licensed"), ("PUBLISHING_FINISHED", "Publishing finished"), ("CANCELLED", "Cancelled"), ("ON_HIATUS", "On hiatus")];

/// Komikku "Edit info": local overrides stored as manga meta `md.edit.<field>`; empty restores the source value.
pub fn edit_dialog(ctx: &Ctx, m: &Value, reload: Rc<dyn Fn(bool)>) {
    let id = m["id"].as_i64().unwrap_or(0);
    let g = adw::PreferencesGroup::builder().margin_start(12).margin_end(12).margin_bottom(12).description("Empty fields fall back to what the source provides.").build();
    let edited = |k: &str| arr(&m["meta"]).iter().find(|x| x["key"] == format!("md.edit.{k}")).map(|x| s(&x["value"])).unwrap_or_default();
    let mut entries = vec![];
    for (k, label) in [("title", "Title"), ("author", "Author"), ("artist", "Artist"), ("genre", "Genres (comma-separated)")] {
        let e = adw::EntryRow::builder().title(format!("{label} — source: {}", if k == "genre" { arr(&m["genre"]).iter().map(s).collect::<Vec<_>>().join(", ") } else { s(&m[k]) })).text(edited(k)).build();
        g.add(&e);
        entries.push((k, e));
    }
    let status = adw::ComboRow::builder().title("Status").model(&gtk::StringList::new(&std::iter::once("Source value").chain(STATUSES.iter().map(|x| x.1)).collect::<Vec<_>>())).build();
    status.set_selected(STATUSES.iter().position(|x| x.0 == edited("status")).map_or(0, |i| i as u32 + 1));
    g.add(&status);
    let desc = gtk::TextView::builder().wrap_mode(gtk::WrapMode::WordChar).height_request(140).top_margin(6).bottom_margin(6).left_margin(6).right_margin(6).build();
    desc.buffer().set_text(&edited("description"));
    let desc_title = gtk::Label::builder().label("Description (empty = source)").xalign(0.0).margin_top(12).build();
    let save = gtk::Button::builder().label("Save").margin_top(12).build();
    save.add_css_class("suggested-action");
    let reset = gtk::Button::builder().label("Reset all to source").margin_top(6).build();
    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
    body.append(&g);
    for w in [desc_title.upcast_ref::<gtk::Widget>(), gtk::ScrolledWindow::builder().child(&desc).min_content_height(140).build().upcast_ref(), save.upcast_ref(), reset.upcast_ref()] {
        w.set_margin_start(12);
        w.set_margin_end(12);
        body.append(w);
    }
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&adw::HeaderBar::new());
    tv.set_content(Some(&gtk::ScrolledWindow::builder().child(&body).propagate_natural_height(true).build()));
    let d = adw::Dialog::builder().title("Edit info").content_width(560).child(&tv).build();
    let apply = {
        let (ctx, d, reload) = (ctx.clone(), d.clone(), reload.clone());
        move |vals: Vec<(&'static str, String)>| {
            let (d, reload) = (d.clone(), reload.clone());
            ctx.run(
                move |c| {
                    for (k, v) in vals {
                        let key = format!("md.edit.{k}");
                        if v.trim().is_empty() {
                            c.gql("mutation($i:Int!,$k:String!){deleteMangaMeta(input:{mangaId:$i,key:$k}){clientMutationId}}", json!({"i": id, "k": key}))?;
                        } else {
                            c.gql("mutation($i:Int!,$k:String!,$v:String!){setMangaMeta(input:{meta:{mangaId:$i,key:$k,value:$v}}){clientMutationId}}", json!({"i": id, "k": key, "v": v.trim()}))?;
                        }
                    }
                    Ok(())
                },
                move |_| {
                    d.close();
                    reload(false)
                },
            );
        }
    };
    let ap = apply.clone();
    save.connect_clicked(move |_| {
        let mut vals: Vec<(&'static str, String)> = entries.iter().map(|(k, e)| (*k, e.text().to_string())).collect();
        vals.push(("status", status.selected().checked_sub(1).map(|i| STATUSES[i as usize].0.to_string()).unwrap_or_default()));
        let b = desc.buffer();
        vals.push(("description", b.text(&b.start_iter(), &b.end_iter(), false).to_string()));
        ap(vals)
    });
    reset.connect_clicked(move |_| apply(["title", "author", "artist", "genre", "status", "description"].iter().map(|k| (*k, String::new())).collect()));
    d.present(Some(&ctx.window));
}

/// SY/Komikku recommendations from AniList: the tracked AniList entry if there is one, else a title search.
/// Sends only the title (or AniList id) to graphql.anilist.co, and only when the user opens this page.
pub fn recommendations(ctx: &Ctx, m: &Value) {
    let list = boxed_list();
    let status = gtk::Label::builder().label("Asking AniList…").xalign(0.0).build();
    status.add_css_class("dim-label");
    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
    body.append(&status);
    body.append(&list);
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&adw::HeaderBar::new());
    tv.set_content(Some(&crate::column(&body)));
    ctx.nav.push(&adw::NavigationPage::builder().title(format!("Like {}", crate::title_of(m))).child(&tv).build());
    let anilist_id = arr(&m["trackRecords"]["nodes"]).iter().find(|t| s(&t["tracker"]["name"]) == "AniList").and_then(|t| s(&t["remoteId"]).parse::<i64>().ok());
    let (title, lang, c2) = (crate::title_of(m), s(&m["source"]["lang"]), ctx.clone());
    ctx.run_or(
        move |_| {
            let (arg, var) = match anilist_id { Some(id) => ("id:$v", json!(id)), None => ("search:$v", json!(title)) };
            let q = format!("query($v:{}){{Media({arg},type:MANGA){{title{{romaji}} recommendations(sort:RATING_DESC,perPage:30){{nodes{{rating mediaRecommendation{{title{{romaji english}} coverImage{{medium}} format status}}}}}}}}}}", if anilist_id.is_some() { "Int" } else { "String" });
            let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(std::time::Duration::from_secs(20))).build().into();
            let v: Value = agent.post("https://graphql.anilist.co").send_json(json!({"query": q, "variables": {"v": var}}))?.body_mut().read_json()?;
            if let Some(e) = v["errors"].get(0) {
                return Err(s(&e["message"]).into());
            }
            Ok(v["data"]["Media"].clone())
        },
        move |media| {
            let recs = arr(&media["recommendations"]["nodes"]);
            status.set_text(&format!("{} recommendation(s) for \"{}\" on AniList. Pick one to search your sources.", recs.len(), s(&media["title"]["romaji"])));
            for r in recs {
                let mr = &r["mediaRecommendation"];
                let name = [s(&mr["title"]["english"]), s(&mr["title"]["romaji"])].into_iter().find(|x| !x.is_empty()).unwrap_or_default();
                let row = crate::row(&name, &format!("{} · {} · +{}", s(&mr["format"]).to_lowercase(), s(&mr["status"]).to_lowercase().replace('_', " "), s(&r["rating"])));
                let pic = crate::thumb(&c2, &s(&mr["coverImage"]["medium"]), 46, 64, gtk::ContentFit::Cover);
                row.add_prefix(&pic);
                row.set_activatable(true);
                let (c, lang) = (c2.clone(), lang.clone());
                row.connect_activated(move |_| {
                    let (w, run) = crate::search::global(&c, None, &name, Some(lang.clone()));
                    let tv = adw::ToolbarView::new();
                    tv.add_top_bar(&adw::HeaderBar::new());
                    tv.set_content(Some(&w));
                    c.nav.push(&adw::NavigationPage::builder().title(format!("Search: {name}")).child(&tv).build());
                    run(&name);
                });
                list.append(&row);
            }
        },
        |_| (),
    );
}

/// SY/Komikku "merge": entries from different sources shown as one. Suwayomi has no merge API, so each member keeps
/// the group as manga meta `md.merged` (JSON id list); the lowest id is the one the library shows.
const MERGED: &str = "md.merged";

pub fn merged_ids(m: &Value) -> Vec<i64> {
    arr(&m["meta"]).iter().find(|x| x["key"] == MERGED).and_then(|x| serde_json::from_str(&s(&x["value"])).ok()).unwrap_or_default()
}

/// Append the other members' chapters, scanlator prefixed with their source so the scanlator filter can pick sources.
/// ponytail: library unread counts stay per entry; sum them in the library query if that matters.
fn merge_chapters(c: &crate::backend::Client, m: &mut Value, online: bool) -> crate::backend::Result<()> {
    let me = m["id"].as_i64().unwrap_or(0);
    for id in merged_ids(m).into_iter().filter(|&i| i != me) {
        if online {
            let _ = c.gql("mutation($i:Int!){fetchMangaAndChapters(input:{id:$i,fetchManga:false,fetchChapters:true}){clientMutationId}}", json!({"i": id}));
        }
        let o = c.gql("query($i:Int!){manga(id:$i){source{displayName} chapters{nodes{id name chapterNumber scanlator uploadDate isRead isDownloaded isBookmarked lastPageRead pageCount sourceOrder}}}}", json!({"i": id}))?;
        let src = s(&o["manga"]["source"]["displayName"]);
        for mut ch in arr(&o["manga"]["chapters"]["nodes"]) {
            let sc = s(&ch["scanlator"]);
            ch["scanlator"] = json!(if sc.is_empty() { src.clone() } else { format!("{src} · {sc}") });
            if let Some(list) = m["chapters"]["nodes"].as_array_mut() {
                list.push(ch);
            }
        }
    }
    Ok(())
}

fn merge_dialog(ctx: &Ctx, m: &Value, reload: Rc<dyn Fn(bool)>) {
    let me = m["id"].as_i64().unwrap_or(0);
    let group = merged_ids(m);
    let write = {
        let ctx = ctx.clone();
        move |members: Vec<i64>, removed: Vec<i64>, reload: Rc<dyn Fn(bool)>| {
            ctx.run(
                move |c| {
                    let v = serde_json::to_string(&members)?;
                    for id in &members {
                        c.gql("mutation($i:Int!,$v:String!){setMangaMeta(input:{meta:{mangaId:$i,key:\"md.merged\",value:$v}}){clientMutationId}}", json!({"i": id, "v": v}))?;
                    }
                    for id in removed {
                        c.gql("mutation($i:Int!){deleteMangaMeta(input:{mangaId:$i,key:\"md.merged\"}){clientMutationId}}", json!({"i": id}))?;
                    }
                    Ok(())
                },
                move |_| reload(false),
            );
        }
    };
    if !group.is_empty() {
        // Unmerge: this entry leaves; a group of one dissolves.
        let rest: Vec<i64> = group.into_iter().filter(|&i| i != me).collect();
        let (members, removed) = if rest.len() < 2 { (vec![], [vec![me], rest].concat()) } else { (rest, vec![me]) };
        return write(members, removed, reload);
    }
    let search = gtk::SearchEntry::builder().placeholder_text("Library entry to merge with").build();
    let list = boxed_list();
    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).margin_start(12).margin_end(12).margin_bottom(12).build();
    body.append(&search);
    body.append(&gtk::ScrolledWindow::builder().child(&list).min_content_height(400).build());
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&adw::HeaderBar::new());
    tv.set_content(Some(&body));
    let d = adw::Dialog::builder().title("Merge with…").content_width(520).child(&tv).build();
    let (c2, d2, title) = (ctx.clone(), d.clone(), crate::title_of(m).to_lowercase());
    ctx.run(|c| c.gql("{mangas(condition:{inLibrary:true}){nodes{id title meta{key value} source{displayName}}}}", json!({})), move |v| {
        let mut items: Vec<Value> = arr(&v["mangas"]["nodes"]).into_iter().filter(|x| x["id"].as_i64() != Some(me)).collect();
        // Likely matches first: same title, then alphabetical.
        items.sort_by_key(|x| (crate::title_of(x).to_lowercase() != title, crate::title_of(x).to_lowercase()));
        let rows: Vec<(String, adw::ActionRow)> = items
            .iter()
            .map(|x| {
                let r = crate::row(&crate::title_of(x), &s(&x["source"]["displayName"]));
                r.set_activatable(true);
                let (other, d, write, reload) = (x.clone(), d2.clone(), write.clone(), reload.clone());
                r.connect_activated(move |_| {
                    let mut members = merged_ids(&other);
                    members.extend([me, other["id"].as_i64().unwrap_or(0)]);
                    members.sort();
                    members.dedup();
                    write(members, vec![], reload.clone());
                    d.close();
                });
                list.append(&r);
                (format!("{} {}", crate::title_of(x), s(&x["source"]["displayName"])).to_lowercase(), r)
            })
            .collect();
        search.connect_search_changed(move |e| {
            let q = e.text().to_lowercase();
            for (text, r) in &rows {
                r.set_visible(text.contains(&q));
            }
        });
        let _ = &c2;
    });
    d.present(Some(&ctx.window));
}

/// Komikku two-way tracking: refresh each tracker record and, if the tracker says more was read than the library
/// shows, mark chapters up to that number read. Returns whether anything changed.
fn pull_tracking(c: &crate::backend::Client, manga_id: i64) -> crate::backend::Result<bool> {
    let v = c.gql("query($i:Int!){manga(id:$i){trackRecords{nodes{id}} chapters{nodes{id chapterNumber isRead}}}}", json!({"i": manga_id}))?;
    let mut remote: f64 = 0.0;
    for r in arr(&v["manga"]["trackRecords"]["nodes"]) {
        // fetchTrack failures (tracker offline, logged out) just skip that record.
        if let Ok(t) = c.gql("mutation($r:Int!){fetchTrack(input:{recordId:$r}){trackRecord{lastChapterRead}}}", json!({"r": r["id"]})) {
            remote = remote.max(t["fetchTrack"]["trackRecord"]["lastChapterRead"].as_f64().unwrap_or(0.0));
        }
    }
    let ids = unread_up_to(&arr(&v["manga"]["chapters"]["nodes"]), remote);
    if ids.is_empty() {
        return Ok(false);
    }
    c.gql("mutation($ids:[Int!]!){updateChapters(input:{ids:$ids,patch:{isRead:true}}){clientMutationId}}", json!({"ids": ids}))?;
    Ok(true)
}

/// Unread chapters numbered up to the tracker's last read chapter (unnumbered chapters, -1, are left alone).
/// A tracker at 0 has nothing read, so a chapter 0 (prologue) stays unread too.
fn unread_up_to(chapters: &[Value], remote: f64) -> Vec<i64> {
    if remote <= 0.0 {
        return vec![];
    }
    chapters.iter().filter(|ch| ch["isRead"] != true && ch["chapterNumber"].as_f64().is_some_and(|n| n >= 0.0 && n <= remote)).filter_map(|ch| ch["id"].as_i64()).collect()
}

/// After a library update: the tracker is the source of truth for progress, so every tracked library series gets
/// `pull_tracking` (new chapters the update just fetched included). Returns how many series changed.
/// Runs on a worker thread, one series per second so trackers' rate limits (AniList: 30–90 requests a minute) hold.
/// ponytail: fixed 1 s pacing; read the tracker's rate-limit headers if large libraries need it faster.
pub fn pull_tracking_library(c: &crate::backend::Client) -> crate::backend::Result<usize> {
    let v = c.gql("{mangas(condition:{inLibrary:true}){nodes{id trackRecords{totalCount}}}}", json!({}))?;
    let tracked = arr(&v["mangas"]["nodes"]).iter().filter(|m| m["trackRecords"]["totalCount"].as_i64().unwrap_or(0) > 0).filter_map(|m| m["id"].as_i64()).collect::<Vec<_>>();
    let mut changed = 0;
    for id in tracked {
        // One series failing (source or tracker hiccup) doesn't stop the rest.
        changed += pull_tracking(c, id).unwrap_or(false) as usize;
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
    Ok(changed)
}

thread_local! {
    static ACCENT: gtk::CssProvider = {
        let p = gtk::CssProvider::new();
        if let Some(d) = gdk::Display::default() {
            gtk::style_context_add_provider_for_display(&d, &p, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 2);
        }
        p
    };
}

#[cfg(test)]
mod tracking_tests {
    use serde_json::json;

    #[test]
    fn marks_unread_up_to_tracker() {
        let ch = |id: i64, n: f64, read: bool| json!({"id": id, "chapterNumber": n, "isRead": read});
        // Library read to 181, tracker says 182: 182 gets marked; 183 and the unnumbered chapter don't.
        let chapters = [ch(1, 181.0, true), ch(2, 182.0, false), ch(3, 183.0, false), ch(4, -1.0, false), ch(5, 181.5, false), ch(6, 0.0, false)];
        assert_eq!(super::unread_up_to(&chapters, 182.0), vec![2, 5, 6]);
        assert!(super::unread_up_to(&chapters, 0.0).is_empty());
    }
}

#[cfg(test)]
mod tag_tests {
    #[test]
    fn tidies_descriptions() {
        assert_eq!(super::tidy_description("Hi [MAL](https://m/1) and [x]\n\n\n\nNext  \n"), "Hi MAL and [x]\n\nNext");
    }

    #[test]
    fn cleans_and_dedupes_tags() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(super::clean_tags(v(&["Magic", "theme:magic", "theme:martial_arts", "format:adaptation", "", "Action"])), v(&["Magic", "Martial arts", "Adaptation", "Action"]));
    }
}

/// A cover colour turned into a quiet button fill: halfway to the Prussian accent, 40% toward its grey, then scaled
/// so its luma is at most 72/255.
fn muted_ink([r, g, b]: [u8; 3]) -> [u8; 3] {
    let luma = |c: [f64; 3]| 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
    // Halfway to the design's Prussian accent bg (#3A5A7A) first, so a series only tints the one quiet accent.
    let c = [(r as f64 + 58.0) / 2.0, (g as f64 + 90.0) / 2.0, (b as f64 + 122.0) / 2.0];
    let y = luma(c);
    let c = c.map(|v| v + (y - v) * 0.4);
    let k = (72.0 / luma(c).max(1.0)).min(1.0);
    c.map(|v| (v * k).round().clamp(0.0, 255.0) as u8)
}

#[cfg(test)]
mod muted_tests {
    #[test]
    fn muted_ink_is_dark_enough_for_light_text() {
        for c in [[255, 255, 255], [40, 60, 255], [255, 220, 0], [10, 10, 10]] {
            let [r, g, b] = super::muted_ink(c);
            assert!(0.299 * r as f64 + 0.587 * g as f64 + 0.114 * b as f64 <= 72.5, "{c:?}");
        }
    }
}
