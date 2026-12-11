//! Browse (SPEC §8.4, §14.3; Komikku Browse): per-source popular/latest/search with filters, paging, recent and saved
//! searches, pinned sources, source settings, bulk add; plus Global search and Feed (src/search.rs).
use crate::{Ctx, arr, flowbox, s, scrolled, search};
use adw::prelude::*;
use gtk::gio;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

type Collect = Box<dyn Fn() -> Option<Value>>;

/// Build widgets for a source's filter list; returns collectors producing FilterChangeInput for non-default values.
fn filter_widgets(filters: &[Value], parent: &gtk::Box) -> Vec<Collect> {
    let mut out: Vec<Collect> = vec![];
    for (pos, f) in filters.iter().enumerate() {
        let name = s(&f["name"]);
        match s(&f["__typename"]).as_str() {
            "HeaderFilter" => {
                let l = gtk::Label::builder().label(name).xalign(0.0).build();
                l.add_css_class("heading");
                parent.append(&l);
            }
            "SeparatorFilter" => parent.append(&gtk::Separator::new(gtk::Orientation::Horizontal)),
            "CheckBoxFilter" => {
                let d = f["cb"] == true;
                let w = gtk::CheckButton::builder().label(name).active(d).build();
                parent.append(&w);
                out.push(Box::new(move || (w.is_active() != d).then(|| json!({"position": pos, "checkBoxState": w.is_active()}))));
            }
            "TriStateFilter" => {
                let states = ["IGNORE", "INCLUDE", "EXCLUDE"];
                let d = states.iter().position(|x| f["tri"] == *x).unwrap_or(0) as u32;
                let row = gtk::Box::builder().spacing(6).build();
                row.append(&gtk::Label::builder().label(name).hexpand(true).xalign(0.0).build());
                let w = gtk::DropDown::from_strings(&["Any", "Include", "Exclude"]);
                w.set_selected(d);
                row.append(&w);
                parent.append(&row);
                out.push(Box::new(move || (w.selected() != d).then(|| json!({"position": pos, "triState": states[w.selected() as usize]}))));
            }
            "TextFilter" => {
                let d = s(&f["text"]);
                let w = gtk::Entry::builder().placeholder_text(&name).text(&d).build();
                parent.append(&w);
                out.push(Box::new(move || (w.text() != d).then(|| json!({"position": pos, "textState": w.text().to_string()}))));
            }
            "SelectFilter" => {
                let vals: Vec<String> = arr(&f["values"]).iter().map(s).collect();
                let d = f["sel"].as_u64().unwrap_or(0) as u32;
                let row = gtk::Box::builder().spacing(6).build();
                row.append(&gtk::Label::builder().label(name).hexpand(true).xalign(0.0).build());
                let w = gtk::DropDown::from_strings(&vals.iter().map(String::as_str).collect::<Vec<_>>());
                w.set_selected(d);
                row.append(&w);
                parent.append(&row);
                out.push(Box::new(move || (w.selected() != d).then(|| json!({"position": pos, "selectState": w.selected()}))));
            }
            "SortFilter" => {
                let vals: Vec<String> = arr(&f["values"]).iter().map(s).collect();
                let (di, da) = (f["sort"]["index"].as_u64().map(|x| x as u32), f["sort"]["ascending"] == true);
                let row = gtk::Box::builder().spacing(6).build();
                row.append(&gtk::Label::builder().label(name).hexpand(true).xalign(0.0).build());
                let w = gtk::DropDown::from_strings(&vals.iter().map(String::as_str).collect::<Vec<_>>());
                w.set_selected(di.unwrap_or(0));
                let asc = gtk::ToggleButton::builder().icon_name("view-sort-ascending-symbolic").tooltip_text("Ascending").active(da).build();
                row.append(&w);
                row.append(&asc);
                parent.append(&row);
                out.push(Box::new(move || (Some(w.selected()) != di || asc.is_active() != da).then(|| json!({"position": pos, "sortState": {"index": w.selected(), "ascending": asc.is_active()}}))));
            }
            "GroupFilter" => {
                let exp = gtk::Expander::builder().label(name).build();
                let inner = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).margin_start(12).build();
                exp.set_child(Some(&inner));
                parent.append(&exp);
                for child in filter_widgets(&arr(&f["filters"]), &inner) {
                    out.push(Box::new(move || child().map(|c| json!({"position": pos, "groupChange": c}))));
                }
            }
            _ => {}
        }
    }
    out
}

