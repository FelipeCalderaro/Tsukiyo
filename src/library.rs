//! Library (SPEC §8.1, §8.2, §14.2) and opening local files.
use crate::reader::{self, Open};
use crate::{Ctx, arr, card, details, ebook, flowbox, row, s, scrolled};
use adw::prelude::*;
use gtk::{gio, glib};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

const Q: &str = "{mangas(condition:{inLibrary:true}){nodes{id title thumbnailUrl unreadCount downloadCount inLibraryAt genre author status
  source{displayName lang} categories{nodes{id}} meta{key value} latestReadChapter{name lastReadAt}}}
  categories{nodes{id name order}}}";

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
    let search = gtk::SearchEntry::builder().placeholder_text("Search title, author, genre").hexpand(true).build();
    let category = gtk::DropDown::from_strings(&["All categories"]);
    let sort = gtk::DropDown::from_strings(&["Title", "Unread", "Recently added", "Recently read"]);
    sort.set_selected(ctx.pref_n("md.library.sort", 0) as u32);
    let desc = gtk::ToggleButton::builder().icon_name("view-sort-descending-symbolic").tooltip_text("Reverse sort order").active(ctx.pref("md.library.sort_desc", "false") == "true").build();
    let source = gtk::DropDown::from_strings(&["All sources"]);
    let lang = gtk::DropDown::from_strings(&["All languages"]);
    let filter = gtk::DropDown::from_strings(&["All", "Unread", "Read", "Downloaded", "Hidden"]);
    let list_view = gtk::ToggleButton::builder().icon_name("view-list-symbolic").tooltip_text("List view").active(ctx.pref("md.library.view", "grid") == "list").build();
    let update = gtk::Button::builder().icon_name("view-refresh-symbolic").tooltip_text("Check for new chapters").build();
    let open = gtk::MenuButton::builder().icon_name("document-open-symbolic").tooltip_text("Open local file").build();
    let menu = gio::Menu::new();
    menu.append(Some("Open file (CBZ, CBR, CB7, EPUB, MOBI, FB2, PDF)…"), Some("lib.open-file"));
    menu.append(Some("Open image folder…"), Some("lib.open-folder"));
    open.set_menu_model(Some(&menu));

    let bar = gtk::Box::builder().spacing(6).margin_start(12).margin_end(12).margin_top(6).build();
    for w in [search.upcast_ref::<gtk::Widget>(), category.upcast_ref(), source.upcast_ref(), lang.upcast_ref(), filter.upcast_ref(), sort.upcast_ref(), desc.upcast_ref(), list_view.upcast_ref(), update.upcast_ref(), open.upcast_ref()] {
        bar.append(w);
    }
    let grid = flowbox();
    grid.set_max_children_per_line(ctx.pref_n("md.library.columns", 10) as u32);
    let list = crate::boxed_list();
    let views = gtk::Stack::new();
    views.add_named(&scrolled(&grid), Some("grid"));
    views.add_named(&scrolled(&crate::column(&list)), Some("list"));
    let empty = adw::StatusPage::builder().icon_name("view-grid-symbolic").title("Your library is empty").description("Add manga from Browse, or open a local file.").build();
    views.add_named(&empty, Some("empty"));
    let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
    root.append(&bar);
    root.append(&views);

    let group = gio::SimpleActionGroup::new();
    for (name, folder) in [("open-file", false), ("open-folder", true)] {
        let a = gio::SimpleAction::new(name, None);
        let c = ctx.clone();
        a.connect_activate(move |_, _| file_dialog(&c, folder));
        group.add_action(&a);
    }
    root.insert_action_group("lib", Some(&group));

    let state: Rc<RefCell<Option<State>>> = Rc::default();
    // Filled in below; lets context-menu actions reload the library.
    let reload: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::default();
    let render: Rc<dyn Fn()> = {
        let (ctx, state, grid, list, views, reload, empty) = (ctx.clone(), state.clone(), grid.clone(), list.clone(), views.clone(), reload.clone(), empty.clone());
        let (search, category, sort, source, lang, filter, list_view, desc) = (search.clone(), category.clone(), sort.clone(), source.clone(), lang.clone(), filter.clone(), list_view.clone(), desc.clone());
        Rc::new(move || {
            let st = state.borrow();
            let Some(st) = st.as_ref() else { return };
            let q = search.text().to_lowercase();
            let cat = (category.selected() as usize).checked_sub(1).and_then(|i| st.cats.get(i)).and_then(|c| c["id"].as_i64());
            let src = source.selected_item().and_downcast::<gtk::StringObject>().map(|s| s.string().to_string()).filter(|_| source.selected() > 0);
            let lng = lang.selected_item().and_downcast::<gtk::StringObject>().map(|s| s.string().to_string()).filter(|_| lang.selected() > 0);
            let mut items: Vec<&Value> = st.data["mangas"]["nodes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|m| {
                    let hidden = meta(m, "md.hidden").as_deref() == Some("true");
                    let ok_filter = match filter.selected() {
                        1 => m["unreadCount"].as_i64().unwrap_or(0) > 0,
                        2 => m["unreadCount"].as_i64().unwrap_or(0) == 0,
                        3 => m["downloadCount"].as_i64().unwrap_or(0) > 0,
                        4 => hidden,
                        _ => true,
                    };
                    let text = format!("{} {} {}", s(&m["title"]), s(&m["author"]), arr(&m["genre"]).iter().map(s).collect::<Vec<_>>().join(" ")).to_lowercase();
                    ok_filter
                        && (filter.selected() == 4 || !hidden)
                        && (q.is_empty() || text.contains(&q))
                        && cat.is_none_or(|c| arr(&m["categories"]["nodes"]).iter().any(|x| x["id"].as_i64() == Some(c)))
                        && src.as_ref().is_none_or(|x| *x == s(&m["source"]["displayName"]))
                        && lng.as_ref().is_none_or(|x| *x == s(&m["source"]["lang"]))
                })
                .collect();
            let num = |v: &Value| s(v).parse::<i64>().unwrap_or(0);
            match sort.selected() {
                1 => items.sort_by_key(|m| -m["unreadCount"].as_i64().unwrap_or(0)),
                2 => items.sort_by_key(|m| -num(&m["inLibraryAt"])),
                3 => items.sort_by_key(|m| -num(&m["latestReadChapter"]["lastReadAt"])),
                _ => items.sort_by_key(|m| s(&m["title"]).to_lowercase()),
            }
            if desc.is_active() {
                items.reverse();
            }
            grid.remove_all();
            list.remove_all();
            let as_list = list_view.is_active();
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
            for m in items {
                let id = m["id"].as_i64().unwrap_or(0);
                let unread = m["unreadCount"].as_i64().unwrap_or(0);
                let widget: gtk::Widget = if as_list {
                    let r = row(&s(&m["title"]), &format!("{} · {unread} unread · {} downloaded · last read: {}", s(&m["source"]["displayName"]), m["downloadCount"], s(&m["latestReadChapter"]["name"])));
                    r.set_activatable(true);
                    let c = ctx.clone();
                    r.connect_activated(move |_| details::open(&c, id));
                    list.append(&r);
                    r.upcast()
                } else {
                    let w = card(&ctx, &s(&m["title"]), &s(&m["thumbnailUrl"]), (unread > 0).then(|| unread.to_string()));
                    grid.append(&w);
                    let child = w.parent().unwrap();
                    let c = ctx.clone();
                    let click = gtk::GestureClick::new();
                    click.connect_released(move |_, _, _, _| details::open(&c, id));
                    child.add_controller(click);
                    child
                };
                // Context menu: hide / remove (right click or long press).
                let hidden = meta(m, "md.hidden").as_deref() == Some("true");
                let menu = gio::Menu::new();
                menu.append(Some(if hidden { "Unhide" } else { "Hide" }), Some("item.hide"));
                menu.append(Some("Remove from library"), Some("item.remove"));
                let g = gio::SimpleActionGroup::new();
                let a = gio::SimpleAction::new("hide", None);
                let (c, rl) = (ctx.clone(), reload.clone());
                a.connect_activate(move |_, _| { let rl = rl.borrow().clone(); c.run(move |cl| cl.gql("mutation($i:Int!,$v:String!){setMangaMeta(input:{meta:{mangaId:$i,key:\"md.hidden\",value:$v}}){clientMutationId}}", json!({"i": id, "v": (!hidden).to_string()})), move |_| { if let Some(r) = rl { r() } }) });
                g.add_action(&a);
                let a = gio::SimpleAction::new("remove", None);
                let (c, rl) = (ctx.clone(), reload.clone());
                a.connect_activate(move |_, _| { let rl = rl.borrow().clone(); c.run(move |cl| cl.gql("mutation($i:Int!){updateManga(input:{id:$i,patch:{inLibrary:false}}){clientMutationId}}", json!({"i": id})), move |_| { if let Some(r) = rl { r() } }) });
                g.add_action(&a);
                widget.insert_action_group("item", Some(&g));
                // Popover created on demand and unparented on close, so rebuilding the grid never leaves one attached.
                let popup = Rc::new(move |w: &gtk::Widget, x: f64, y: f64| {
                    let pop = gtk::PopoverMenu::from_model(Some(&menu));
                    pop.set_parent(w);
                    pop.set_has_arrow(false);
                    pop.set_pointing_to(Some(&gtk::gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
                    pop.connect_closed(|p| {
                        let p = p.clone();
                        glib::idle_add_local_once(move || p.unparent());
                    });
                    pop.popup();
                });
                let right = gtk::GestureClick::builder().button(3).build();
                let p = popup.clone();
                right.connect_pressed(move |g, _, x, y| { if let Some(w) = g.widget() { p(&w, x, y) } });
                widget.add_controller(right);
                let long = gtk::GestureLongPress::new();
                long.connect_pressed(move |g, x, y| { if let Some(w) = g.widget() { popup(&w, x, y) } });
                widget.add_controller(long);
            }
        })
    };

    let refresh: Rc<dyn Fn()> = {
        let (ctx, state, render, category, source, lang) = (ctx.clone(), state.clone(), render.clone(), category.clone(), source.clone(), lang.clone());
        Rc::new(move || {
            let (state, render, category, source, lang) = (state.clone(), render.clone(), category.clone(), source.clone(), lang.clone());
            ctx.run(|c| c.gql(Q, json!({})), move |data| {
                let cats: Vec<Value> = arr(&data["categories"]["nodes"]).into_iter().filter(|c| c["id"].as_i64() != Some(0)).collect();
                let names: Vec<String> = std::iter::once("All categories".to_string()).chain(cats.iter().map(|c| s(&c["name"]))).collect();
                let mut srcs: Vec<String> = arr(&data["mangas"]["nodes"]).iter().map(|m| s(&m["source"]["displayName"])).collect();
                srcs.sort();
                srcs.dedup();
                let mut langs: Vec<String> = arr(&data["mangas"]["nodes"]).iter().map(|m| s(&m["source"]["lang"])).collect();
                langs.sort();
                langs.dedup();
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
    // Ctrl+F jumps to the library search.
    let keys = gtk::ShortcutController::new();
    keys.set_scope(gtk::ShortcutScope::Local);
    let s2 = search.clone();
    keys.add_shortcut(gtk::Shortcut::new(gtk::ShortcutTrigger::parse_string("<Control>f"), Some(gtk::CallbackAction::new(move |_, _| { s2.grab_focus(); glib::Propagation::Stop }))));
    root.add_controller(keys);
    let (r, c) = (render.clone(), ctx.clone());
    list_view.connect_toggled(move |b| {
        c.set_pref("md.library.view", if b.is_active() { "list" } else { "grid" });
        r()
    });
    let (c, rf) = (ctx.clone(), refresh.clone());
    update.connect_clicked(move |_| {
        let rf = rf.clone();
        let c2 = c.clone();
        c.run(|cl| cl.gql("mutation{updateLibrary(input:{}){clientMutationId}}", json!({})), move |_| {
            c2.toast("Library update started");
            rf()
        });
    });
    *reload.borrow_mut() = Some(refresh.clone());
    (root.upcast(), refresh)
}
