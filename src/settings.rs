//! Settings (SPEC §12, §14.1): reader defaults, library, categories, trackers, backend, backup/restore, storage, diagnostics.
use crate::backend::data_dir;
use crate::{Ctx, arr, cache_dir, row, s};
use adw::prelude::*;
use gtk::gio;
use serde_json::{Value, json};
use std::io::Write;
use std::rc::Rc;

fn combo(ctx: &Ctx, title: &str, key: &str, options: &[(&str, &str)], default: &str) -> adw::ComboRow {
    let labels: Vec<&str> = options.iter().map(|o| o.1).collect();
    let r = adw::ComboRow::builder().title(title).model(&gtk::StringList::new(&labels)).build();
    let cur = ctx.pref(key, default);
    r.set_selected(options.iter().position(|o| o.0 == cur).unwrap_or(0) as u32);
    let (c, k, vals) = (ctx.clone(), key.to_string(), options.iter().map(|o| o.0.to_string()).collect::<Vec<_>>());
    r.connect_selected_notify(move |r| c.set_pref(&k, &vals[r.selected() as usize]));
    r
}

fn spin(ctx: &Ctx, title: &str, sub: &str, key: &str, default: usize, min: f64, max: f64) -> adw::SpinRow {
    let r = adw::SpinRow::with_range(min, max, 1.0);
    r.set_title(title);
    r.set_subtitle(sub);
    r.set_value(ctx.pref_n(key, default) as f64);
    let (c, k) = (ctx.clone(), key.to_string());
    r.connect_value_notify(move |r| c.set_pref(&k, &(r.value() as i64).to_string()));
    r
}

fn button_row(title: &str, sub: &str, label: &str) -> (adw::ActionRow, gtk::Button) {
    let r = row(title, sub);
    let b = gtk::Button::builder().label(label).valign(gtk::Align::Center).build();
    r.add_suffix(&b);
    (r, b)
}

fn save_bytes(ctx: &Ctx, name: &str, bytes: Vec<u8>) {
    let dlg = gtk::FileDialog::builder().initial_name(name).build();
    let c = ctx.clone();
    dlg.save(Some(&ctx.window), gio::Cancellable::NONE, move |r| {
        if let Some(p) = r.ok().and_then(|f| f.path()) {
            match std::fs::write(&p, &bytes) {
                Ok(()) => c.toast(format!("Saved {}", p.display())),
                Err(e) => c.toast(format!("Save failed: {e}")),
            }
        }
    });
}

/// Strip lines that may carry secrets before logs leave the machine (SPEC §16.3, §16.5).
pub fn redact(text: &str) -> String {
    const SECRET: &[&str] = &["cookie", "authorization", "token", "password", "secret", "session"];
    text.lines().map(|l| if SECRET.iter().any(|k| l.to_ascii_lowercase().contains(k)) { "[redacted line]" } else { l }).collect::<Vec<_>>().join("\n")
}

fn diagnostics_zip() -> crate::backend::Result<Vec<u8>> {
    let mut buf = std::io::Cursor::new(Vec::new());
    let mut z = zip::ZipWriter::new(&mut buf);
    let opts = zip::write::SimpleFileOptions::default();
    let base = data_dir().join("backend");
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(base.join("logs")).into_iter().flatten().flatten().map(|e| e.path()).collect();
    files.push(base.join("stdout.log"));
    for f in files.iter().filter(|f| f.is_file()) {
        let text = String::from_utf8_lossy(&std::fs::read(f)?).into_owned();
        z.start_file(format!("backend/{}", f.file_name().unwrap().to_string_lossy()), opts)?;
        z.write_all(redact(&text).as_bytes())?;
    }
    z.start_file("system.txt", opts)?;
    writeln!(z, "app {}\nos {}\ngtk {}.{}.{}\nadw {}.{}", env!("CARGO_PKG_VERSION"), std::env::consts::OS, gtk::major_version(), gtk::minor_version(), gtk::micro_version(), adw::major_version(), adw::minor_version())?;
    z.finish()?;
    Ok(buf.into_inner())
}