// `default` has a different type per filter kind, so each kind aliases it.
const LEAF: &str = "__typename ... on HeaderFilter{name} ... on SeparatorFilter{name} ... on CheckBoxFilter{name cb: default} ... on TriStateFilter{name tri: default}
  ... on TextFilter{name text: default} ... on SelectFilter{name sel: default values} ... on SortFilter{name values sort: default{index ascending}}";

fn filters_query() -> String {
    format!("query($s:LongString!){{source(id:$s){{filters{{{LEAF} ... on GroupFilter{{name filters{{{LEAF}}}}}}}}}}}")
}

/// Browse tab: Sources | Global search | Feed. Returns the widget and a hook to run a global search (tag search).
pub fn page(ctx: &Ctx) -> (gtk::Widget, Rc<dyn Fn(&str)>) {
    // Not homogeneous: a hidden mode's toolbar must not set the window's minimum width.
    let stack = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).hhomogeneous(false).vhomogeneous(false).build();
    stack.add_titled(&source_view(ctx), Some("sources"), "Sources");
    let (global, run_global) = search::global(ctx, None, "", Some("en".into()));
    stack.add_titled(&global, Some("global"), "Global search");
    let (feed, load_feed) = search::feed(ctx);
    stack.add_titled(&feed, Some("feed"), "Feed");
    stack.set_visible_child_name("sources");
    let switcher = gtk::StackSwitcher::builder().stack(&stack).halign(gtk::Align::Start).build();
    // Narrow tiles: the switcher scrolls instead of setting the window's minimum width. The page margin sits outside
    // the scroller so the control never runs to the window edge (32 px, 16 when narrow).
    let switcher = gtk::ScrolledWindow::builder().child(&switcher).vscrollbar_policy(gtk::PolicyType::Never).propagate_natural_width(true).margin_top(24).build();
    let bp = crate::narrow();
    crate::page_margins(&bp, &[switcher.upcast_ref()]);
    let feed_loaded = Rc::new(Cell::new(false));
    stack.connect_visible_child_name_notify(move |st| {
        if st.visible_child_name().as_deref() == Some("feed") && !feed_loaded.replace(true) {
            load_feed();
        }
    });
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.append(&switcher);
    root.append(&stack);
    // Dev only: MD_BROWSE=sources|global|feed picks the sub-page (screenshots).
    if let (true, Ok(t)) = (cfg!(debug_assertions), std::env::var("MD_BROWSE")) {
        stack.set_visible_child_name(&t);
    }
    let st = stack.clone();
    let run: Rc<dyn Fn(&str)> = Rc::new(move |q: &str| {
        st.set_visible_child_name("global");
        run_global(q);
    });
    (root.upcast(), run)
}

/// Saved search: query + raw FilterChangeInput list, replayed as-is (Komikku saved-search chips).
fn saved_key(src: &str) -> String {
    format!("md.saved.{src}")
}

