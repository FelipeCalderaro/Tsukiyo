//! Extension manager (SPEC §7.3, §14.5, §16.1): repositories, install/update/uninstall, compatibility warnings.
use crate::{Ctx, arr, boxed_list, column, row, s, scrolled};
use adw::prelude::*;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::rc::Rc;

const LIMIT: usize = 150;

pub fn page(ctx: &Ctx) -> gtk::Widget {
    let search = gtk::SearchEntry::builder().placeholder_text("Search extensions").hexpand(true).build();
    let show = gtk::DropDown::from_strings(&["Installed", "Updates", "All"]);
    let lang = gtk::DropDown::from_strings(&["All languages"]);
    let refresh = gtk::Button::builder().icon_name("view-refresh-symbolic").tooltip_text("Refresh repositories").build();
    let bar = gtk::Box::builder().spacing(6).build();
    for w in [search.upcast_ref::<gtk::Widget>(), show.upcast_ref(), lang.upcast_ref(), refresh.upcast_ref()] {
        bar.append(w);
    }
    let list = boxed_list();
    let note = gtk::Label::builder().xalign(0.0).wrap(true).build();
    note.add_css_class("dim-label");
    let repos_title = gtk::Label::builder().label("Repositories").xalign(0.0).margin_top(12).build();
    repos_title.add_css_class("heading");
    let repos = boxed_list();
    let add = adw::EntryRow::builder().title("Add repository index URL (…/index.pb or …/index.min.json)").show_apply_button(true).build();
    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
    for w in [bar.upcast_ref::<gtk::Widget>(), note.upcast_ref(), list.upcast_ref(), repos_title.upcast_ref(), repos.upcast_ref()] {
        body.append(w);
    }

    let data: Rc<RefCell<Vec<Value>>> = Rc::default();
    let render: Rc<dyn Fn()> = {
        let (ctx, data, list, search, show, lang, note) = (ctx.clone(), data.clone(), list.clone(), search.clone(), show.clone(), lang.clone(), note.clone());
        Rc::new(move || {
            list.remove_all();
            let q = search.text().to_lowercase();
            let l = lang.selected_item().and_downcast::<gtk::StringObject>().map(|s| s.string().to_string()).filter(|_| lang.selected() > 0);
            let d = data.borrow();
            let matching: Vec<&Value> = d
                .iter()
                .filter(|e| match show.selected() {
                    0 => e["isInstalled"] == true,
                    1 => e["hasUpdate"] == true,
                    _ => true,
                })
                .filter(|e| l.as_ref().is_none_or(|l| *l == s(&e["lang"])))
                .filter(|e| q.is_empty() || format!("{} {}", s(&e["name"]), s(&e["pkgName"])).to_lowercase().contains(&q))
                .collect();
            note.set_text(&if matching.len() > LIMIT { format!("{} matches, showing the first {LIMIT}. Refine the search.", matching.len()) } else { format!("{} extensions", matching.len()) });
            for e in matching.into_iter().take(LIMIT) {
                let pkg = s(&e["pkgName"]);
                let mut flags = vec![];
                match s(&e["contentWarning"]).as_str() {
                    "NSFW" => flags.push("18+"),
                    "MIXED" => flags.push("may contain 18+"),
                    _ => {}
                }
                if e["isObsolete"] == true {
                    flags.push("obsolete — no longer in its repository");
                }
                // Extensions are third-party executable code: show package, version and origin (SPEC §16.1).
                let sub = format!("{pkg} · v{} · {} · {}{}", s(&e["versionName"]), s(&e["lang"]), s(&e["extensionStore"]["name"]), if flags.is_empty() { String::new() } else { format!(" · [WARN] {}", flags.join(", ")) });
                let r = row(&s(&e["name"]), &sub);
                let icon = gtk::Picture::builder().width_request(32).height_request(32).can_shrink(true).build();
                crate::load_cover(&ctx, &s(&e["iconUrl"]), &icon);
                r.add_prefix(&icon);
                let mut buttons: Vec<(&str, &str)> = vec![];
                if e["isInstalled"] == true {
                    if e["hasUpdate"] == true {
                        buttons.push(("Update", "update"));
                    }
                    buttons.push(("Uninstall", "uninstall"));
                } else {
                    buttons.push(("Install", "install"));
                }
                for (label, op) in buttons {
                    let b = gtk::Button::builder().label(label).valign(gtk::Align::Center).build();
                    if op != "uninstall" {
                        b.add_css_class("suggested-action");
                    }
                    let (c, pkg, data, name) = (ctx.clone(), pkg.clone(), data.clone(), s(&e["name"]));
                    let op = op.to_string();
                    b.connect_clicked(move |b| {
                        b.set_sensitive(false);
                        let (pkg, op2, c2, data, b, name) = (pkg.clone(), op.clone(), c.clone(), data.clone(), b.clone(), name.clone());
                        let (b2, op) = (b.clone(), op.clone());
                        c.run_or(
                            move |cl| cl.gql(&format!("mutation($p:String!){{updateExtension(input:{{id:$p,patch:{{{op2}:true}}}}){{extension{{pkgName isInstalled hasUpdate versionName}}}}}}"), json!({"p": pkg})),
                            move |v| {
                                let ext = &v["updateExtension"]["extension"];
                                if let Some(e) = data.borrow_mut().iter_mut().find(|e| e["pkgName"] == ext["pkgName"]) {
                                    for k in ["isInstalled", "hasUpdate", "versionName"] {
                                        e[k] = ext[k].clone();
                                    }
                                }
                                b.set_label("Done");
                                c2.toast(format!("{name}: {op}ed"));
                            },
                            move |_| b2.set_sensitive(true),
                        );
                    });
                    r.add_suffix(&b);
                }
                list.append(&r);
            }
        })
    };

    let load: Rc<dyn Fn(bool)> = {
        let (ctx, data, render, lang, repos) = (ctx.clone(), data.clone(), render.clone(), lang.clone(), repos.clone());
        let add = add.clone();
        Rc::new(move |fetch: bool| {
            let (data, render, lang, repos, ctx2, add) = (data.clone(), render.clone(), lang.clone(), repos.clone(), ctx.clone(), add.clone());
            ctx.run(
                move |c| {
                    if fetch {
                        c.gql("mutation{fetchExtensions(input:{}){clientMutationId}}", json!({}))?;
                    }
                    c.gql("{extensions{nodes{pkgName name lang versionName isInstalled hasUpdate isObsolete contentWarning iconUrl extensionStore{name}}} extensionStores{nodes{name indexUrl badgeLabel isLegacy signingKey}}}", json!({}))
                },
                move |v| {
                    let mut items = arr(&v["extensions"]["nodes"]);
                    items.sort_by_key(|e| s(&e["name"]).to_lowercase());
                    let mut langs: Vec<String> = items.iter().map(|e| s(&e["lang"])).collect();
                    langs.sort();
                    langs.dedup();
                    if lang.model().map_or(0, |m| m.n_items()) <= 1 {
                        lang.set_model(Some(&gtk::StringList::new(&std::iter::once("All languages").chain(langs.iter().map(String::as_str)).collect::<Vec<_>>())));
                    }
                    *data.borrow_mut() = items;
                    render();
                    repos.remove_all();
                    for st in arr(&v["extensionStores"]["nodes"]) {
                        let url = s(&st["indexUrl"]);
                        let r = row(&format!("{} [{}]", s(&st["name"]), s(&st["badgeLabel"])), &format!("{url}{}", if st["isLegacy"] == true { " · legacy format" } else { "" }));
                        let del = gtk::Button::builder().icon_name("user-trash-symbolic").tooltip_text("Remove repository").valign(gtk::Align::Center).build();
                        del.add_css_class("flat");
                        let (c, rr) = (ctx2.clone(), r.clone());
                        del.connect_clicked(move |_| {
                            let (url, rr) = (url.clone(), rr.clone());
                            c.run(move |cl| cl.gql("mutation($u:String!){removeExtensionStore(input:{indexUrl:$u}){clientMutationId}}", json!({"u": url})), move |_| rr.set_visible(false));
                        });
                        r.add_suffix(&del);
                        repos.append(&r);
                    }
                    if add.parent().is_some() {
                        repos.remove(&add);
                    }
                    repos.append(&add);
                },
            );
        })
    };

    let r = render.clone();
    search.connect_search_changed(move |_| r());
    for dd in [&show, &lang] {
        let r = render.clone();
        dd.connect_selected_notify(move |_| r());
    }
    let l = load.clone();
    refresh.connect_clicked(move |_| l(true));
    let (c, l) = (ctx.clone(), load.clone());
    add.connect_apply(move |e| {
        let url = e.text().trim().to_string();
        // Trust boundary: only http(s) index URLs.
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return c.toast("Repository URL must start with https://");
        }
        e.set_text("");
        let l = l.clone();
        c.run(move |cl| cl.gql("mutation($u:String!){addExtensionStore(input:{indexUrl:$u}){clientMutationId}}", json!({"u": url})), move |_| l(true));
    });
    let loaded = std::cell::Cell::new(false);
    let l = load.clone();
    body.connect_map(move |_| {
        if !loaded.replace(true) {
            l(false)
        }
    });
    scrolled(&column(&body)).upcast()
}