pub fn page(ctx: &Ctx) -> gtk::Widget {
    let page = adw::PreferencesPage::new();

    // ---- Appearance
    let g = adw::PreferencesGroup::builder().title("Appearance").build();
    let th = combo(ctx, "Theme", "md.theme", &[("system", "Follow system (Night shift by default)"), ("dark", "Night shift"), ("light", "Newsprint")], "system");
    th.connect_selected_notify(|r| crate::theme::set_scheme(["system", "dark", "light"][r.selected() as usize]));
    g.add(&th);
    page.add(&g);

    // ---- Reader
    let g = adw::PreferencesGroup::builder().title("Reader").description("Defaults for every series. A series can override its mode on its page (Mode: …) or in the reader, which remembers mode, direction and fit per series.").build();
    g.add(&combo(ctx, "Default reading mode (all media)", "md.reader.mode", &[("auto", "Auto: vertical for webtoon strips"), ("single", "Single page"), ("double", "Double page"), ("vertical", "Vertical scroll")], "auto"));
    g.add(&combo(ctx, "Direction", "md.reader.dir", &[("rtl", "Right to left (manga)"), ("ltr", "Left to right")], "rtl"));
    g.add(&combo(ctx, "Scaling", "md.reader.fit", &[("page", "Fit page"), ("width", "Fit width"), ("height", "Fit height"), ("original", "Original size")], "page"));
    g.add(&spin(ctx, "Preload next pages", "", "md.reader.preload_next", 3, 0.0, 20.0));
    g.add(&spin(ctx, "Preload previous pages", "", "md.reader.preload_prev", 1, 0.0, 10.0));
    g.add(&spin(ctx, "Decoded page cache", "Pages kept in memory (memory budget)", "md.reader.cache_pages", 12, 3.0, 100.0));
    g.add(&spin(ctx, "Webtoon width (px)", "Max width in vertical mode; +/− adjust it while reading", "md.reader.webtoon_width", 900, 200.0, 8000.0));
    let keys = crate::config::ACTIONS.iter().map(|(a, k)| format!("{a} = {k}")).collect::<Vec<_>>().join("\n");
    let (r, b) = button_row("Keyboard shortcuts", "Edit ~/.config/manga-desktop/shortcuts.toml (one `action = Key Key` per line), then restart", "Show defaults");
    let c = ctx.clone();
    b.connect_clicked(move |_| {
        let l = gtk::Label::builder().label(&keys).selectable(true).xalign(0.0).margin_start(12).margin_end(12).margin_bottom(12).build();
        l.add_css_class("monospace");
        let tv = adw::ToolbarView::new();
        tv.add_top_bar(&adw::HeaderBar::new());
        tv.set_content(Some(&l));
        adw::Dialog::builder().title("Default shortcuts").child(&tv).build().present(Some(&c.window));
    });
    g.add(&r);
    page.add(&g);

    // ---- Library
    let g = adw::PreferencesGroup::builder().title("Library").build();
    g.add(&spin(ctx, "Grid columns (max)", "Applies after restart", "md.library.columns", 10, 1.0, 30.0));
    page.add(&g);

    // ---- Categories
    let cats = adw::PreferencesGroup::builder().title("Categories").build();
    let add = adw::EntryRow::builder().title("New category").show_apply_button(true).build();
    let load_cats: Rc<dyn Fn()> = {
        let (ctx, cats, add) = (ctx.clone(), cats.clone(), add.clone());
        Rc::new(move || {
            let (cats, add, ctx2) = (cats.clone(), add.clone(), ctx.clone());
            ctx.run(|c| c.gql("{categories{nodes{id name}}}", json!({})), move |v| {
                // Remove previous rows (group keeps its own children list).
                let rows: Vec<gtk::Widget> = cats_rows(&cats);
                for r in rows {
                    cats.remove(&r);
                }
                for cat in arr(&v["categories"]["nodes"]).into_iter().filter(|c| c["id"].as_i64() != Some(0)) {
                    let id = cat["id"].as_i64().unwrap_or(0);
                    let r = adw::EntryRow::builder().title("Name").text(s(&cat["name"])).show_apply_button(true).build();
                    let c = ctx2.clone();
                    r.connect_apply(move |e| {
                        let name = e.text().to_string();
                        c.run(move |cl| cl.gql("mutation($i:Int!,$n:String!){updateCategory(input:{id:$i,patch:{name:$n}}){clientMutationId}}", json!({"i": id, "n": name})), |_| ());
                    });
                    let del = gtk::Button::builder().icon_name("user-trash-symbolic").valign(gtk::Align::Center).tooltip_text("Delete category").build();
                    del.add_css_class("flat");
                    let (c, rr) = (ctx2.clone(), r.clone());
                    del.connect_clicked(move |_| {
                        let rr = rr.clone();
                        c.run(move |cl| cl.gql("mutation($i:Int!){deleteCategory(input:{categoryId:$i}){clientMutationId}}", json!({"i": id})), move |_| rr.set_visible(false));
                    });
                    r.add_suffix(&del);
                    r.set_widget_name("cat-row");
                    cats.add(&r);
                }
                cats.remove(&add);
                cats.add(&add);
            });
        })
    };
    cats.add(&add);
    let (c, lc) = (ctx.clone(), load_cats.clone());
    add.connect_apply(move |e| {
        let name = e.text().trim().to_string();
        if name.is_empty() {
            return;
        }
        e.set_text("");
        let lc = lc.clone();
        c.run(move |cl| cl.gql("mutation($n:String!){createCategory(input:{name:$n}){clientMutationId}}", json!({"n": name})), move |_| lc());
    });
    page.add(&cats);

    // ---- Trackers
    let trackers = adw::PreferencesGroup::builder().title("Trackers").description("Sync reading progress to MyAnimeList, AniList, Kitsu, MangaUpdates…").build();
    let load_trackers: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::default();
    let lt: Rc<dyn Fn()> = {
        let (ctx, trackers, self_ref) = (ctx.clone(), trackers.clone(), load_trackers.clone());
        Rc::new(move || {
            let (trackers, ctx2, self_ref) = (trackers.clone(), ctx.clone(), self_ref.clone());
            ctx.run(|c| c.gql("{trackers{nodes{id name isLoggedIn authUrl}}}", json!({})), move |v| {
                for r in cats_rows(&trackers) {
                    trackers.remove(&r);
                }
                let reload = self_ref.borrow().clone().unwrap();
                for t in arr(&v["trackers"]["nodes"]) {
                    let id = t["id"].as_i64().unwrap_or(0);
                    let logged = t["isLoggedIn"] == true;
                    let (r, b) = button_row(&s(&t["name"]), if logged { "Logged in" } else { "Not logged in" }, if logged { "Log out" } else { "Log in" });
                    r.set_widget_name("cat-row");
                    let (c, auth, name, reload) = (ctx2.clone(), s(&t["authUrl"]), s(&t["name"]), reload.clone());
                    b.connect_clicked(move |_| {
                        let reload = reload.clone();
                        if logged {
                            c.run(move |cl| cl.gql("mutation($t:Int!){logoutTracker(input:{trackerId:$t}){clientMutationId}}", json!({"t": id})), move |_| reload());
                        } else {
                            tracker_login(&c, id, &name, &auth, reload);
                        }
                    });
                    trackers.add(&r);
                }
            });
        })
    };
    *load_trackers.borrow_mut() = Some(lt.clone());
    page.add(&trackers);

    // ---- Backend (Suwayomi settings, applied live)
    let backend = adw::PreferencesGroup::builder().title("Backend").build();
    let about = row("Suwayomi Server", "");
    backend.add(&about);
    let dl_path = adw::EntryRow::builder().title("Downloads folder (empty = default)").show_apply_button(true).build();
    let flare = adw::SwitchRow::builder().title("FlareSolverr").subtitle("Use a FlareSolverr instance for Cloudflare-protected sources").build();
    let flare_url = adw::EntryRow::builder().title("FlareSolverr URL").show_apply_button(true).build();
    let interval = adw::SpinRow::with_range(0.0, 168.0, 1.0);
    interval.set_title("Library update interval (hours, 0 = off)");
    let auto_dl = adw::SwitchRow::builder().title("Auto-download new chapters").build();
    let parallel = adw::SpinRow::with_range(1.0, 20.0, 1.0);
    parallel.set_title("Sources in parallel");
    for w in [dl_path.upcast_ref::<gtk::Widget>(), flare.upcast_ref(), flare_url.upcast_ref(), interval.upcast_ref(), auto_dl.upcast_ref(), parallel.upcast_ref()] {
        backend.add(w);
    }
    backend.add(&row("Port, remote access, JVM heap", "~/.config/manga-desktop/config.toml: port = 4567, remote_access = false, jvm_max_heap = \"1g\" (restart to apply)"));
    let set = {
        let ctx = ctx.clone();
        move |patch: Value| ctx.run(move |c| c.gql("mutation($s:PartialSettingsTypeInput!){setSettings(input:{settings:$s}){clientMutationId}}", json!({"s": patch})), |_| ())
    };
    let st = set.clone();
    dl_path.connect_apply(move |e| st(json!({"downloadsPath": e.text().to_string()})));
    let st = set.clone();
    flare_url.connect_apply(move |e| st(json!({"flareSolverrUrl": e.text().to_string()})));
    let load_backend = {
        let (ctx, about, dl_path, flare, flare_url, interval, auto_dl, parallel, set) = (ctx.clone(), about.clone(), dl_path.clone(), flare.clone(), flare_url.clone(), interval.clone(), auto_dl.clone(), parallel.clone(), set.clone());
        move || {
            let (about, dl_path, flare, flare_url, interval, auto_dl, parallel, set) = (about.clone(), dl_path.clone(), flare.clone(), flare_url.clone(), interval.clone(), auto_dl.clone(), parallel.clone(), set.clone());
            ctx.run(|c| c.gql("{aboutServer{version buildType} settings{downloadsPath flareSolverrEnabled flareSolverrUrl globalUpdateInterval autoDownloadNewChapters maxSourcesInParallel}}", json!({})), move |v| {
                about.set_subtitle(&format!("{} ({}) · data in {}", s(&v["aboutServer"]["version"]), s(&v["aboutServer"]["buildType"]), data_dir().join("backend").display()));
                let st = &v["settings"];
                dl_path.set_text(&s(&st["downloadsPath"]));
                flare.set_active(st["flareSolverrEnabled"] == true);
                flare_url.set_text(&s(&st["flareSolverrUrl"]));
                interval.set_value(st["globalUpdateInterval"].as_f64().unwrap_or(12.0));
                auto_dl.set_active(st["autoDownloadNewChapters"] == true);
                parallel.set_value(st["maxSourcesInParallel"].as_f64().unwrap_or(6.0));
                // Connect after the initial values so loading doesn't write back.
                let s2 = set.clone();
                flare.connect_active_notify(move |w| s2(json!({"flareSolverrEnabled": w.is_active()})));
                let s2 = set.clone();
                auto_dl.connect_active_notify(move |w| s2(json!({"autoDownloadNewChapters": w.is_active()})));
                let s2 = set.clone();
                // Backend minimum is 6 h unless disabled.
                interval.connect_value_notify(move |w| s2(json!({"globalUpdateInterval": if w.value() == 0.0 { 0.0 } else { w.value().max(6.0) }})));
                let s2 = set.clone();
                parallel.connect_value_notify(move |w| s2(json!({"maxSourcesInParallel": w.value() as i64})));
            });
        }
    };
    page.add(&backend);

    // ---- Backup & restore
    let g = adw::PreferencesGroup::builder().title("Backup &amp; restore").description("Library, categories, chapters, history, trackers and app settings (Suwayomi backup format)").build();
    let (r, b) = button_row("Create backup", "", "Save…");
    let c = ctx.clone();
    b.connect_clicked(move |_| {
        let c2 = c.clone();
        c.run(|cl| {
            let url = s(&cl.gql("mutation{createBackup(input:{}){url}}", json!({}))?["createBackup"]["url"]);
            let name = url.rsplit('/').next().unwrap_or("manga-desktop.tachibk").to_string();
            Ok((name, cl.bytes(&url)?))
        }, move |(name, bytes)| save_bytes(&c2, &name, bytes));
    });
    g.add(&r);
    let (r, b) = button_row("Restore backup", "Merges into the current library", "Open…");
    let c = ctx.clone();
    b.connect_clicked(move |_| {
        let c2 = c.clone();
        gtk::FileDialog::builder().title("Restore backup").build().open(Some(&c.window), gio::Cancellable::NONE, move |r| {
            let Some(p) = r.ok().and_then(|f| f.path()) else { return };
            let c3 = c2.clone();
            c2.run(move |cl| {
                let bytes = std::fs::read(&p)?;
                let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
                let v = cl.upload("mutation($b:Upload!){restoreBackup(input:{backup:$b}){id}}", "b", &name, bytes)?;
                let id = s(&v["restoreBackup"]["id"]);
                for _ in 0..600 {
                    let st = cl.gql("query($i:String!){restoreStatus(id:$i){state mangaProgress totalManga}}", json!({"i": id}))?;
                    match s(&st["restoreStatus"]["state"]).as_str() {
                        // restoreStatus resets totalManga to 0 once finished, so report the library size instead.
                        "SUCCESS" => {
                            let n = cl.gql("{mangas(condition:{inLibrary:true}){totalCount}}", json!({}))?;
                            let missing = cl.gql("{mangas(condition:{inLibrary:true}){nodes{source{id}}}}", json!({}))?;
                            let no_src = arr(&missing["mangas"]["nodes"]).iter().filter(|m| m["source"].is_null()).count();
                            return Ok(format!("Restore finished: {} manga in library{}", n["mangas"]["totalCount"], if no_src > 0 { format!(", {no_src} need an extension installed (Extensions tab)") } else { String::new() }));
                        }
                        "FAILURE" => return Err("Restore failed (see backend logs)".into()),
                        _ => std::thread::sleep(std::time::Duration::from_secs(1)),
                    }
                }
                Err("Restore still running after 10 min".into())
            }, move |msg| c3.toast(msg));
        });
    });
    g.add(&r);
    page.add(&g);

    // ---- Storage & diagnostics
    let g = adw::PreferencesGroup::builder().title("Storage &amp; diagnostics").build();
    let (r, b) = button_row("Clear image cache", "Backend page/thumbnail cache and exported chapter copies", "Clear");
    let c = ctx.clone();
    b.connect_clicked(move |_| {
        let _ = std::fs::remove_dir_all(cache_dir().join("chapters"));
        let c2 = c.clone();
        c.run(|cl| cl.gql("mutation{clearCachedImages(input:{cachedPages:true,cachedThumbnails:true,downloadedThumbnails:false}){clientMutationId}}", json!({})), move |_| c2.toast("Cache cleared"));
    });
    g.add(&r);
    let (r, b) = button_row("Logs", &data_dir().join("backend/logs").display().to_string(), "Open folder");
    let c = ctx.clone();
    b.connect_clicked(move |_| gtk::FileLauncher::new(Some(&gio::File::for_path(data_dir().join("backend/logs")))).launch(Some(&c.window), gio::Cancellable::NONE, |_| ()));
    g.add(&r);
    let (r, b) = button_row("Export diagnostics", "Backend logs with cookie/token/password lines removed", "Save…");
    let c = ctx.clone();
    b.connect_clicked(move |_| {
        let c2 = c.clone();
        c.run(|_| diagnostics_zip(), move |bytes| save_bytes(&c2, "manga-desktop-diagnostics.zip", bytes));
    });
    g.add(&r);
    page.add(&g);

    let loaded = std::cell::Cell::new(false);
    page.connect_map(move |_| {
        if !loaded.replace(true) {
            load_cats();
            lt();
            load_backend();
        }
    });
    page.upcast()
}