fn source_view(ctx: &Ctx) -> gtk::Widget {
    let sources: Rc<RefCell<Vec<Value>>> = Rc::default();
    let lang = gtk::DropDown::from_strings(&["All languages"]);
    let source = gtk::DropDown::from_strings(&[]);
    source.set_enable_search(true);
    source.set_expression(Some(gtk::PropertyExpression::new(gtk::StringObject::static_type(), None::<gtk::Expression>, "string")));
    let pin = gtk::ToggleButton::builder().icon_name("non-starred-symbolic").tooltip_text("Pin this source (listed first; Global search can search pinned sources only)").build();
    pin.update_property(&[gtk::accessible::Property::Label("Pin source")]);
    let settings = gtk::Button::builder().icon_name("emblem-system-symbolic").tooltip_text("Source settings").visible(false).build();
    settings.update_property(&[gtk::accessible::Property::Label("Source settings")]);
    let popular = gtk::Button::with_label("Popular");
    let latest = gtk::Button::with_label("Latest");
    let search = gtk::SearchEntry::builder().placeholder_text("Search source").hexpand(true).width_chars(24).build();
    let filters_box = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).margin_start(12).margin_end(12).margin_top(12).margin_bottom(12).build();
    let filters_btn = gtk::MenuButton::builder().label("Filters").tooltip_text("Source filters (applied to Search)").popover(&gtk::Popover::builder().child(&gtk::ScrolledWindow::builder().child(&filters_box).propagate_natural_height(true).max_content_height(600).min_content_width(320).build()).build()).build();
    let save = gtk::Button::builder().icon_name("bookmark-new-symbolic").tooltip_text("Save this search (query and filters)").build();
    save.update_property(&[gtk::accessible::Property::Label("Save search")]);
    let recent_box = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).build();
    let recent_pop = gtk::Popover::builder().child(&recent_box).build();
    let recent = gtk::MenuButton::builder().icon_name("document-open-recent-symbolic").tooltip_text("Recent searches").popover(&recent_pop).build();
    let select = gtk::ToggleButton::builder().icon_name("selection-mode-symbolic").tooltip_text("Select several to add to the library").build();
    select.update_property(&[gtk::accessible::Property::Label("Select")]);
    // Two rows: which source (and its listings), then searching it.
    let bar = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8).margin_top(16).build();
    let row1 = crate::wrap_bar(6);
    source.set_hexpand(true);
    let icons = crate::icon_group(&[pin.upcast_ref(), settings.upcast_ref(), select.upcast_ref()]);
    for w in [lang.upcast_ref::<gtk::Widget>(), source.upcast_ref(), popular.upcast_ref(), latest.upcast_ref(), icons.upcast_ref()] {
        row1.append(w);
    }
    let row2 = crate::wrap_bar(6);
    let icons2 = crate::icon_group(&[recent.upcast_ref(), save.upcast_ref()]);
    for w in [search.upcast_ref::<gtk::Widget>(), filters_btn.upcast_ref(), icons2.upcast_ref()] {
        row2.append(w);
    }
    bar.append(&row1);
    bar.append(&row2);
    // Saved searches as chips under the bar.
    let chips = gtk::Box::builder().spacing(6).margin_top(8).visible(false).build();
    crate::page_margins(&crate::narrow(), &[bar.upcast_ref(), chips.upcast_ref()]);
    let grid = flowbox();
    let more = gtk::Button::builder().label("Load more").halign(gtk::Align::Center).margin_bottom(12).visible(false).build();
    let spinner = gtk::Spinner::builder().spinning(true).width_request(32).height_request(32).margin_top(24).visible(false).build();
    let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
    content.append(&grid);
    content.append(&spinner);
    content.append(&more);
    // Bulk add bar (selection mode).
    let picked: Rc<RefCell<Vec<(i64, gtk::Widget)>>> = Rc::default();
    let add_bar = gtk::ActionBar::builder().revealed(false).build();
    let picked_label = gtk::Label::new(Some("0 selected"));
    let add_btn = gtk::Button::with_label("Add to library");
    add_btn.add_css_class("suggested-action");
    add_bar.set_center_widget(Some(&picked_label));
    add_bar.pack_end(&add_btn);
    let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
    root.append(&bar);
    root.append(&gtk::ScrolledWindow::builder().child(&chips).vscrollbar_policy(gtk::PolicyType::Never).build());
    root.append(&scrolled(&content));
    root.append(&add_bar);

    let collectors: Rc<RefCell<Vec<Collect>>> = Rc::default();
    // (type, query, page, saved filters overriding the widgets)
    let last: Rc<RefCell<(&'static str, String, i64, Option<Vec<Value>>)>> = Rc::new(RefCell::new(("POPULAR", String::new(), 1, None)));
    let busy = Rc::new(Cell::new(false));

    let visible_sources = {
        let (sources, lang, ctx) = (sources.clone(), lang.clone(), ctx.clone());
        move || -> Vec<Value> {
            let l = lang.selected_item().and_downcast::<gtk::StringObject>().map(|s| s.string().to_string()).filter(|_| lang.selected() > 0);
            let pins = search::pinned(&ctx);
            let mut v: Vec<Value> = sources.borrow().iter().filter(|s2| l.as_ref().is_none_or(|l| *l == s(&s2["lang"]))).cloned().collect();
            v.sort_by_key(|x| !pins.contains(&s(&x["id"]))); // stable: pinned first, alphabetical within
            v
        }
    };
    let current = {
        let (vs, source) = (visible_sources.clone(), source.clone());
        move || vs().get(source.selected() as usize).cloned()
    };
    let current_source = {
        let c = current.clone();
        move || c().map(|v| s(&v["id"]))
    };

    let fetch: Rc<dyn Fn(bool)> = {
        let (ctx, grid, more, spinner, collectors, last, busy, cur, select, picked, picked_label) = (ctx.clone(), grid.clone(), more.clone(), spinner.clone(), collectors.clone(), last.clone(), busy.clone(), current.clone(), select.clone(), picked.clone(), picked_label.clone());
        Rc::new(move |append: bool| {
            let Some(srcv) = cur() else { return ctx.toast("No sources installed — add some under Extensions") };
            let src = s(&srcv["id"]);
            if busy.replace(true) {
                return;
            }
            if !append {
                grid.remove_all();
                picked.borrow_mut().clear();
                picked_label.set_label("0 selected");
                last.borrow_mut().2 = 1;
            }
            let (kind, query, page, saved) = last.borrow().clone();
            let filters: Vec<Value> = match saved {
                Some(f) => f,
                None if kind == "SEARCH" => collectors.borrow().iter().filter_map(|c| c()).collect(),
                None => vec![],
            };
            spinner.set_visible(true);
            more.set_visible(false);
            let (grid, more, spinner, last, busy, ctx2, select, picked, picked_label) = (grid.clone(), more.clone(), spinner.clone(), last.clone(), busy.clone(), ctx.clone(), select.clone(), picked.clone(), picked_label.clone());
            let (busy2, spinner2) = (busy.clone(), spinner.clone());
            ctx.run_or(
                move |c| {
                    c.gql(
                        "mutation($s:LongString!,$t:FetchSourceMangaType!,$p:Int!,$q:String,$f:[FilterChangeInput!]){fetchSourceManga(input:{source:$s,type:$t,page:$p,query:$q,filters:$f}){hasNextPage mangas{id title thumbnailUrl inLibrary}}}",
                        json!({"s": src, "t": kind, "p": page, "q": if query.is_empty() { Value::Null } else { json!(query) }, "f": if filters.is_empty() { Value::Null } else { json!(filters) }}),
                    )
                },
                move |v| {
                    busy.set(false);
                    spinner.set_visible(false);
                    let r = &v["fetchSourceManga"];
                    for m in arr(&r["mangas"]) {
                        let id = m["id"].as_i64().unwrap_or(0);
                        // In selection mode a click toggles the card instead of opening it.
                        let slot: Rc<RefCell<Option<gtk::Widget>>> = Rc::default();
                        let (select, picked, picked_label, slot2, c3) = (select.clone(), picked.clone(), picked_label.clone(), slot.clone(), ctx2.clone());
                        let pick: search::Pick = Rc::new(move |_, _| {
                            if !select.is_active() {
                                return crate::details::open(&c3, id);
                            }
                            let Some(w) = slot2.borrow().clone() else { return };
                            let mut p = picked.borrow_mut();
                            if let Some(i) = p.iter().position(|(x, _)| *x == id) {
                                p.remove(i);
                                w.remove_css_class("picked");
                            } else {
                                p.push((id, w.clone()));
                                w.add_css_class("picked");
                            }
                            picked_label.set_label(&format!("{} selected", p.len()));
                        });
                        let w = search::manga_card(&ctx2, &m, &srcv, Some(pick));
                        *slot.borrow_mut() = Some(w.clone());
                        grid.append(&w);
                    }
                    last.borrow_mut().2 += 1;
                    more.set_visible(r["hasNextPage"] == true);
                    if grid.first_child().is_none() {
                        ctx2.toast("No results");
                    }
                },
                move |_| {
                    busy2.set(false);
                    spinner2.set_visible(false);
                },
            );
        })
    };

    let load_recent: Rc<dyn Fn()> = {
        let (ctx, recent_box, recent_pop, search, fetch, last, cur) = (ctx.clone(), recent_box.clone(), recent_pop.clone(), search.clone(), fetch.clone(), last.clone(), current_source.clone());
        Rc::new(move || {
            while let Some(c) = recent_box.first_child() {
                recent_box.remove(&c);
            }
            let Some(src) = cur() else { return };
            let items: Vec<String> = serde_json::from_str(&ctx.pref(&format!("md.recent.{src}"), "[]")).unwrap_or_default();
            if items.is_empty() {
                recent_box.append(&gtk::Label::new(Some("No recent searches")));
            }
            for q in items {
                let b = gtk::Button::builder().label(&q).build();
                b.add_css_class("flat");
                let (search, fetch, last, pop) = (search.clone(), fetch.clone(), last.clone(), recent_pop.clone());
                b.connect_clicked(move |_| {
                    pop.popdown();
                    search.set_text(&q);
                    *last.borrow_mut() = ("SEARCH", q.clone(), 1, None);
                    fetch(false);
                });
                recent_box.append(&b);
            }
        })
    };

    let load_chips: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::default();
    let chips_fn: Rc<dyn Fn()> = {
        let (ctx, chips, search, fetch, last, cur, lc) = (ctx.clone(), chips.clone(), search.clone(), fetch.clone(), last.clone(), current_source.clone(), load_chips.clone());
        Rc::new(move || {
            while let Some(c) = chips.first_child() {
                chips.remove(&c);
            }
            let Some(src) = cur() else { return chips.set_visible(false) };
            let saved: Vec<Value> = serde_json::from_str(&ctx.pref(&saved_key(&src), "[]")).unwrap_or_default();
            chips.set_visible(!saved.is_empty());
            for (i, sv) in saved.iter().enumerate() {
                let b = gtk::Button::builder().label(s(&sv["name"])).tooltip_text("Run saved search · right-click to delete").build();
                b.add_css_class("chip");
                let (search, fetch, last, q, f) = (search.clone(), fetch.clone(), last.clone(), s(&sv["query"]), arr(&sv["filters"]));
                b.connect_clicked(move |_| {
                    search.set_text(&q);
                    *last.borrow_mut() = ("SEARCH", q.clone(), 1, Some(f.clone()));
                    fetch(false);
                });
                let (c2, src2, lc2) = (ctx.clone(), src.clone(), lc.clone());
                crate::context_menu(b.upcast_ref(), move || {
                    let menu = gio::Menu::new();
                    menu.append(Some("Delete saved search"), Some("chip.delete"));
                    let g = gio::SimpleActionGroup::new();
                    let a = gio::SimpleAction::new("delete", None);
                    let (c3, src3, lc3) = (c2.clone(), src2.clone(), lc2.clone());
                    a.connect_activate(move |_, _| {
                        let mut v: Vec<Value> = serde_json::from_str(&c3.pref(&saved_key(&src3), "[]")).unwrap_or_default();
                        if i < v.len() {
                            v.remove(i);
                        }
                        c3.set_pref(&saved_key(&src3), &serde_json::to_string(&v).unwrap_or_default());
                        if let Some(f) = lc3.borrow().clone() {
                            f()
                        }
                    });
                    g.add_action(&a);
                    (menu, g, "chip")
                });
                chips.append(&b);
            }
        })
    };
    *load_chips.borrow_mut() = Some(chips_fn.clone());

    let on_source: Rc<dyn Fn()> = {
        let (ctx, filters_box, collectors, cur, load_recent, fetch, last, pin, settings, chips_fn) = (ctx.clone(), filters_box.clone(), collectors.clone(), current.clone(), load_recent.clone(), fetch.clone(), last.clone(), pin.clone(), settings.clone(), chips_fn.clone());
        Rc::new(move || {
            while let Some(c) = filters_box.first_child() {
                filters_box.remove(&c);
            }
            collectors.borrow_mut().clear();
            load_recent();
            chips_fn();
            let Some(srcv) = cur() else { return };
            let src = s(&srcv["id"]);
            let pinned = search::pinned(&ctx).contains(&src);
            pin.set_active(pinned);
            pin.set_icon_name(if pinned { "starred-symbolic" } else { "non-starred-symbolic" });
            settings.set_visible(srcv["isConfigurable"] == true);
            ctx.set_pref("md.browse.source", &src);
            let (filters_box, collectors) = (filters_box.clone(), collectors.clone());
            ctx.run(move |c| c.gql(&filters_query(), json!({"s": src})), move |v| {
                let f = arr(&v["source"]["filters"]);
                if f.is_empty() {
                    filters_box.append(&gtk::Label::new(Some("This source has no filters")));
                }
                *collectors.borrow_mut() = filter_widgets(&f, &filters_box);
            });
            *last.borrow_mut() = ("POPULAR", String::new(), 1, None);
            fetch(false);
        })
    };

    let fill_sources: Rc<dyn Fn()> = {
        let (source, vs, on_source, ctx) = (source.clone(), visible_sources.clone(), on_source.clone(), ctx.clone());
        Rc::new(move || {
            let list = vs();
            let pins = search::pinned(&ctx);
            let names: Vec<String> = list.iter().map(|v| format!("{}{}", if pins.contains(&s(&v["id"])) { "★ " } else { "" }, search::label(v))).collect();
            let saved = ctx.pref("md.browse.source", "");
            source.set_model(Some(&gtk::StringList::new(&names.iter().map(String::as_str).collect::<Vec<_>>())));
            if let Some(i) = list.iter().position(|v| s(&v["id"]) == saved) {
                source.set_selected(i as u32);
            }
            on_source();
        })
    };

    let os = on_source.clone();
    source.connect_selected_notify(move |_| os());
    let fs = fill_sources.clone();
    lang.connect_selected_notify(move |_| fs());
    let (c, cur, fs) = (ctx.clone(), current_source.clone(), fill_sources.clone());
    pin.connect_clicked(move |b| {
        let Some(src) = cur() else { return };
        let mut pins = search::pinned(&c);
        pins.retain(|x| *x != src);
        if b.is_active() {
            pins.push(src);
        }
        c.set_pref("md.browse.pinned", &serde_json::to_string(&pins).unwrap_or_default());
        fs(); // re-sort: pinned first
    });
    let (c, cur) = (ctx.clone(), current.clone());
    settings.connect_clicked(move |_| {
        if let Some(v) = cur() {
            source_settings(&c, &v);
        }
    });
    let (f, l) = (fetch.clone(), last.clone());
    popular.connect_clicked(move |_| {
        *l.borrow_mut() = ("POPULAR", String::new(), 1, None);
        f(false)
    });
    let (f, l) = (fetch.clone(), last.clone());
    latest.connect_clicked(move |_| {
        *l.borrow_mut() = ("LATEST", String::new(), 1, None);
        f(false)
    });
    let (f, l, c, cur, lr) = (fetch.clone(), last.clone(), ctx.clone(), current_source.clone(), load_recent.clone());
    search.connect_activate(move |e| {
        let q = e.text().trim().to_string();
        if let Some(src) = cur() {
            if !q.is_empty() {
                let key = format!("md.recent.{src}");
                let mut items: Vec<String> = serde_json::from_str(&c.pref(&key, "[]")).unwrap_or_default();
                items.retain(|x| *x != q);
                items.insert(0, q.clone());
                items.truncate(10);
                c.set_pref(&key, &serde_json::to_string(&items).unwrap());
                lr();
            }
        }
        *l.borrow_mut() = ("SEARCH", q, 1, None);
        f(false)
    });
    // Save search: name it (defaults to the query), store query + current filter changes.
    let (c, cur, coll, se, cf) = (ctx.clone(), current_source.clone(), collectors.clone(), search.clone(), chips_fn.clone());
    save.connect_clicked(move |_| {
        let Some(src) = cur() else { return };
        let filters: Vec<Value> = coll.borrow().iter().filter_map(|f| f()).collect();
        let q = se.text().trim().to_string();
        if q.is_empty() && filters.is_empty() {
            return c.toast("Type a search or set filters first");
        }
        let entry = gtk::Entry::builder().text(if q.is_empty() { "Filtered" } else { &q }).activates_default(true).build();
        let ask = adw::AlertDialog::new(Some("Save search"), Some("Saved searches appear as chips under the search bar for this source."));
        ask.set_extra_child(Some(&entry));
        ask.add_responses(&[("cancel", "Cancel"), ("save", "Save")]);
        ask.set_response_appearance("save", adw::ResponseAppearance::Suggested);
        ask.set_default_response(Some("save"));
        let (c2, cf2) = (c.clone(), cf.clone());
        ask.connect_response(Some("save"), move |_, _| {
            let mut v: Vec<Value> = serde_json::from_str(&c2.pref(&saved_key(&src), "[]")).unwrap_or_default();
            v.push(json!({"name": entry.text().to_string(), "query": q, "filters": filters}));
            c2.set_pref(&saved_key(&src), &serde_json::to_string(&v).unwrap_or_default());
            cf2();
        });
        ask.present(Some(&c.window));
    });
    let f = fetch.clone();
    more.connect_clicked(move |_| f(true));
    let (ab, picked2, pl) = (add_bar.clone(), picked.clone(), picked_label.clone());
    select.connect_toggled(move |b| {
        ab.set_revealed(b.is_active());
        if !b.is_active() {
            for (_, w) in picked2.borrow_mut().drain(..) {
                w.remove_css_class("picked");
            }
            pl.set_label("0 selected");
        }
    });
    let (c, picked2, sel) = (ctx.clone(), picked.clone(), select.clone());
    add_btn.connect_clicked(move |_| {
        let ids: Vec<i64> = picked2.borrow().iter().map(|(i, _)| *i).collect();
        if ids.is_empty() {
            return c.toast("Select some series first");
        }
        let (c2, sel) = (c.clone(), sel.clone());
        let n = ids.len();
        c.run(move |cl| cl.gql("mutation($ids:[Int!]!){updateMangas(input:{ids:$ids,patch:{inLibrary:true}}){clientMutationId}}", json!({"ids": ids})), move |_| {
            c2.toast(format!("Added {n} to library"));
            sel.set_active(false);
        });
    });

    // Sources are loaded lazily the first time the tab is mapped.
    let loaded = Rc::new(Cell::new(false));
    let (c, sources2) = (ctx.clone(), sources.clone());
    root.connect_map(move |_| {
        if loaded.replace(true) {
            return;
        }
        let (sources, lang, fill) = (sources2.clone(), lang.clone(), fill_sources.clone());
        c.run(|cl| search::sources(&cl), move |list| {
            let mut langs: Vec<String> = list.iter().map(|x| s(&x["lang"])).collect();
            langs.sort();
            langs.dedup();
            *sources.borrow_mut() = list;
            lang.set_model(Some(&gtk::StringList::new(&std::iter::once("All languages").chain(langs.iter().map(String::as_str)).collect::<Vec<_>>())));
            fill();
        });
    });
    root.upcast()
}

