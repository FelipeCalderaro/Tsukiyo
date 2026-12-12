//! Extension manager (SPEC §7.3, §14.5, §16.1): repositories, install/update/uninstall, compatibility warnings.
use crate::toast::Task;
use crate::{Ctx, arr, boxed_list, column, row, s};
use adw::prelude::*;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::rc::Rc;

const LIMIT: usize = 150;
/// Client-side repo state (Suwayomi has no per-repo switch or trust model): disabled index URLs, trusted signing keys.
const DISABLED_REPOS: &str = "md.ext.disabled_repos";
const TRUSTED_KEYS: &str = "md.ext.trusted_keys";

fn pref_list(ctx: &Ctx, k: &str) -> Vec<String> {
    serde_json::from_str(&ctx.pref(k, "[]")).unwrap_or_default()
}

pub fn page(ctx: &Ctx) -> gtk::Widget {
    let search = gtk::SearchEntry::builder().placeholder_text("Search extensions").hexpand(true).width_chars(24).build();
    let show = gtk::DropDown::from_strings(&["Installed", "Updates", "All"]);
    let lang = gtk::DropDown::from_strings(&["All languages"]);
    let refresh = gtk::Button::builder().icon_name("view-refresh-symbolic").tooltip_text("Refresh repositories").build();
    let sfw = gtk::ToggleButton::builder().label("18+").tooltip_text("Show 18+ extensions").active(ctx.pref("md.ext.show_nsfw", "true") == "true").build();
    let update_all = gtk::Button::builder().label("Update all").tooltip_text("Update every extension with a pending update").build();
    update_all.add_css_class("suggested-action"); // the view's one primary action; disabled when nothing needs it
    let install_file = gtk::Button::builder().icon_name("document-open-symbolic").tooltip_text("Install extension from an APK file").build();
    let bar = crate::wrap_bar(6);
    let icons = crate::icon_group(&[sfw.upcast_ref(), install_file.upcast_ref(), refresh.upcast_ref()]);
    for w in [search.upcast_ref::<gtk::Widget>(), show.upcast_ref(), lang.upcast_ref(), update_all.upcast_ref(), icons.upcast_ref()] {
        bar.append(w);
    }
    let list = boxed_list();
    let note = gtk::Label::builder().xalign(0.0).wrap(true).build();
    note.add_css_class("dim-label");
    let repos_title = gtk::Label::builder().label("Repositories").xalign(0.0).margin_top(12).build();
    repos_title.add_css_class("eyebrow");
    let repos = boxed_list();
    let add = adw::EntryRow::builder().title("Add repository index URL (…/index.pb or …/index.min.json)").show_apply_button(true).build();
    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
    for w in [bar.upcast_ref::<gtk::Widget>(), note.upcast_ref(), list.upcast_ref(), repos_title.upcast_ref(), repos.upcast_ref()] {
        body.append(w);
    }

    let data: Rc<RefCell<Vec<Value>>> = Rc::default();
    let render: Rc<dyn Fn()> = {
        let (ctx, data, list, search, show, lang, note, sfw, update_all) = (ctx.clone(), data.clone(), list.clone(), search.clone(), show.clone(), lang.clone(), note.clone(), sfw.clone(), update_all.clone());
        Rc::new(move || {
            list.remove_all();
            let pending = data.borrow().iter().filter(|e| e["hasUpdate"] == true).count();
            update_all.set_sensitive(pending > 0);
            update_all.set_label(&if pending > 0 { format!("Update all ({pending})") } else { "Update all".into() });
            let disabled = pref_list(&ctx, DISABLED_REPOS);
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
                .filter(|e| sfw.is_active() || s(&e["contentWarning"]) == "NONE")
                .filter(|e| e["isInstalled"] == true || !disabled.contains(&s(&e["extensionStore"]["indexUrl"])))
                .filter(|e| q.is_empty() || format!("{} {}", s(&e["name"]), s(&e["pkgName"])).to_lowercase().contains(&q))
                .collect();
            note.set_text(&if matching.len() > LIMIT { format!("{} matches, showing the first {LIMIT}. Refine the search.", matching.len()) } else { format!("{} extensions", matching.len()) });
            for e in matching.into_iter().take(LIMIT) {
                let pkg = s(&e["pkgName"]);
                // Status uses words in tinted pills (Quiet Atelier chips & badges), not trailing subtitle text.
                let mut pills: Vec<(&str, &str, &str)> = vec![];
                match s(&e["contentWarning"]).as_str() {
                    "NSFW" => pills.push(("18+", "neutral", "Adult content")),
                    "MIXED" => pills.push(("18+ mixed", "neutral", "May contain adult content")),
                    _ => {}
                }
                if e["isObsolete"] == true {
                    pills.push(("Obsolete", "err", "No longer in its repository"));
                }
                if e["hasUpdate"] == true {
                    pills.push(("Update", "warn", "A newer version is available"));
                }
                // Extensions are third-party executable code: show package, version and origin (SPEC §16.1).
                let sub = format!("{pkg} · v{} · {} · {}", s(&e["versionName"]), s(&e["lang"]).to_uppercase(), s(&e["extensionStore"]["name"]));
                let r = row(&s(&e["name"]), &sub);
                for (word, kind, tip) in pills {
                    let l = gtk::Label::builder().label(word).tooltip_text(tip).valign(gtk::Align::Center).build();
                    l.add_css_class("status-pill");
                    l.add_css_class(kind);
                    r.add_suffix(&l);
                }
                let icon = crate::thumb(&ctx, &s(&e["iconUrl"]), 32, 32, gtk::ContentFit::Contain);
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
                    // One primary per view ("Update all"): row actions are secondary, Uninstall is flat.
                    let b = gtk::Button::builder().label(label).valign(gtk::Align::Center).build();
                    b.add_css_class("compact");
                    if op == "uninstall" {
                        b.add_css_class("flat");
                    }
                    let (c, pkg, data, name) = (ctx.clone(), pkg.clone(), data.clone(), s(&e["name"]));
                    let op = op.to_string();
                    let (key, store) = (s(&e["extensionStore"]["signingKey"]), s(&e["extensionStore"]["name"]));
                    let armed = Rc::new(std::cell::Cell::new(false)); // Uninstall: set once the dialog is confirmed
                    b.connect_clicked(move |b| {
                        if op == "uninstall" && !armed.replace(false) {
                            let (a, b2) = (armed.clone(), b.clone());
                            return crate::confirm(&c, &format!("Uninstall {name}?"), "Its sources disappear from Browse. Series in your library keep their read progress.", "Uninstall", move || {
                                a.set(true);
                                b2.emit_clicked();
                            });
                        }
                        // Komikku extension trust: installing from a repository asks once to trust its signing key.
                        if op == "install" && !key.is_empty() && !pref_list(&c, TRUSTED_KEYS).contains(&key) {
                            let d = adw::AlertDialog::new(Some("Trust this repository?"), Some(&format!("Extensions run code on this computer. Install from \"{store}\" (signing key {}…)?", key.chars().take(16).collect::<String>())));
                            d.add_responses(&[("cancel", "Cancel"), ("trust", "Trust and install")]);
                            d.set_response_appearance("trust", adw::ResponseAppearance::Suggested);
                            let (c2, key, b2) = (c.clone(), key.clone(), b.clone());
                            d.connect_response(Some("trust"), move |_, _| {
                                let mut keys = pref_list(&c2, TRUSTED_KEYS);
                                keys.push(key.clone());
                                c2.set_pref(TRUSTED_KEYS, &serde_json::to_string(&keys).unwrap_or_default());
                                b2.emit_clicked();
                            });
                            d.present(Some(&c.window));
                            return;
                        }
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
                    c.gql("{extensions{nodes{pkgName name lang versionName isInstalled hasUpdate isObsolete contentWarning iconUrl extensionStore{name indexUrl signingKey}}} extensionStores{nodes{name indexUrl badgeLabel isLegacy signingKey}}}", json!({}))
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
                        let on = gtk::Switch::builder().active(!pref_list(&ctx2, DISABLED_REPOS).contains(&s(&st["indexUrl"]))).valign(gtk::Align::Center).tooltip_text("Show this repository's extensions").build();
                        let (c, u, rr) = (ctx2.clone(), s(&st["indexUrl"]), render.clone());
                        on.connect_active_notify(move |w| {
                            let mut l = pref_list(&c, DISABLED_REPOS);
                            l.retain(|x| *x != u);
                            if !w.is_active() {
                                l.push(u.clone());
                            }
                            c.set_pref(DISABLED_REPOS, &serde_json::to_string(&l).unwrap_or_default());
                            rr();
                        });
                        r.add_suffix(&on);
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
    let (r, c) = (render.clone(), ctx.clone());
    sfw.connect_toggled(move |b| {
        c.set_pref("md.ext.show_nsfw", if b.is_active() { "true" } else { "false" });
        r()
    });
    for dd in [&show, &lang] {
        let r = render.clone();
        dd.connect_selected_notify(move |_| r());
    }
    let l = load.clone();
    refresh.connect_clicked(move |_| l(true));
    let (c, l, d) = (ctx.clone(), load.clone(), data.clone());
    update_all.connect_clicked(move |_| {
        let ids: Vec<String> = d.borrow().iter().filter(|e| e["hasUpdate"] == true).map(|e| s(&e["pkgName"])).collect();
        if ids.is_empty() {
            return c.toast("All extensions are up to date");
        }
        let (n, l) = (ids.len(), l.clone());
        c.task(
            Task { title: format!("Updating {n} extensions"), body: String::new(), counted: ("", "") },
            move |cl, _| cl.gql("mutation($i:[String!]!){updateExtensions(input:{ids:$i,patch:{update:true}}){clientMutationId}}", json!({"i": ids})),
            move |r| {
                l(false);
                r.map_or_else(|e| ("Extensions didn't update".into(), e), |_| (format!("Updated {n} extensions"), String::new()))
            },
            None,
        );
    });
    let (c, l) = (ctx.clone(), load.clone());
    install_file.connect_clicked(move |_| {
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("Android package (.apk)"));
        filter.add_suffix("apk");
        let filters = gtk::gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        let (c2, l) = (c.clone(), l.clone());
        gtk::FileDialog::builder().title("Install extension APK").filters(&filters).build().open(Some(&c.window), gtk::gio::Cancellable::NONE, move |r| {
            let Some(p) = r.ok().and_then(|f| f.path()) else { return };
            let l = l.clone();
            c2.task(
                Task { title: "Installing extension".into(), body: p.file_name().unwrap_or_default().to_string_lossy().into_owned(), counted: ("", "") },
                move |cl, _| {
                    let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    cl.upload("mutation($f:Upload!){installExternalExtension(input:{extensionFile:$f}){extension{name}}}", "f", &name, std::fs::read(&p)?)
                },
                move |r| match r {
                    Ok(v) => {
                        l(false);
                        (format!("Installed {}", s(&v["installExternalExtension"]["extension"]["name"])), String::new())
                    }
                    Err(e) => ("Install failed".into(), e),
                },
                None,
            );
        });
    });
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
    column(&body).upcast()
}
