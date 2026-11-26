//! Source browser (SPEC §8.4, §14.3): source/language pick, popular/latest/search, source filters, paging, recent searches.
use crate::{Ctx, arr, card, details, flowbox, s, scrolled};
use adw::prelude::*;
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

pub fn page(ctx: &Ctx) -> gtk::Widget {
    let sources: Rc<RefCell<Vec<Value>>> = Rc::default();
    let lang = gtk::DropDown::from_strings(&["All languages"]);
    let source = gtk::DropDown::from_strings(&[]);
    source.set_enable_search(true);
    source.set_expression(Some(gtk::PropertyExpression::new(gtk::StringObject::static_type(), None::<gtk::Expression>, "string")));
    let popular = gtk::Button::with_label("Popular");
    let latest = gtk::Button::with_label("Latest");
    let search = gtk::SearchEntry::builder().placeholder_text("Search source").hexpand(true).build();
    let filters_box = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).margin_start(12).margin_end(12).margin_top(12).margin_bottom(12).build();
    let filters_btn = gtk::MenuButton::builder().label("Filters").tooltip_text("Source filters (applied to Search)").popover(&gtk::Popover::builder().child(&gtk::ScrolledWindow::builder().child(&filters_box).propagate_natural_height(true).max_content_height(600).min_content_width(320).build()).build()).build();
    let recent_box = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).build();
    let recent_pop = gtk::Popover::builder().child(&recent_box).build();
    let recent = gtk::MenuButton::builder().icon_name("document-open-recent-symbolic").tooltip_text("Recent searches").popover(&recent_pop).build();
    let bar = gtk::Box::builder().spacing(6).margin_start(12).margin_end(12).margin_top(6).build();
    for w in [lang.upcast_ref::<gtk::Widget>(), source.upcast_ref(), popular.upcast_ref(), latest.upcast_ref(), search.upcast_ref(), recent.upcast_ref(), filters_btn.upcast_ref()] {
        bar.append(w);
    }
    let grid = flowbox();
    let more = gtk::Button::builder().label("Load more").halign(gtk::Align::Center).margin_bottom(12).visible(false).build();
    let spinner = gtk::Spinner::builder().spinning(true).width_request(32).height_request(32).margin_top(24).visible(false).build();
    let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
    content.append(&grid);
    content.append(&spinner);
    content.append(&more);
    let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
    root.append(&bar);
    root.append(&scrolled(&content));

    let collectors: Rc<RefCell<Vec<Collect>>> = Rc::default();
    // (type, query, page)
    let last: Rc<RefCell<(&'static str, String, i64)>> = Rc::new(RefCell::new(("POPULAR", String::new(), 1)));
    let busy = Rc::new(Cell::new(false));

    let visible_sources = {
        let (sources, lang) = (sources.clone(), lang.clone());
        move || -> Vec<Value> {
            let l = lang.selected_item().and_downcast::<gtk::StringObject>().map(|s| s.string().to_string()).filter(|_| lang.selected() > 0);
            sources.borrow().iter().filter(|s2| l.as_ref().is_none_or(|l| *l == s(&s2["lang"]))).cloned().collect()
        }
    };
    let current_source = {
        let (vs, source) = (visible_sources.clone(), source.clone());
        move || vs().get(source.selected() as usize).map(|v| s(&v["id"]))
    };

    let fetch: Rc<dyn Fn(bool)> = {
        let (ctx, grid, more, spinner, collectors, last, busy, cur) = (ctx.clone(), grid.clone(), more.clone(), spinner.clone(), collectors.clone(), last.clone(), busy.clone(), current_source.clone());
        Rc::new(move |append: bool| {
            let Some(src) = cur() else { return ctx.toast("No sources installed — add some under Extensions") };
            if busy.replace(true) {
                return;
            }
            if !append {
                grid.remove_all();
                last.borrow_mut().2 = 1;
            }
            let (kind, query, page) = last.borrow().clone();
            let filters: Vec<Value> = if kind == "SEARCH" { collectors.borrow().iter().filter_map(|c| c()).collect() } else { vec![] };
            spinner.set_visible(true);
            more.set_visible(false);
            let (grid, more, spinner, last, busy, ctx2) = (grid.clone(), more.clone(), spinner.clone(), last.clone(), busy.clone(), ctx.clone());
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
                        let w = card(&ctx2, &s(&m["title"]), &s(&m["thumbnailUrl"]), (m["inLibrary"] == true).then(|| "♥".into()));
                        grid.append(&w);
                        let c = ctx2.clone();
                        let click = gtk::GestureClick::new();
                        click.connect_released(move |_, _, _, _| details::open(&c, id));
                        w.parent().unwrap().add_controller(click);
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
            for q in items {
                let b = gtk::Button::builder().label(&q).build();
                b.add_css_class("flat");
                let (search, fetch, last, pop) = (search.clone(), fetch.clone(), last.clone(), recent_pop.clone());
                b.connect_clicked(move |_| {
                    pop.popdown();
                    search.set_text(&q);
                    *last.borrow_mut() = ("SEARCH", q.clone(), 1);
                    fetch(false);
                });
                recent_box.append(&b);
            }
        })
    };

    let on_source: Rc<dyn Fn()> = {
        let (ctx, filters_box, collectors, cur, load_recent, fetch, last) = (ctx.clone(), filters_box.clone(), collectors.clone(), current_source.clone(), load_recent.clone(), fetch.clone(), last.clone());
        Rc::new(move || {
            while let Some(c) = filters_box.first_child() {
                filters_box.remove(&c);
            }
            collectors.borrow_mut().clear();
            load_recent();
            let Some(src) = cur() else { return };
            ctx.set_pref("md.browse.source", &src);
            let (filters_box, collectors) = (filters_box.clone(), collectors.clone());
            ctx.run(move |c| c.gql(&filters_query(), json!({"s": src})), move |v| {
                let f = arr(&v["source"]["filters"]);
                if f.is_empty() {
                    filters_box.append(&gtk::Label::new(Some("This source has no filters")));
                }
                *collectors.borrow_mut() = filter_widgets(&f, &filters_box);
            });
            *last.borrow_mut() = ("POPULAR", String::new(), 1);
            fetch(false);
        })
    };

    let fill_sources = {
        let (source, vs, on_source, ctx) = (source.clone(), visible_sources.clone(), on_source.clone(), ctx.clone());
        move || {
            let list = vs();
            let names: Vec<String> = list.iter().map(|v| format!("{} [{}]", s(&v["displayName"]), s(&v["lang"]))).collect();
            source.set_model(Some(&gtk::StringList::new(&names.iter().map(String::as_str).collect::<Vec<_>>())));
            let saved = ctx.pref("md.browse.source", "");
            if let Some(i) = list.iter().position(|v| s(&v["id"]) == saved) {
                source.set_selected(i as u32);
            }
            on_source();
        }
    };

    let os = on_source.clone();
    source.connect_selected_notify(move |_| os());
    let fs = fill_sources.clone();
    lang.connect_selected_notify(move |_| fs());
    let (f, l) = (fetch.clone(), last.clone());
    popular.connect_clicked(move |_| {
        *l.borrow_mut() = ("POPULAR", String::new(), 1);
        f(false)
    });
    let (f, l) = (fetch.clone(), last.clone());
    latest.connect_clicked(move |_| {
        *l.borrow_mut() = ("LATEST", String::new(), 1);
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
        *l.borrow_mut() = ("SEARCH", q, 1);
        f(false)
    });
    let f = fetch.clone();
    more.connect_clicked(move |_| f(true));

    // Sources are loaded lazily the first time the tab is mapped.
    let loaded = Rc::new(Cell::new(false));
    let (c, sources2) = (ctx.clone(), sources.clone());
    root.connect_map(move |_| {
        if loaded.replace(true) {
            return;
        }
        let (sources, lang, fill) = (sources2.clone(), lang.clone(), fill_sources.clone());
        c.run(|cl| cl.gql("{sources{nodes{id displayName lang}}}", json!({})), move |v| {
            let mut list: Vec<Value> = arr(&v["sources"]["nodes"]).into_iter().filter(|x| s(&x["id"]) != "0").collect();
            list.sort_by_key(|x| s(&x["displayName"]).to_lowercase());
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
