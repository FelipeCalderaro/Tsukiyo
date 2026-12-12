//! Library (SPEC §8.1, §8.2, §14.2) and opening local files.
use crate::reader::{self, Open};
use crate::toast::{Task, Undo};
use crate::{Ctx, arr, details, ebook, flowbox, row, s, scrolled};
use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

const Q: &str = "{mangas(condition:{inLibrary:true}){nodes{id title thumbnailUrl unreadCount downloadCount bookmarkCount inLibraryAt genre author artist status
  lastFetchedAt chaptersLastFetchedAt chapters{totalCount} latestUploadedChapter{uploadDate} latestFetchedChapter{fetchedAt}
  source{id displayName lang contentWarning} categories{nodes{id}} meta{key value} latestReadChapter{name chapterNumber lastReadAt} firstUnreadChapter{id name} trackRecords{totalCount}}}
  categories{nodes{id name order}}}";

/// Library filter dropdown (Komikku library filters).
const FILTERS: [&str; 12] = ["All", "Unread", "Started", "Read", "Downloaded", "Bookmarked", "Completed", "Tracked", "Not tracked", "Hidden", "SFW sources", "NSFW sources"];
/// Category ids hidden from the library (Komikku hidden categories); their entries show only under "Hidden".
const ORDER: &str = "md.library.order";

/// `order` with `from` moved to just before `to`.
fn move_before(order: &[i64], from: i64, to: i64) -> Vec<i64> {
    let mut o: Vec<i64> = order.iter().copied().filter(|&x| x != from).collect();
    let at = o.iter().position(|&x| x == to).unwrap_or(o.len());
    o.insert(at, from);
    o
}
pub const HIDDEN_CATS: &str = "md.library.hidden_categories";

/// Library search: words must all match; `-word` excludes; `"exact phrase"` matches as typed (Komikku/SY search).
fn query_matches(text: &str, q: &str) -> bool {
    let text = text.to_lowercase();
    let mut rest = q.to_lowercase();
    let mut terms: Vec<(bool, String)> = vec![];
    while let Some(a) = rest.find('"') {
        let Some(b) = rest[a + 1..].find('"').map(|b| a + 1 + b) else { break };
        let neg = rest[..a].ends_with('-');
        terms.push((neg, rest[a + 1..b].to_string()));
        rest = format!("{} {}", rest[..a].trim_end_matches('-'), &rest[b + 1..]);
    }
    terms.extend(rest.split_whitespace().map(|w| match w.strip_prefix('-') { Some(x) => (true, x.to_string()), None => (false, w.to_string()) }));
    terms.iter().filter(|(_, w)| !w.is_empty()).all(|(neg, w)| text.contains(w.as_str()) != *neg)
}

pub const EBOOK_EXT: &[&str] = &["epub", "mobi", "azw3", "azw", "fb2", "fbz", "kf8"];

/// Open a local CBZ/ZIP/image directory in the manga reader, or an ebook in the ebook reader.
pub fn open_local(ctx: &Ctx, path: PathBuf) {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    // Recent local files (History tab), newest first, max 30.
    let mut recent: Vec<String> = serde_json::from_str(&ctx.pref("md.recent_files", "[]")).unwrap_or_default();
    let p = path.display().to_string();
    recent.retain(|x| *x != p);
    recent.insert(0, p);
    recent.truncate(30);
    ctx.set_pref("md.recent_files", &serde_json::to_string(&recent).unwrap());
    if EBOOK_EXT.contains(&ext.as_str()) {
        return ebook::open(ctx, path);
    }
    if ext == "pdf" {
        return details::launch_zathura(ctx, &path);
    }
    let title = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    reader::open(ctx, Open { title, manga_id: None, chapters: vec![], index: 0, local: Some(path) });
}

fn file_dialog(ctx: &Ctx, folder: bool) {
    let filter = gtk::FileFilter::new();
    filter.set_name(Some("Comics and ebooks"));
    for e in ["cbz", "zip", "cbr", "rar", "cb7", "cbt", "pdf"].iter().chain(EBOOK_EXT) {
        filter.add_suffix(e);
    }
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&filter);
    let dlg = gtk::FileDialog::builder().title(if folder { "Open image folder" } else { "Open file" }).filters(&filters).build();
    let c = ctx.clone();
    let done = move |r: Result<gio::File, glib::Error>| {
        if let Some(p) = r.ok().and_then(|f| f.path()) {
            open_local(&c, p);
        }
    };
    if folder {
        dlg.select_folder(Some(&ctx.window), gio::Cancellable::NONE, done);
    } else {
        dlg.open(Some(&ctx.window), gio::Cancellable::NONE, done);
    }
}

fn meta(m: &Value, key: &str) -> Option<String> {
    arr(&m["meta"]).iter().find(|x| x["key"] == key).map(|x| s(&x["value"]))
}

struct State {
    data: Value,
    cats: Vec<Value>,
}