use std::cell::RefCell;

/// Rows we added to a PreferencesGroup (tagged by widget name) so they can be rebuilt.
fn cats_rows(g: &adw::PreferencesGroup) -> Vec<gtk::Widget> {
    let mut out = vec![];
    let mut stack = vec![g.clone().upcast::<gtk::Widget>()];
    while let Some(w) = stack.pop() {
        if w.widget_name() == "cat-row" {
            out.push(w);
            continue;
        }
        let mut c = w.first_child();
        while let Some(x) = c {
            stack.push(x.clone());
            c = x.next_sibling();
        }
    }
    out
}

fn tracker_login(ctx: &Ctx, id: i64, name: &str, auth_url: &str, reload: Rc<dyn Fn()>) {
    let body = adw::PreferencesGroup::builder().margin_start(12).margin_end(12).margin_bottom(12).build();
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&adw::HeaderBar::new());
    tv.set_content(Some(&body));
    let dialog = adw::Dialog::builder().title(format!("Log in to {name}")).content_width(500).child(&tv).build();
    let (c, d) = (ctx.clone(), dialog.clone());
    if !auth_url.is_empty() {
        body.set_description(Some("Approve access in the browser; the app picks up the login automatically. If the browser doesn't come back, copy the address you end up on and paste it below."));
        let open = gtk::Button::builder().label("Open login page").margin_top(12).build();
        open.add_css_class("suggested-action");
        let (auth, win, name, c2, d2, rl2) = (auth_url.to_string(), ctx.window.clone(), name.to_string(), ctx.clone(), dialog.clone(), reload.clone());
        // Stop the loopback listener when the dialog closes.
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let cl = cancel.clone();
        dialog.connect_closed(move |_| cl.store(true, std::sync::atomic::Ordering::Relaxed));
        open.connect_clicked(move |b| {
            let (listener, url) = match crate::oauth::prepare(&auth, id, &name) {
                Ok(v) => v,
                Err(e) => return c2.toast(format!("[ERR] {e}")),
            };
            gtk::UriLauncher::new(&url).launch(Some(&win), gio::Cancellable::NONE, |_| ());
            b.set_label("Waiting for browser…");
            b.set_sensitive(false);
            let (cancel, d, rl, b) = (cancel.clone(), d2.clone(), rl2.clone(), b.clone());
            c2.run_or(
                move |cl| {
                    let cb = crate::oauth::wait(listener, cancel)?;
                    cl.gql("mutation($t:Int!,$u:String!){loginTrackerOAuth(input:{trackerId:$t,callbackUrl:$u}){isLoggedIn}}", json!({"t": id, "u": cb}))
                },
                move |_| { d.close(); rl() },
                move |_| { b.set_label("Open login page"); b.set_sensitive(true); },
            );
        });
        let cb = adw::EntryRow::builder().title("Callback URL").show_apply_button(true).build();
        cb.connect_apply(move |e| {
            let (url, d, reload) = (e.text().to_string(), d.clone(), reload.clone());
            c.run(move |cl| cl.gql("mutation($t:Int!,$u:String!){loginTrackerOAuth(input:{trackerId:$t,callbackUrl:$u}){isLoggedIn}}", json!({"t": id, "u": url})), move |_| { d.close(); reload() });
        });
        body.add(&cb);
        body.add(&open);
    } else {
        let user = adw::EntryRow::builder().title("Username / e-mail").build();
        let pass = adw::PasswordEntryRow::builder().title("Password").build();
        let go = gtk::Button::builder().label("Log in").margin_top(12).build();
        go.add_css_class("suggested-action");
        let (u, p) = (user.clone(), pass.clone());
        go.connect_clicked(move |_| {
            let (un, pw, d, reload) = (u.text().to_string(), p.text().to_string(), d.clone(), reload.clone());
            c.run(move |cl| cl.gql("mutation($t:Int!,$u:String!,$p:String!){loginTrackerCredentials(input:{trackerId:$t,username:$u,password:$p}){isLoggedIn}}", json!({"t": id, "u": un, "p": pw})), move |_| { d.close(); reload() });
        });
        body.add(&user);
        body.add(&pass);
        body.add(&go);
    }
    dialog.present(Some(&ctx.window));
}

#[cfg(test)]
mod tests {
    #[test]
    fn redacts_secret_lines() {
        let out = super::redact("ok line\nSet-Cookie: cf=abc\nAuthorization: Bearer x\nfine");
        assert_eq!(out, "ok line\n[redacted line]\n[redacted line]\nfine");
    }
}