/// Extension preferences for a configurable source (Komikku: source settings), saved immediately.
pub fn source_settings(ctx: &Ctx, src: &Value) {
    let id = s(&src["id"]);
    let (ctx2, title, sid) = (ctx.clone(), search::label(src), id.clone());
    let q = "query($s:LongString!){source(id:$s){preferences{__typename
      ... on SwitchPreference{key title summary visible enabled sw:currentValue}
      ... on CheckBoxPreference{key title summary visible enabled cb:currentValue}
      ... on EditTextPreference{key title summary visible enabled text:currentValue dialogMessage}
      ... on ListPreference{key title summary visible enabled sel:currentValue entries entryValues}
      ... on MultiSelectListPreference{key title summary visible enabled multi:currentValue entries entryValues}}}}";
    ctx.run(move |c| c.gql(q, json!({"s": id})), move |v| {
        let page = adw::PreferencesPage::new();
        let g = adw::PreferencesGroup::builder().description("Changes apply to this source immediately. Some take effect after Refresh.").build();
        page.add(&g);
        let prefs = arr(&v["source"]["preferences"]);
        if prefs.is_empty() {
            g.add(&crate::row("This source has no settings", ""));
        }
        for (pos, p) in prefs.iter().enumerate() {
            if p["visible"] == false {
                continue;
            }
            let (t, sub) = (s(&p["title"]), s(&p["summary"]));
            let change = {
                let (ctx, sid) = (ctx2.clone(), sid.clone());
                move |patch: Value| {
                    let mut ch = patch;
                    ch["position"] = json!(pos);
                    let sid = sid.clone();
                    ctx.run(move |c| c.gql("mutation($s:LongString!,$c:SourcePreferenceChangeInput!){updateSourcePreference(input:{source:$s,change:$c}){clientMutationId}}", json!({"s": sid, "c": ch})), |_| ());
                }
            };
            let w: gtk::Widget = match s(&p["__typename"]).as_str() {
                "SwitchPreference" | "CheckBoxPreference" => {
                    let sw = p["__typename"] == "SwitchPreference";
                    let r = adw::SwitchRow::builder().title(&t).subtitle(&sub).active(if sw { p["sw"] == true } else { p["cb"] == true }).build();
                    r.connect_active_notify(move |r| change(if sw { json!({"switchState": r.is_active()}) } else { json!({"checkBoxState": r.is_active()}) }));
                    r.upcast()
                }
                "EditTextPreference" => {
                    let r = adw::EntryRow::builder().title(&t).text(s(&p["text"])).show_apply_button(true).build();
                    r.connect_apply(move |r| change(json!({"editTextState": r.text().to_string()})));
                    r.upcast()
                }
                "ListPreference" => {
                    let entries: Vec<String> = arr(&p["entries"]).iter().map(s).collect();
                    let values: Vec<String> = arr(&p["entryValues"]).iter().map(s).collect();
                    let r = adw::ComboRow::builder().title(&t).subtitle(&sub).model(&gtk::StringList::new(&entries.iter().map(String::as_str).collect::<Vec<_>>())).build();
                    r.set_selected(values.iter().position(|x| *x == s(&p["sel"])).unwrap_or(0) as u32);
                    r.connect_selected_notify(move |r| {
                        if let Some(v) = values.get(r.selected() as usize) {
                            change(json!({"listState": v}))
                        }
                    });
                    r.upcast()
                }
                "MultiSelectListPreference" => {
                    let exp = adw::ExpanderRow::builder().title(&t).subtitle(&sub).build();
                    let entries: Vec<String> = arr(&p["entries"]).iter().map(s).collect();
                    let values: Vec<String> = arr(&p["entryValues"]).iter().map(s).collect();
                    let cur: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(arr(&p["multi"]).iter().map(s).collect()));
                    let change = Rc::new(change);
                    for (e, val) in entries.iter().zip(values) {
                        let r = adw::SwitchRow::builder().title(e).active(cur.borrow().contains(&val)).build();
                        let (cur, change) = (cur.clone(), change.clone());
                        r.connect_active_notify(move |r| {
                            let mut c = cur.borrow_mut();
                            c.retain(|x| *x != val);
                            if r.is_active() {
                                c.push(val.clone());
                            }
                            change(json!({"multiSelectState": *c}));
                        });
                        exp.add_row(&r);
                    }
                    exp.upcast()
                }
                _ => continue,
            };
            w.set_sensitive(p["enabled"] != false);
            g.add(&w);
        }
        let tv = adw::ToolbarView::new();
        tv.add_top_bar(&adw::HeaderBar::new());
        tv.set_content(Some(&page));
        adw::Dialog::builder().title(&title).content_width(560).content_height(640).child(&tv).build().present(Some(&ctx2.window));
    });
}