pub fn page(ctx: &Ctx) -> (gtk::Widget, Rc<dyn Fn()>) {
    let search = gtk::SearchEntry::builder().placeholder_text("Search library   Ctrl F").tooltip_text("Title, author, artist, genre or source · -word excludes · \"exact phrase\"").hexpand(true).width_chars(12).build();
    let category = gtk::DropDown::from_strings(&["All categories"]);
    let sort = gtk::DropDown::from_strings(&["Title", "Unread", "Recently added", "Recently read", "Total chapters", "Latest chapter", "Last update check", "Chapter fetch date", "Random", "Custom (drag covers)"]);
    sort.set_selected(ctx.pref_n("md.library.sort", 0) as u32);
    let desc = gtk::ToggleButton::builder().icon_name("view-sort-descending-symbolic").tooltip_text("Reverse sort order").active(ctx.pref("md.library.sort_desc", "false") == "true").build();
    let source = gtk::DropDown::from_strings(&["All sources"]);
    let lang = gtk::DropDown::from_strings(&["All languages"]);
    let filter = gtk::DropDown::from_strings(&FILTERS);
    filter.set_tooltip_text(Some("Show only…"));
    let list_view = gtk::ToggleButton::builder().icon_name("view-list-symbolic").tooltip_text("List view").active(ctx.pref("md.library.view", "grid") == "list").build();
    // Quiet Atelier segmented Grid / List control: the grid button is grouped with list_view, which keeps the logic.
    let grid_view = gtk::ToggleButton::builder().icon_name("view-grid-symbolic").tooltip_text("Grid view").active(!list_view.is_active()).build();
    list_view.set_group(Some(&grid_view));
    let view_seg = gtk::Box::builder().css_classes(["segmented"]).valign(gtk::Align::Center).build();
    view_seg.update_property(&[gtk::accessible::Property::Label("Library view")]);
    view_seg.append(&grid_view);
    view_seg.append(&list_view);
    let select = gtk::ToggleButton::builder().icon_name("selection-mode-symbolic").tooltip_text("Select series for bulk actions").build();
    select.update_property(&[gtk::accessible::Property::Label("Select series")]);
    let update = gtk::Button::builder().icon_name("view-refresh-symbolic").tooltip_text("Check for new chapters (progress in Updates)").build();
    let more = gtk::MenuButton::builder().icon_name("view-more-symbolic").tooltip_text("More").build();
    let menu = gio::Menu::new();
    let open_sec = gio::Menu::new();
    open_sec.append(Some("Open file (CBZ, CBR, CB7, EPUB, MOBI, FB2, PDF)…"), Some("lib.open-file"));
    open_sec.append(Some("Open image folder…"), Some("lib.open-folder"));
    menu.append_section(None, &open_sec);
    let upd_sec = gio::Menu::new();
    upd_sec.append(Some("Update this category"), Some("lib.update-category"));
    upd_sec.append(Some("Cancel library update"), Some("lib.update-stop"));
    menu.append_section(None, &upd_sec);
    menu.append(Some("Open random entry"), Some("lib.random"));
    menu.append(Some("Source migration…"), Some("lib.migrate-source"));
    more.set_menu_model(Some(&menu));

    // Two rows: search + view actions, then the filters.
    let bar = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).margin_top(24).build();
    // One toolbar row: search, category, then filters and sorting tucked into a popover (labelled with how many
    // filters are active) instead of a second row of dropdowns.
    let pop_box = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).margin_start(6).margin_end(6).margin_top(6).margin_bottom(6).build();
    let sort_row = gtk::Box::builder().spacing(6).build();
    sort.set_hexpand(true);
    sort_row.append(&sort);
    sort_row.append(&desc);
    for (label, w) in [("Show", filter.upcast_ref::<gtk::Widget>()), ("Source", source.upcast_ref()), ("Language", lang.upcast_ref()), ("Sort", sort_row.upcast_ref())] {
        let l = gtk::Label::builder().label(label).xalign(0.0).build();
        l.add_css_class("caption-heading");
        pop_box.append(&l);
        pop_box.append(w);
    }
    let filters_btn = gtk::MenuButton::builder().label("Filter & sort").tooltip_text("Filters, source, language and sorting").popover(&gtk::Popover::builder().child(&pop_box).build()).build();
    // Search + controls side by side; narrow tiles stack them (breakpoint below flips the orientation).
    let row1 = gtk::Box::builder().spacing(6).build();
    let controls = crate::wrap_bar(6);
    let icons = crate::icon_group(&[select.upcast_ref(), update.upcast_ref(), more.upcast_ref()]);
    // The category dropdown stays out of the bar: chips drive it, and a hidden child would still hold a slot.
    for w in [filters_btn.upcast_ref::<gtk::Widget>(), view_seg.upcast_ref(), icons.upcast_ref()] {
        controls.append(w);
    }
    row1.append(&search);
    row1.append(&controls);
    bar.append(&row1);
    // Quiet Atelier category chips with counts; they drive the (hidden) category dropdown, which keeps the logic.
    category.set_visible(false);
    let chips = crate::wrap_bar(6);
    chips.set_margin_top(6);
    chips.set_visible(false);
    bar.append(&chips);
    let bp = crate::narrow();
    bp.add_setter(&row1, "orientation", Some(&gtk::Orientation::Vertical.to_value()));
    let fb = filters_btn.clone();
    let count_active = move |f: &gtk::DropDown, s: &gtk::DropDown, l: &gtk::DropDown| {
        let n = [f.selected(), s.selected(), l.selected()].iter().filter(|&&x| x > 0).count();
        fb.set_label(&if n > 0 { format!("Filter & sort ({n})") } else { "Filter & sort".into() });
    };
    for dd in [&filter, &source, &lang] {
        let (f, s2, l, ca) = (filter.clone(), source.clone(), lang.clone(), count_active.clone());
        dd.connect_selected_notify(move |_| ca(&f, &s2, &l));
    }
    let grid = flowbox();
    // 0 (default) = as many columns as fit the width.
    grid.set_max_children_per_line(match ctx.pref_n("md.library.columns", 0) { 0 => 40, n => n as u32 });
    let list = crate::boxed_list();
    let views = gtk::Stack::new();
    // Quiet Atelier: "Continue reading" cards sit above the cover grid (most recently read series with a next chapter).
    let cont_list = gtk::FlowBox::builder().homogeneous(true).min_children_per_line(1).max_children_per_line(2).selection_mode(gtk::SelectionMode::None).column_spacing(16).row_spacing(16).build();
    let cont = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).margin_top(24).visible(false).build();
    let cont_head = gtk::Label::builder().label("Continue reading").xalign(0.0).build();
    cont_head.add_css_class("eyebrow");
    cont.append(&cont_head);
    cont.append(&cont_list);
    let grid_page = gtk::Box::new(gtk::Orientation::Vertical, 0);
    // A year of reading, above everything while the whole library is shown.
    let (hero, refresh_hero) = crate::heatmap::hero(ctx);
    let hero_box = gtk::Box::builder().orientation(gtk::Orientation::Vertical).margin_top(24).build();
    hero_box.append(&hero);
    hero.bind_property("visible", &hero_box, "margin-top").transform_to(|_, v: bool| Some(if v { 24 } else { 0 })).sync_create().build();
    grid_page.append(&hero_box);
    grid_page.append(&cont);
    grid_page.append(&grid);
    views.add_named(&scrolled(&grid_page), Some("grid"));
    crate::page_margins(&bp, &[bar.upcast_ref(), hero_box.upcast_ref(), cont.upcast_ref()]);
    views.add_named(&crate::column(&list), Some("list"));
    let empty = adw::StatusPage::builder().icon_name("view-grid-symbolic").title("Your library is empty").description("Add manga from Browse, or open a local file.").build();
    views.add_named(&empty, Some("empty"));

    // Selection mode: bulk actions bar.
    let picked: Rc<RefCell<std::collections::BTreeSet<i64>>> = Rc::default();
    let shown: Rc<RefCell<Vec<Value>>> = Rc::default(); // series currently listed (for select all / migrate)
    let sel_bar = gtk::ActionBar::builder().revealed(false).build();
    let sel_label = gtk::Label::new(Some("0 selected"));
    let sel_all = gtk::Button::builder().label("All").tooltip_text("Select every series shown").build();
    sel_bar.pack_start(&sel_all);
    sel_bar.pack_start(&sel_label);
    let actions = gtk::Box::builder().spacing(6).build();
    let act = |label: &str, tip: &str| {
        let b = gtk::Button::builder().label(label).tooltip_text(tip).build();
        actions.append(&b);
        b
    };
    let b_cats = act("Categories…", "Add to / remove from categories");
    let b_read = act("Mark read", "Mark every chapter read");
    let b_unread = act("Mark unread", "Mark every chapter unread");
    let b_dl = act("Download unread", "Queue every unread chapter");
    let b_mig = act("Migrate…", "Move to other sources");
    let b_rm = act("Remove", "Remove from library");
    b_rm.add_css_class("destructive-action");
    // Scrolls rather than forcing a minimum window width (a hidden revealer still reserves its width).
    sel_bar.pack_end(&gtk::ScrolledWindow::builder().child(&actions).vscrollbar_policy(gtk::PolicyType::Never).propagate_natural_width(true).hexpand(true).build());

    let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
    root.append(&bar);
    root.append(&views);
    root.append(&sel_bar);

    let state: Rc<RefCell<Option<State>>> = Rc::default();
    // Filled in below; lets context-menu actions reload the library.
    let reload: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::default();
    let reload_now = { let r = reload.clone(); move || { if let Some(f) = r.borrow().clone() { f() } } };

    let group = gio::SimpleActionGroup::new();
    for (name, folder) in [("open-file", false), ("open-folder", true)] {
        let a = gio::SimpleAction::new(name, None);
        let c = ctx.clone();
        a.connect_activate(move |_, _| file_dialog(&c, folder));
        group.add_action(&a);
    }
    let a = gio::SimpleAction::new("migrate-source", None);
    let (c, rn) = (ctx.clone(), reload_now.clone());
    a.connect_activate(move |_, _| crate::migrate::by_source(&c, Rc::new(rn.clone())));
    group.add_action(&a);
    let a = gio::SimpleAction::new("random", None);
    let (c, sh) = (ctx.clone(), shown.clone());
    a.connect_activate(move |_, _| {
        let sh = sh.borrow();
        if sh.is_empty() {
            return c.toast("Nothing to pick from");
        }
        let i = std::hash::BuildHasher::hash_one(&std::collections::hash_map::RandomState::new(), ()) as usize % sh.len();
        if let Some(id) = sh[i]["id"].as_i64() {
            details::open(&c, id);
        }
    });
    group.add_action(&a);
    let a = gio::SimpleAction::new("update-category", None);
    let (c, st, cat) = (ctx.clone(), state.clone(), category.clone());
    a.connect_activate(move |_, _| {
        let id = (cat.selected() as usize).checked_sub(1).and_then(|i| st.borrow().as_ref()?.cats.get(i)?["id"].as_i64());
        let Some(id) = id else { return c.toast("Pick a category first") };
        crate::updates::check_library(&c, "Checking category", "mutation($c:[Int!]!){updateCategoryManga(input:{categories:$c}){clientMutationId}}", json!({"c": [id]}), || ());
    });
    group.add_action(&a);
    let a = gio::SimpleAction::new("update-stop", None);
    let c = ctx.clone();
    a.connect_activate(move |_, _| {
        let c2 = c.clone();
        c.run(|cl| cl.gql("mutation{updateStop(input:{}){clientMutationId}}", json!({})), move |_| c2.toast("Library update cancelled"));
    });
    group.add_action(&a);
    root.insert_action_group("lib", Some(&group));

    let render: Rc<dyn Fn()> = {
        let (ctx, state, grid, list, views, reload, empty, picked, shown, select, sel_label) = (ctx.clone(), state.clone(), grid.clone(), list.clone(), views.clone(), reload.clone(), empty.clone(), picked.clone(), shown.clone(), select.clone(), sel_label.clone());
        let (search, category, sort, source, lang, filter, list_view, desc) = (search.clone(), category.clone(), sort.clone(), source.clone(), lang.clone(), filter.clone(), list_view.clone(), desc.clone());
        let (cont, cont_list, hero_box) = (cont.clone(), cont_list.clone(), hero_box.clone());
        let seed = Rc::new(std::collections::hash_map::RandomState::new());
        Rc::new(move || {
            let st = state.borrow();
            let Some(st) = st.as_ref() else { return };
            let q = search.text().to_string();
            let cat = (category.selected() as usize).checked_sub(1).and_then(|i| st.cats.get(i)).and_then(|c| c["id"].as_i64());
            let src = source.selected_item().and_downcast::<gtk::StringObject>().map(|s| s.string().to_string()).filter(|_| source.selected() > 0);
            let lng = lang.selected_item().and_downcast::<gtk::StringObject>().map(|s| s.string().to_string()).filter(|_| lang.selected() > 0);
            let f = FILTERS[filter.selected() as usize];
            let downloaded_only = ctx.pref(crate::DOWNLOADED_ONLY, "false") == "true";
            let hidden_cats: Vec<i64> = serde_json::from_str(&ctx.pref(HIDDEN_CATS, "[]")).unwrap_or_default();
            let mut items: Vec<&Value> = st.data["mangas"]["nodes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|m| {
                    let cats_of: Vec<i64> = arr(&m["categories"]["nodes"]).iter().filter_map(|x| x["id"].as_i64()).collect();
                    let hidden = meta(m, "md.hidden").as_deref() == Some("true") || (!cats_of.is_empty() && cats_of.iter().all(|c| hidden_cats.contains(c)));
                    let n = |k: &str| m[k].as_i64().unwrap_or(0);
                    let started = !m["latestReadChapter"].is_null();
                    let ok_filter = match f {
                        "Unread" => n("unreadCount") > 0,
                        "Started" => started && n("unreadCount") > 0,
                        "Read" => n("unreadCount") == 0,
                        "Downloaded" => n("downloadCount") > 0,
                        "Bookmarked" => n("bookmarkCount") > 0,
                        "Completed" => s(&m["status"]) == "COMPLETED",
                        "Tracked" => m["trackRecords"]["totalCount"].as_i64().unwrap_or(0) > 0,
                        "Not tracked" => m["trackRecords"]["totalCount"].as_i64().unwrap_or(0) == 0,
                        "Hidden" => hidden,
                        // Komikku/SY lewd filter, by the source's content warning.
                        "SFW sources" => s(&m["source"]["contentWarning"]) == "NONE" || m["source"].is_null(),
                        "NSFW sources" => matches!(s(&m["source"]["contentWarning"]).as_str(), "NSFW" | "MIXED"),
                        _ => true,
                    };
                    let text = format!("{} {} {} {} {}", crate::title_of(m), s(&m["author"]), s(&m["artist"]), arr(&m["genre"]).iter().map(s).collect::<Vec<_>>().join(" "), s(&m["source"]["displayName"]));
                    ok_filter
                        // Merged entries show once, as the group's lowest id.
                        && crate::details::merged_ids(m).iter().min().is_none_or(|&p| Some(p) == m["id"].as_i64())
                        && (!downloaded_only || n("downloadCount") > 0 || s(&m["source"]["id"]) == "0")
                        && (f == "Hidden" || !hidden)
                        && query_matches(&text, &q)
                        && cat.is_none_or(|c| arr(&m["categories"]["nodes"]).iter().any(|x| x["id"].as_i64() == Some(c)))
                        && src.as_ref().is_none_or(|x| *x == s(&m["source"]["displayName"]))
                        && lng.as_ref().is_none_or(|x| *x == s(&m["source"]["lang"]))
                })
                .collect();
            let num = |v: &Value| s(v).parse::<i64>().unwrap_or(0);
            let custom: Vec<i64> = serde_json::from_str(&ctx.pref(ORDER, "[]")).unwrap_or_default();
            let dragging = sort.selected() == 9 && !list_view.is_active();
            match sort.selected() {
                1 => items.sort_by_key(|m| -m["unreadCount"].as_i64().unwrap_or(0)),
                2 => items.sort_by_key(|m| -num(&m["inLibraryAt"])),
                3 => items.sort_by_key(|m| -num(&m["latestReadChapter"]["lastReadAt"])),
                4 => items.sort_by_key(|m| -m["chapters"]["totalCount"].as_i64().unwrap_or(0)),
                5 => items.sort_by_key(|m| -num(&m["latestUploadedChapter"]["uploadDate"])),
                6 => items.sort_by_key(|m| -num(&m["chaptersLastFetchedAt"]).max(num(&m["lastFetchedAt"]))),
                7 => items.sort_by_key(|m| -num(&m["latestFetchedChapter"]["fetchedAt"])),
                // Stable per session (one hasher seed), so the order doesn't reshuffle on every refresh.
                8 => items.sort_by_key(|m| std::hash::BuildHasher::hash_one(&*seed, m["id"].as_i64())),
                // SY drag-and-drop order; entries not placed yet follow, by title.
                9 => items.sort_by_key(|m| (custom.iter().position(|&i| Some(i) == m["id"].as_i64()).unwrap_or(usize::MAX), crate::title_of(m).to_lowercase())),
                _ => items.sort_by_key(|m| crate::title_of(m).to_lowercase()),
            }
            if desc.is_active() {
                items.reverse();
            }
            *shown.borrow_mut() = items.iter().map(|m| (*m).clone()).collect();
            grid.remove_all();
            list.remove_all();
            let as_list = list_view.is_active();
            // Continue reading: up to two series read most recently that still have a next chapter.
            cont_list.remove_all();
            let mut recent: Vec<&Value> = st.data["mangas"]["nodes"].as_array().map(|a| a.iter().filter(|m| m["firstUnreadChapter"]["id"].is_i64() && !m["latestReadChapter"].is_null()).collect()).unwrap_or_default();
            recent.sort_by_key(|m| -num(&m["latestReadChapter"]["lastReadAt"]));
            recent.truncate(2);
            for (i, m) in recent.iter().enumerate() {
                cont_list.append(&continue_card(&ctx, m, i == 0));
            }
            cont.set_visible(!as_list && q.is_empty() && !recent.is_empty() && ctx.pref("md.library.continue", "true") == "true");
            hero_box.set_visible(q.is_empty());
            // Distinguish "nothing in the library" from "nothing matches the search/filters".
            if st.data["mangas"]["nodes"].as_array().is_some_and(|a| !a.is_empty()) {
                empty.set_icon_name(Some("system-search-symbolic"));
                empty.set_title("No matches");
                empty.set_description(Some("No series match this search or filter. Clear the search or pick \"All\"."));
            } else {
                empty.set_icon_name(Some("view-grid-symbolic"));
                empty.set_title("Your library is empty");
                empty.set_description(Some("Add manga from Browse, or open a local file."));
            }
            views.set_visible_child_name(if items.is_empty() { "empty" } else if as_list { "list" } else { "grid" });
            let show_continue = ctx.pref("md.library.continue", "true") == "true";
            let dl_badge = ctx.pref("md.library.badge_downloads", "false") == "true";
            let unread_badge = ctx.pref("md.library.badge_unread", "true") == "true";
            let lang_badge = ctx.pref("md.library.badge_lang", "false") == "true";
            let cover_only = ctx.pref("md.library.cover_only", "false") == "true";
            picked.borrow_mut().retain(|id| items.iter().any(|m| m["id"].as_i64() == Some(*id)));
            sel_label.set_label(&format!("{} selected", picked.borrow().len()));
            for m in items {
                let id = m["id"].as_i64().unwrap_or(0);
                let unread = m["unreadCount"].as_i64().unwrap_or(0);
                let downloads = m["downloadCount"].as_i64().unwrap_or(0);
                let next = m["firstUnreadChapter"]["id"].as_i64();
                let resume = |c: &Ctx| {
                    let b = gtk::Button::builder().icon_name("media-playback-start-symbolic").tooltip_text(format!("Continue: {}", s(&m["firstUnreadChapter"]["name"]))).valign(gtk::Align::End).halign(if c.pref("md.library.continue_side", "left") == "right" { gtk::Align::End } else { gtk::Align::Start }).margin_start(6).margin_end(6).margin_bottom(6).build();
                    b.update_property(&[gtk::accessible::Property::Label("Continue reading")]);
                    b.add_css_class("continue");
                    let (c, cid) = (c.clone(), next.unwrap_or(0));
                    b.connect_clicked(move |_| details::read_chapter(&c, id, cid));
                    b
                };
                let widget: gtk::Widget = if as_list {
                    let r = row(&crate::title_of(m), &format!("{} · {unread} unread · {downloads} downloaded · last read: {}", s(&m["source"]["displayName"]), s(&m["latestReadChapter"]["name"])));
                    r.set_activatable(true);
                    if show_continue && next.is_some() {
                        let b = resume(&ctx);
                        b.set_valign(gtk::Align::Center);
                        r.add_suffix(&b);
                    }
                    list.append(&r);
                    r.upcast()
                } else {
                    // Komikku badges: unread, downloaded, language.
                    let parts: Vec<String> = [
                        (unread_badge && unread > 0).then(|| unread.to_string()),
                        (dl_badge && downloads > 0).then(|| format!("{downloads}↓")),
                        lang_badge.then(|| s(&m["source"]["lang"]).to_uppercase()).filter(|l| !l.is_empty()),
                    ].into_iter().flatten().collect();
                    let badge = (!parts.is_empty()).then(|| parts.join(" · "));
                    // Quiet Atelier tile: progress rule (read share) and a meta line under the title.
                    let total = m["chapters"]["totalCount"].as_i64().unwrap_or(0);
                    let progress = (total > 0).then(|| (total - unread).max(0) as f64 / total as f64);
                    let ch = m["latestReadChapter"]["chapterNumber"].as_f64().filter(|n| *n > 0.0).map(|n| format!("Ch. {n}"));
                    let meta = match (ch, unread) {
                        (None, _) if total > 0 && unread >= total => "Not started".to_string(),
                        (Some(c), 0) => format!("{c} · all read"),
                        (Some(c), u) => format!("{c} · {u} unread"),
                        (None, 0) => if total > 0 { "All read".to_string() } else { String::new() },
                        (None, u) => format!("{u} unread"),
                    };
                    let w = crate::cover_card(&ctx, &crate::title_of(m), &s(&m["thumbnailUrl"]), badge, Some(&meta), progress);
                    if cover_only {
                        if let Some(l) = w.last_child() {
                            l.set_visible(false);
                        }
                    }
                    if show_continue && next.is_some() {
                        if let Some(o) = w.first_child().and_downcast::<gtk::Overlay>() {
                            o.add_overlay(&resume(&ctx));
                        }
                    }
                    if dragging {
                        // Drag a cover onto another to place it before that one.
                        let src = gtk::DragSource::builder().actions(gtk::gdk::DragAction::MOVE).content(&gtk::gdk::ContentProvider::for_value(&id.to_string().to_value())).build();
                        w.add_controller(src);
                        let drop = gtk::DropTarget::new(glib::Type::STRING, gtk::gdk::DragAction::MOVE);
                        let (c, order, rl) = (ctx.clone(), shown.borrow().iter().filter_map(|m| m["id"].as_i64()).collect::<Vec<_>>(), reload.clone());
                        drop.connect_drop(move |_, v, _, _| {
                            let Some(from) = v.get::<String>().ok().and_then(|s| s.parse::<i64>().ok()) else { return false };
                            let o = move_before(&order, from, id);
                            c.set_pref(ORDER, &serde_json::to_string(&o).unwrap_or_default());
                            if let Some(f) = rl.borrow().clone() {
                                f();
                            }
                            true
                        });
                        w.add_controller(drop);
                    }
                    grid.append(&w);
                    w.parent().unwrap()
                };
                if picked.borrow().contains(&id) {
                    widget.add_css_class("picked");
                }
                // Click: open, or toggle selection in selection mode.
                let click = gtk::GestureClick::new();
                let (c, sel, pk, sl) = (ctx.clone(), select.clone(), picked.clone(), sel_label.clone());
                click.connect_released(move |g, _, _, _| {
                    // The tile comes from the gesture: holding it here would keep every tile and its cover alive forever.
                    let Some(wd) = g.widget() else { return };
                    if sel.is_active() {
                        let mut p = pk.borrow_mut();
                        if !p.remove(&id) {
                            p.insert(id);
                        }
                        if p.contains(&id) { wd.add_css_class("picked") } else { wd.remove_css_class("picked") }
                        sl.set_label(&format!("{} selected", p.len()));
                    } else {
                        details::open(&c, id);
                    }
                });
                widget.add_controller(click);
                // Context menu: hide / migrate / remove (right click or long press).
                let hidden = meta(m, "md.hidden").as_deref() == Some("true");
                let (c, rl, mm) = (ctx.clone(), reload.clone(), m.clone());
                crate::context_menu(&widget, move || {
                    let menu = gio::Menu::new();
                    menu.append(Some(if hidden { "Unhide" } else { "Hide" }), Some("item.hide"));
                    menu.append(Some("Migrate…"), Some("item.migrate"));
                    menu.append(Some("Remove from library"), Some("item.remove"));
                    let g = gio::SimpleActionGroup::new();
                    let a = gio::SimpleAction::new("hide", None);
                    let (c2, rl2) = (c.clone(), rl.clone());
                    a.connect_activate(move |_, _| { let rl = rl2.borrow().clone(); c2.run(move |cl| cl.gql("mutation($i:Int!,$v:String!){setMangaMeta(input:{meta:{mangaId:$i,key:\"md.hidden\",value:$v}}){clientMutationId}}", json!({"i": id, "v": (!hidden).to_string()})), move |_| { if let Some(r) = rl { r() } }) });
                    g.add_action(&a);
                    let a = gio::SimpleAction::new("migrate", None);
                    let c2 = c.clone();
                    a.connect_activate(move |_, _| details::migrate_by_id(&c2, id));
                    g.add_action(&a);
                    let a = gio::SimpleAction::new("remove", None);
                    let (c2, rl2, title) = (c.clone(), rl.clone(), crate::title_of(&mm));
                    a.connect_activate(move |_, _| {
                        let rl = rl2.clone();
                        remove(&c2, vec![id], &format!("“{title}”"), Rc::new(move || if let Some(r) = rl.borrow().clone() { r() }));
                    });
                    g.add_action(&a);
                    (menu, g, "item")
                });
            }
        })
    };

    let refresh: Rc<dyn Fn()> = {
        let (ctx, state, render, category, source, lang, chips) = (ctx.clone(), state.clone(), render.clone(), category.clone(), source.clone(), lang.clone(), chips.clone());
        Rc::new(move || {
            refresh_hero();
            let (state, render, category, source, lang, ctx2, chips) = (state.clone(), render.clone(), category.clone(), source.clone(), lang.clone(), ctx.clone(), chips.clone());
            ctx.run(|c| c.gql(Q, json!({})), move |data| {
                let hidden: Vec<i64> = serde_json::from_str(&ctx2.pref(HIDDEN_CATS, "[]")).unwrap_or_default();
                let cats: Vec<Value> = arr(&data["categories"]["nodes"]).into_iter().filter(|c| c["id"].as_i64().is_some_and(|i| i != 0 && !hidden.contains(&i))).collect();
                let names: Vec<String> = std::iter::once("All categories".to_string()).chain(cats.iter().map(|c| s(&c["name"]))).collect();
                let mut srcs: Vec<String> = arr(&data["mangas"]["nodes"]).iter().map(|m| s(&m["source"]["displayName"])).collect();
                srcs.sort();
                srcs.dedup();
                let mut langs: Vec<String> = arr(&data["mangas"]["nodes"]).iter().map(|m| s(&m["source"]["lang"])).collect();
                langs.sort();
                langs.dedup();
                let all = arr(&data["mangas"]["nodes"]);
                let counts: Vec<usize> = std::iter::once(all.len())
                    .chain(cats.iter().map(|c| all.iter().filter(|m| arr(&m["categories"]["nodes"]).iter().any(|x| x["id"] == c["id"])).count()))
                    .collect();
                let chip_names = names.clone();
                *state.borrow_mut() = Some(State { data, cats });
                // Keep selections when the option lists didn't change.
                let set = |dd: &gtk::DropDown, all: &str, items: Vec<String>| {
                    let items: Vec<String> = if items.first().map(String::as_str) == Some(all) { items } else { std::iter::once(all.to_string()).chain(items).collect() };
                    let cur = dd.model().map(|m| (0..m.n_items()).filter_map(|i| m.item(i).and_downcast::<gtk::StringObject>()).map(|s| s.string().to_string()).collect::<Vec<_>>());
                    if cur.as_ref() != Some(&items) {
                        dd.set_model(Some(&gtk::StringList::new(&items.iter().map(String::as_str).collect::<Vec<_>>())));
                    }
                };
                set(&category, "All categories", names);
                chips.remove_all();
                chips.set_visible(chip_names.len() > 1);
                let mut first: Option<gtk::ToggleButton> = None;
                for (i, (name, n)) in chip_names.iter().zip(&counts).enumerate() {
                    let label = if i == 0 { "All" } else { name.as_str() };
                    let b = gtk::ToggleButton::builder().label(format!("{label}  {n}")).active(category.selected() as usize == i).build();
                    b.add_css_class("chip");
                    b.set_group(first.as_ref());
                    first.get_or_insert_with(|| b.clone());
                    let cat = category.clone();
                    b.connect_toggled(move |b| if b.is_active() && cat.selected() as usize != i { cat.set_selected(i as u32) });
                    chips.append(&b);
                }
                set(&source, "All sources", srcs);
                set(&lang, "All languages", langs);
                render();
            });
        })
    };

    let r = render.clone();
    search.connect_search_changed(move |_| r());
    for dd in [&category, &source, &lang, &filter] {
        let r = render.clone();
        dd.connect_selected_notify(move |_| r());
    }
    let (r, c) = (render.clone(), ctx.clone());
    sort.connect_selected_notify(move |d| {
        c.set_pref("md.library.sort", &d.selected().to_string());
        r()
    });
    let (r, c) = (render.clone(), ctx.clone());
    desc.connect_toggled(move |b| {
        b.set_icon_name(if b.is_active() { "view-sort-ascending-symbolic" } else { "view-sort-descending-symbolic" });
        c.set_pref("md.library.sort_desc", if b.is_active() { "true" } else { "false" });
        r()
    });
    // Ctrl+F jumps to the library search; Escape leaves selection mode.
    let keys = gtk::ShortcutController::new();
    keys.set_scope(gtk::ShortcutScope::Local);
    let s2 = search.clone();
    keys.add_shortcut(gtk::Shortcut::new(gtk::ShortcutTrigger::parse_string("<Control>f"), Some(gtk::CallbackAction::new(move |_, _| { s2.grab_focus(); glib::Propagation::Stop }))));
    let sel2 = select.clone();
    keys.add_shortcut(gtk::Shortcut::new(gtk::ShortcutTrigger::parse_string("Escape"), Some(gtk::CallbackAction::new(move |_, _| { if sel2.is_active() { sel2.set_active(false); glib::Propagation::Stop } else { glib::Propagation::Proceed } }))));
    root.add_controller(keys);
    let (r, c) = (render.clone(), ctx.clone());
    list_view.connect_toggled(move |b| {
        c.set_pref("md.library.view", if b.is_active() { "list" } else { "grid" });
        r()
    });
    let (sb, pk, r) = (sel_bar.clone(), picked.clone(), render.clone());
    select.connect_toggled(move |b| {
        sb.set_revealed(b.is_active());
        if !b.is_active() {
            pk.borrow_mut().clear();
            r();
        }
    });
    let (pk, sh, r) = (picked.clone(), shown.clone(), render.clone());
    sel_all.connect_clicked(move |_| {
        pk.borrow_mut().extend(sh.borrow().iter().filter_map(|m| m["id"].as_i64()));
        r();
    });
    // Bulk chapter actions: resolve chapter ids for the selected series, then one mutation.
    let bulk = {
        let (ctx, picked, select, reload_now) = (ctx.clone(), picked.clone(), select.clone(), reload_now.clone());
        Rc::new(move |filter: &'static str, mutation: &'static str, doing: &'static str, done_msg: &'static str| {
            let ids: Vec<i64> = picked.borrow().iter().copied().collect();
            if ids.is_empty() {
                return ctx.toast("Select some series first");
            }
            let (sel, rn) = (select.clone(), reload_now.clone());
            ctx.task(
                Task { title: format!("{doing} {} series", ids.len()), body: String::new(), counted: ("Syncing trackers for", "series") },
                move |c, report| {
                    let q = format!("query($m:[Int!]!){{chapters(filter:{{mangaId:{{in:$m}}{filter}}}){{nodes{{id}}}}}}");
                    let ch: Vec<i64> = arr(&c.gql(&q, json!({"m": ids}))?["chapters"]["nodes"]).iter().filter_map(|x| x["id"].as_i64()).collect();
                    if !ch.is_empty() {
                        c.gql(mutation, json!({"ids": ch}))?;
                        if mutation.contains("enqueue") {
                            let _ = c.gql("mutation{startDownloader(input:{}){clientMutationId}}", json!({}));
                        }
                    }
                    for (i, m) in ids.iter().enumerate() {
                        report(i, ids.len());
                        let _ = c.track_progress(*m);
                    }
                    Ok(ch.len())
                },
                move |r| match r {
                    Ok(n) => {
                        sel.set_active(false);
                        rn();
                        (done_msg.into(), format!("{n} chapters"))
                    }
                    Err(e) => (format!("{doing} failed"), e),
                },
                None,
            );
        })
    };
    let b = bulk.clone();
    b_read.connect_clicked(move |_| b(",isRead:{equalTo:false}", "mutation($ids:[Int!]!){updateChapters(input:{ids:$ids,patch:{isRead:true}}){clientMutationId}}", "Marking read", "Marked read"));
    let b = bulk.clone();
    b_unread.connect_clicked(move |_| b(",isRead:{equalTo:true}", "mutation($ids:[Int!]!){updateChapters(input:{ids:$ids,patch:{isRead:false,lastPageRead:0}}){clientMutationId}}", "Marking unread", "Marked unread"));
    let b = bulk.clone();
    b_dl.connect_clicked(move |_| b(",isRead:{equalTo:false},isDownloaded:{equalTo:false}", "mutation($ids:[Int!]!){enqueueChapterDownloads(input:{ids:$ids}){clientMutationId}}", "Queueing", "Queued"));
    let (c, pk, sh, sel, rn) = (ctx.clone(), picked.clone(), shown.clone(), select.clone(), reload_now.clone());
    b_mig.connect_clicked(move |_| {
        let chosen: Vec<Value> = sh.borrow().iter().filter(|m| m["id"].as_i64().is_some_and(|i| pk.borrow().contains(&i))).cloned().collect();
        sel.set_active(false);
        crate::migrate::start(&c, chosen, Rc::new(rn.clone()));
    });
    let (c, pk, sel, rn) = (ctx.clone(), picked.clone(), select.clone(), reload_now.clone());
    b_rm.connect_clicked(move |_| {
        let ids: Vec<i64> = pk.borrow().iter().copied().collect();
        if ids.is_empty() {
            return c.toast("Select some series first");
        }
        let n = ids.len();
        let ask = adw::AlertDialog::new(Some("Remove from library?"), Some(&format!("{n} series leave the library. Read progress is kept if you add them back.")));
        ask.add_responses(&[("cancel", "Cancel"), ("remove", "Remove")]);
        ask.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
        let (c2, sel, rn) = (c.clone(), sel.clone(), rn.clone());
        ask.connect_response(Some("remove"), move |_, _| {
            sel.set_active(false);
            remove(&c2, ids.clone(), &format!("{n} series"), Rc::new(rn.clone()));
        });
        ask.present(Some(&c.window));
    });
    let (c, pk, sel, rn) = (ctx.clone(), picked.clone(), select.clone(), reload_now.clone());
    b_cats.connect_clicked(move |_| {
        let ids: Vec<i64> = pk.borrow().iter().copied().collect();
        if ids.is_empty() {
            return c.toast("Select some series first");
        }
        bulk_categories(&c, ids, Rc::new({ let (sel, rn) = (sel.clone(), rn.clone()); move || { sel.set_active(false); rn() } }));
    });
    let (c, rf) = (ctx.clone(), refresh.clone());
    update.connect_clicked(move |_| {
        let rf = rf.clone();
        crate::updates::check_library(&c, "Checking library", "mutation{updateLibrary(input:{}){clientMutationId}}", json!({}), move || rf());
    });
    *reload.borrow_mut() = Some(refresh.clone());
    (root.upcast(), refresh)
}

/// Take series out of the library, with Undo. `what` names them in the toast.
fn remove(ctx: &Ctx, ids: Vec<i64>, what: &str, reload: Rc<dyn Fn()>) {
    const SET: &str = "mutation($ids:[Int!]!,$on:Boolean!){updateMangas(input:{ids:$ids,patch:{inLibrary:$on}}){clientMutationId}}";
    let (back, what2, rl) = (ids.clone(), what.to_string(), reload.clone());
    ctx.task(
        Task { title: format!("Removing {what}"), body: String::new(), counted: ("", "") },
        move |c, _| c.gql(SET, json!({"ids": ids, "on": false})),
        move |r| match r {
            Ok(_) => {
                rl();
                (format!("Removed {what2}"), "Read progress is kept".into())
            }
            Err(e) => (format!("Couldn't remove {what2}"), e),
        },
        Some(Undo {
            run: std::sync::Arc::new(move |c| c.gql(SET, json!({"ids": back, "on": true})).map(|_| ())),
            done: reload,
            title: "Back in the library".into(),
        }),
    );
}

/// Set categories for several series: checked = add, unchecked = remove (a mixed check starts unchecked-inconsistent).
fn bulk_categories(ctx: &Ctx, ids: Vec<i64>, done: Rc<dyn Fn()>) {
    let c2 = ctx.clone();
    ctx.run(
        move |c| c.gql("query($m:[Int!]!){categories{nodes{id name}} mangas(filter:{id:{in:$m}}){nodes{id categories{nodes{id}}}}}", json!({"m": ids})),
        move |v| {
            let cats: Vec<Value> = arr(&v["categories"]["nodes"]).into_iter().filter(|c| c["id"].as_i64() != Some(0)).collect();
            if cats.is_empty() {
                return c2.toast("No categories yet (Settings → Categories)");
            }
            let mangas = arr(&v["mangas"]["nodes"]);
            let ids: Vec<i64> = mangas.iter().filter_map(|m| m["id"].as_i64()).collect();
            let boxv = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).build();
            let mut checks = vec![];
            for cat in &cats {
                let cid = cat["id"].as_i64().unwrap_or(0);
                let have = mangas.iter().filter(|m| arr(&m["categories"]["nodes"]).iter().any(|x| x["id"].as_i64() == Some(cid))).count();
                let cb = gtk::CheckButton::builder().label(s(&cat["name"])).active(have == mangas.len() && have > 0).inconsistent(have > 0 && have < mangas.len()).build();
                cb.connect_toggled(|b| b.set_inconsistent(false));
                boxv.append(&cb);
                checks.push((cid, cb));
            }
            let ask = adw::AlertDialog::new(Some("Categories"), Some(&format!("For {} series. Mixed boxes are left as they are.", ids.len())));
            ask.set_extra_child(Some(&boxv));
            ask.add_responses(&[("cancel", "Cancel"), ("apply", "Apply")]);
            ask.set_response_appearance("apply", adw::ResponseAppearance::Suggested);
            let c3 = c2.clone();
            ask.connect_response(Some("apply"), move |_, _| {
                let add: Vec<i64> = checks.iter().filter(|(_, b)| !b.is_inconsistent() && b.is_active()).map(|(i, _)| *i).collect();
                let remove: Vec<i64> = checks.iter().filter(|(_, b)| !b.is_inconsistent() && !b.is_active()).map(|(i, _)| *i).collect();
                let (ids, done) = (ids.clone(), done.clone());
                c3.run(move |c| c.gql("mutation($ids:[Int!]!,$p:UpdateMangaCategoriesPatchInput!){updateMangasCategories(input:{ids:$ids,patch:$p}){clientMutationId}}", json!({"ids": ids, "p": {"addToCategories": add, "removeFromCategories": remove}})), move |_| done());
            });
            ask.present(Some(&c2.window));
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_reorder() {
        assert_eq!(super::move_before(&[1, 2, 3, 4], 4, 2), vec![1, 4, 2, 3]);
        assert_eq!(super::move_before(&[1, 2, 3, 4], 1, 4), vec![2, 3, 1, 4]);
        assert_eq!(super::move_before(&[1, 2], 2, 2), vec![1, 2]);
    }

    #[test]
    fn library_search_syntax() {
        let t = "Blink Master of the Magic Academy Eunmilhi Action Fantasy Comix";
        assert!(query_matches(t, ""));
        assert!(query_matches(t, "blink fantasy"));
        assert!(!query_matches(t, "blink romance"));
        assert!(!query_matches(t, "blink -fantasy"));
        assert!(query_matches(t, "\"magic academy\""));
        assert!(!query_matches(t, "\"academy magic\""));
        assert!(!query_matches(t, "-\"magic academy\""));
    }
}

/// A "Continue reading" card: small cover, serif title, next chapter, progress rule and a Continue button (the
/// first card's is the view's one primary action).
fn continue_card(ctx: &Ctx, m: &Value, primary: bool) -> gtk::Widget {
    let id = m["id"].as_i64().unwrap_or(0);
    let next = m["firstUnreadChapter"]["id"].as_i64().unwrap_or(0);
    let card = gtk::Box::builder().spacing(16).build();
    card.add_css_class("continue-card");
    let cover = crate::thumb(ctx, &s(&m["thumbnailUrl"]), 60, 90, gtk::ContentFit::Cover);
    cover.add_css_class("cover");
    cover.set_overflow(gtk::Overflow::Hidden);
    card.append(&cover);
    let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).hexpand(true).valign(gtk::Align::Center).build();
    let title = gtk::Label::builder().label(crate::title_of(m)).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build();
    title.add_css_class("continue-title");
    text.append(&title);
    let sub = gtk::Label::builder().label(format!("Next: {}", s(&m["firstUnreadChapter"]["name"]))).xalign(0.0).ellipsize(gtk::pango::EllipsizeMode::End).build();
    sub.add_css_class("caption");
    sub.add_css_class("dim-label");
    text.append(&sub);
    let total = m["chapters"]["totalCount"].as_i64().unwrap_or(0);
    let unread = m["unreadCount"].as_i64().unwrap_or(0);
    if total > 0 {
        let rule = gtk::ProgressBar::builder().fraction((total - unread).max(0) as f64 / total as f64).margin_top(4).build();
        rule.add_css_class("progress-rule");
        text.append(&rule);
    }
    card.append(&text);
    let b = gtk::Button::builder().label(if primary { "Continue" } else { "Resume" }).valign(gtk::Align::Center).build();
    if primary {
        b.add_css_class("suggested-action");
    }
    let c = ctx.clone();
    b.connect_clicked(move |_| details::read_chapter(&c, id, next));
    card.append(&b);
    // The rest of the card opens the series.
    let click = gtk::GestureClick::new();
    let c = ctx.clone();
    click.connect_released(move |_, _, _, _| details::open(&c, id));
    text.add_controller(click);
    card.upcast()
}
