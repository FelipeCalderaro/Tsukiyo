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

fn switch(ctx: &Ctx, title: &str, sub: &str, key: &str, default: bool) -> adw::SwitchRow {
    let r = adw::SwitchRow::builder().title(title).subtitle(sub).active(ctx.pref(key, if default { "true" } else { "false" }) == "true").build();
    let (c, k) = (ctx.clone(), key.to_string());
    r.connect_active_notify(move |r| c.set_pref(&k, if r.is_active() { "true" } else { "false" }));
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
    let page = Sections::new();

    // ---- Appearance
    let g = adw::PreferencesGroup::builder().title("Appearance").build();
    let th = combo(ctx, "Theme", "md.theme", &[("system", "Follow system"), ("light", "Paper"), ("dark", "Charcoal")], "system");
    th.connect_selected_notify(|r| crate::theme::set_scheme(["system", "light", "dark"][r.selected() as usize]));
    g.add(&th);
    // Komikku custom theme: pick the accent colour.
    let ar = row("Accent colour", "Buttons, focus and highlights");
    let pick = gtk::ColorDialogButton::new(Some(gtk::ColorDialog::builder().with_alpha(false).build()));
    pick.set_valign(gtk::Align::Center);
    if let Ok(c) = gtk::gdk::RGBA::parse(ctx.pref("md.theme.accent", "#3a5a7a")) {
        pick.set_rgba(&c);
    }
    let c = ctx.clone();
    pick.connect_rgba_notify(move |b| {
        let v = b.rgba();
        let hex = format!("#{:02x}{:02x}{:02x}", (v.red() * 255.0).round() as u8, (v.green() * 255.0).round() as u8, (v.blue() * 255.0).round() as u8);
        c.set_pref("md.theme.accent", &hex);
        crate::theme::set_accent(Some(&hex));
    });
    let reset = gtk::Button::builder().icon_name("edit-undo-symbolic").tooltip_text("Back to the default (Prussian blue)").valign(gtk::Align::Center).build();
    reset.add_css_class("flat");
    let (c, p2) = (ctx.clone(), pick.clone());
    reset.connect_clicked(move |_| {
        c.set_pref("md.theme.accent", "");
        crate::theme::set_accent(None);
        if let Ok(d) = gtk::gdk::RGBA::parse("#3a5a7a") {
            p2.set_rgba(&d);
        }
        c.set_pref("md.theme.accent", "");
        crate::theme::set_accent(None);
    });
    ar.add_suffix(&pick);
    ar.add_suffix(&reset);
    g.add(&ar);
    page.add(&g);

    // ---- Reader
    let g = adw::PreferencesGroup::builder().title("Reader").description("Defaults for every series. A series can override its mode on its page (Mode: …) or in the reader, which remembers mode, direction and fit per series.").build();
    g.add(&combo(ctx, "Default reading mode (all media)", "md.reader.mode", &[("auto", "Auto: vertical for webtoon strips"), ("single", "Single page"), ("double", "Double page"), ("vertical", "Vertical scroll")], "auto"));
    g.add(&combo(ctx, "Direction", "md.reader.dir", &[("rtl", "Right to left (manga)"), ("ltr", "Left to right")], "rtl"));
    g.add(&combo(ctx, "Scaling", "md.reader.fit", &[("page", "Fit page (whole page)"), ("width", "Fit width"), ("height", "Fit height"), ("original", "Original size")], "page"));
    g.add(&switch(ctx, "Skip chapters marked read", "Next/previous chapter jumps over read chapters", crate::chapters::SKIP_READ, false));
    g.add(&switch(ctx, "Skip filtered chapters", "Next/previous chapter follows the series' chapter filters (e.g. scanlators)", crate::chapters::SKIP_FILTERED, true));
    g.add(&switch(ctx, "Skip duplicate chapters", "One chapter per number, preferring the scanlator you're reading", crate::chapters::SKIP_DUPES, false));
    g.add(&combo(ctx, "Tap zones", crate::reader::TAP_ZONES, &[("sides", "Left / right thirds"), ("lshape", "L-shape"), ("kindle", "Kindle-ish"), ("edge", "Edges"), ("disabled", "Disabled (tap = menu)")], "sides"));
    g.add(&switch(ctx, "Invert tap zones", "", crate::reader::TAP_INVERT, false));
    g.add(&switch(ctx, "Animate page transitions", "A short fade as the page settles; off when the desktop turns animations off", crate::reader::ANIMATE, true));
    g.add(&switch(ctx, "Page flip in double-page mode", "Spreads turn like a book's pages; drag a page to turn it by hand", crate::reader::PAGE_FLIP, false));
    g.add(&switch(ctx, "Enhance pages", "Sharpening and line darkening, like MPV's CAS and Anime4K shaders (also in the reader's display menu)", crate::reader::ENHANCE, false));
    g.add(&spin(ctx, "Sharpen (%)", "Contrast adaptive sharpening strength", crate::reader::ENHANCE_SHARPEN, 50, 0.0, 100.0));
    g.add(&spin(ctx, "Darken lines (%)", "Firms up inked lines", crate::reader::ENHANCE_DARKEN, 30, 0.0, 100.0));
    g.add(&spin(ctx, "Page flip duration (ms)", "How long a page takes to turn; lower is faster", crate::reader::PAGE_FLIP_MS, 600, 150.0, 2000.0));
    g.add(&spin(ctx, "Preload next pages", "", "md.reader.preload_next", 3, 0.0, 20.0));
    g.add(&spin(ctx, "Preload previous pages", "", "md.reader.preload_prev", 1, 0.0, 10.0));
    g.add(&spin(ctx, "Decoded page cache", "Pages kept in memory (memory budget)", "md.reader.cache_pages", 12, 3.0, 100.0));
    g.add(&spin(ctx, "Webtoon width cap (px)", "0 = fit the window width; +/− adjust it while reading, 0 resets", "md.reader.webtoon_width", 0, 0.0, 8000.0));
    let keys = crate::config::ACTIONS.iter().map(|(a, k)| format!("{a} = {k}")).collect::<Vec<_>>().join("\n");
    let (r, b) = button_row("Keyboard shortcuts", "Edit ~/.config/tsukiyo/shortcuts.toml (one `action = Key Key` per line), then restart", "Show defaults");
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
    g.add(&spin(ctx, "Grid columns (max)", "0 = as many as fit the window; applies after restart", "md.library.columns", 0, 0.0, 40.0));
    g.add(&switch(ctx, "Cover-only grid", "Hide titles under covers", "md.library.cover_only", false));
    g.add(&switch(ctx, "Unread badge", "", "md.library.badge_unread", true));
    g.add(&switch(ctx, "Downloaded badge", "", "md.library.badge_downloads", false));
    g.add(&switch(ctx, "Language badge", "", "md.library.badge_lang", false));
    g.add(&switch(ctx, "Continue reading button", "Play button on covers that opens the next unread chapter", "md.library.continue", true));
    g.add(&combo(ctx, "Continue button position", "md.library.continue_side", &[("left", "Bottom left"), ("right", "Bottom right")], "left"));
    page.add(&g);

    // ---- Categories
    let cats = adw::PreferencesGroup::builder().title("Categories").build();
    let add = adw::EntryRow::builder().title("New category").show_apply_button(true).build();
    let cats_ref: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::default();
    let load_cats: Rc<dyn Fn()> = {
        let (ctx, cats, add, self_ref) = (ctx.clone(), cats.clone(), add.clone(), cats_ref.clone());
        Rc::new(move || {
            let (cats, add, ctx2) = (cats.clone(), add.clone(), ctx.clone());
            let reload = self_ref.borrow().clone();
            ctx.run(|c| c.gql("{categories{nodes{id name order includeInUpdate includeInDownload default}}}", json!({})), move |v| {
                // Remove previous rows (group keeps its own children list).
                let rows: Vec<gtk::Widget> = cats_rows(&cats);
                for r in rows {
                    cats.remove(&r);
                }
                let reload = reload.clone().unwrap();
                let list: Vec<Value> = arr(&v["categories"]["nodes"]).into_iter().filter(|c| c["id"].as_i64() != Some(0)).collect();
                let n = list.len() as i64;
                for cat in list {
                    let id = cat["id"].as_i64().unwrap_or(0);
                    let order = cat["order"].as_i64().unwrap_or(1);
                    let r = adw::EntryRow::builder().title("Name").text(s(&cat["name"])).show_apply_button(true).build();
                    let c = ctx2.clone();
                    r.connect_apply(move |e| {
                        let name = e.text().to_string();
                        c.run(move |cl| cl.gql("mutation($i:Int!,$n:String!){updateCategory(input:{id:$i,patch:{name:$n}}){clientMutationId}}", json!({"i": id, "n": name})), |_| ());
                    });
                    for (icon, tip, pos) in [("go-up-symbolic", "Move up", order - 1), ("go-down-symbolic", "Move down", order + 1)] {
                        let b = gtk::Button::builder().icon_name(icon).valign(gtk::Align::Center).tooltip_text(tip).sensitive(pos >= 1 && pos <= n).build();
                        b.add_css_class("flat");
                        let (c, rl) = (ctx2.clone(), reload.clone());
                        b.connect_clicked(move |_| {
                            let rl = rl.clone();
                            c.run(move |cl| cl.gql("mutation($i:Int!,$p:Int!){updateCategoryOrder(input:{id:$i,position:$p}){clientMutationId}}", json!({"i": id, "p": pos})), move |_| rl());
                        });
                        r.add_suffix(&b);
                    }
                    // Komikku per-category options: include in updates / auto-downloads, default for new entries.
                    let opts = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).build();
                    for (label, field, on) in [
                        ("Include in library updates", "includeInUpdate", cat["includeInUpdate"] != "EXCLUDE"),
                        ("Include in auto-downloads", "includeInDownload", cat["includeInDownload"] != "EXCLUDE"),
                        ("Default category for new entries", "default", cat["default"] == true),
                        ("Hide from library", "hidden", serde_json::from_str::<Vec<i64>>(&ctx2.pref(crate::library::HIDDEN_CATS, "[]")).unwrap_or_default().contains(&id)),
                    ] {
                        let cb = gtk::CheckButton::builder().label(label).active(on).build();
                        let c = ctx2.clone();
                        cb.connect_toggled(move |cb| {
                            if field == "hidden" {
                                // Client-side (Komikku hidden categories): kept in app prefs.
                                let mut ids: Vec<i64> = serde_json::from_str(&c.pref(crate::library::HIDDEN_CATS, "[]")).unwrap_or_default();
                                ids.retain(|x| *x != id);
                                if cb.is_active() {
                                    ids.push(id);
                                }
                                return c.set_pref(crate::library::HIDDEN_CATS, &serde_json::to_string(&ids).unwrap_or_default());
                            }
                            let v = if field == "default" { json!(cb.is_active()) } else { json!(if cb.is_active() { "INCLUDE" } else { "EXCLUDE" }) };
                            c.run(move |cl| cl.gql("mutation($i:Int!,$p:UpdateCategoryPatchInput!){updateCategory(input:{id:$i,patch:$p}){clientMutationId}}", json!({"i": id, "p": {field: v}})), |_| ());
                        });
                        opts.append(&cb);
                    }
                    let mb = gtk::MenuButton::builder().icon_name("emblem-system-symbolic").valign(gtk::Align::Center).tooltip_text("Category options").popover(&gtk::Popover::builder().child(&opts).build()).build();
                    mb.add_css_class("flat");
                    r.add_suffix(&mb);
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
    *cats_ref.borrow_mut() = Some(load_cats.clone());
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
    let (groups, load_backend) = server_settings(ctx, &page);
    extra_server_rows(ctx, &groups);

    // ---- Backup & restore
    let g = adw::PreferencesGroup::builder().title("Backup &amp; restore").description("Library, categories, chapters, history, trackers and app settings (Suwayomi backup format)").build();
    let (r, b) = button_row("Create backup", "", "Save…");
    let c = ctx.clone();
    b.connect_clicked(move |_| {
        let c2 = c.clone();
        c.run(|cl| {
            let url = s(&cl.gql("mutation{createBackup(input:{}){url}}", json!({}))?["createBackup"]["url"]);
            let name = url.rsplit('/').next().unwrap_or("tsukiyo.tachibk").to_string();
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
            let (c3, p2) = (c2.clone(), p.clone());
            // Komikku shows missing sources/trackers before restoring.
            c2.run(
                move |cl| {
                    let name = p2.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    cl.upload("query($b:Upload!){validateBackup(input:{backup:$b}){missingSources{id name} missingTrackers{name}}}", "b", &name, std::fs::read(&p2)?)
                },
                move |v| {
                    let names = |k: &str| arr(&v["validateBackup"][k]).iter().map(|x| if s(&x["name"]).is_empty() { format!("source {}", s(&x["id"])) } else { s(&x["name"]) }).collect::<Vec<_>>();
                    let (srcs, trk) = (names("missingSources"), names("missingTrackers"));
                    if srcs.is_empty() && trk.is_empty() {
                        return restore(&c3, p);
                    }
                    let mut body = String::new();
                    if !srcs.is_empty() {
                        body += &format!("Install these sources from Extensions to update their entries:\n{}\n\n", srcs.join(", "));
                    }
                    if !trk.is_empty() {
                        body += &format!("Log in to these trackers to keep tracking:\n{}", trk.join(", "));
                    }
                    let d = adw::AlertDialog::new(Some("Restore backup?"), Some(body.trim()));
                    d.add_responses(&[("cancel", "Cancel"), ("restore", "Restore anyway")]);
                    d.set_response_appearance("restore", adw::ResponseAppearance::Suggested);
                    let (c4, w) = (c3.clone(), c3.window.clone());
                    d.connect_response(Some("restore"), move |_, _| restore(&c4, p.clone()));
                    d.present(Some(&w));
                },
            );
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
        c.run(|_| diagnostics_zip(), move |bytes| save_bytes(&c2, "tsukiyo-diagnostics.zip", bytes));
    });
    g.add(&r);
    page.add(&g);

    let loaded = std::cell::Cell::new(false);
    page.stack.connect_map(move |_| {
        if !loaded.replace(true) {
            load_cats();
            lt();
            load_backend();
        }
    });
    page.root()
}

fn restore(ctx: &Ctx, p: std::path::PathBuf) {
    let c = ctx.clone();
    ctx.run(move |cl| {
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
    }, move |msg| c.toast(msg));
}

use std::cell::{Cell, RefCell};

/// Settings split into sections instead of one long scroll; each group lands in a section by its title.
struct Sections {
    stack: adw::ViewStack,
    pages: Vec<(&'static str, adw::PreferencesPage)>,
}

const SECTIONS: &[(&str, &str, &[&str])] = &[
    ("General", "emblem-system-symbolic", &["Appearance"]),
    ("Library", "view-grid-symbolic", &["Library", "Categories", "Library updates", "Downloads"]),
    ("Reader", "view-paged-symbolic", &["Reader"]),
    ("Tracking", "emblem-synchronizing-symbolic", &["Trackers", "Sync (SyncYomi)", "KOReader sync"]),
    ("Data", "drive-harddisk-symbolic", &["Backup &amp; restore", "Automatic backups", "Storage &amp; diagnostics"]),
    ("Server", "network-server-symbolic", &["Network", "OPDS feed", "Advanced"]),
];

impl Sections {
    fn new() -> Self {
        let stack = adw::ViewStack::builder().vhomogeneous(false).hhomogeneous(false).build();
        let pages = SECTIONS
            .iter()
            .map(|(name, icon, _)| {
                let p = adw::PreferencesPage::new();
                stack.add_titled_with_icon(&p, Some(name), name, icon);
                (*name, p)
            })
            .collect();
        Sections { stack, pages }
    }

    fn add(&self, g: &adw::PreferencesGroup) {
        let title = g.title();
        let section = SECTIONS.iter().position(|s| s.2.contains(&title.as_str())).unwrap_or(0);
        self.pages[section].1.add(g);
    }

    /// Wide: a section sidebar beside the page (hairline between them). Narrow: icon tabs above it instead.
    fn root(&self) -> gtk::Widget {
        let sidebar = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::Single).build();
        sidebar.add_css_class("navigation-sidebar");
        sidebar.update_property(&[gtk::accessible::Property::Label("Settings sections")]);
        for (name, icon, _) in SECTIONS {
            let b = gtk::Box::builder().spacing(12).margin_start(6).margin_end(6).build();
            b.append(&gtk::Image::from_icon_name(icon));
            b.append(&gtk::Label::builder().label(*name).xalign(0.0).build());
            let row = gtk::ListBoxRow::builder().child(&b).name(*name).build();
            sidebar.append(&row);
        }
        // Dev only: MD_SETTINGS=<n> opens the n-th section (screenshots).
        let first = if cfg!(debug_assertions) { std::env::var("MD_SETTINGS").ok().and_then(|v| v.parse().ok()).unwrap_or(0) } else { 0 };
        let st = self.stack.clone();
        sidebar.connect_row_selected(move |_, row| {
            if let Some(r) = row {
                st.set_visible_child_name(&r.widget_name());
            }
        });
        sidebar.select_row(sidebar.row_at_index(first).as_ref());
        let sb = sidebar.clone();
        self.stack.connect_visible_child_name_notify(move |st| {
            let i = st.visible_child_name().and_then(|n| SECTIONS.iter().position(|s| s.0 == n.as_str()));
            if let Some(row) = i.and_then(|i| sb.row_at_index(i as i32)) {
                if !row.is_selected() {
                    sb.select_row(Some(&row));
                }
            }
        });
        let side = gtk::ScrolledWindow::builder().child(&sidebar).hscrollbar_policy(gtk::PolicyType::Never).width_request(220).margin_top(16).margin_start(12).build();
        let rule = gtk::Separator::new(gtk::Orientation::Vertical);
        let switcher = adw::ViewSwitcher::builder().stack(&self.stack).policy(adw::ViewSwitcherPolicy::Narrow).halign(gtk::Align::Center).margin_top(6).visible(false).build();
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&gtk::ScrolledWindow::builder().child(&switcher).vscrollbar_policy(gtk::PolicyType::Never).build());
        content.append(&self.stack);
        content.set_hexpand(true);
        self.stack.set_vexpand(true);
        let b = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        b.append(&side);
        b.append(&rule);
        b.append(&content);
        // Settings is rebuilt on every open: a breakpoint bin dies with the page instead of piling setters onto the
        // shared window breakpoint.
        crate::narrow_bin(&b, 780.0, |bp| {
            for (w, v) in [(side.upcast_ref::<gtk::Widget>(), false), (rule.upcast_ref(), false), (switcher.upcast_ref(), true)] {
                bp.add_setter(w, "visible", Some(&v.to_value()));
            }
        })
        .upcast()
    }
}

#[derive(Clone, Copy)]
enum K {
    Bool,
    Int(f64, f64),
    Float(f64, f64),
    /// ISO-8601 duration edited as minutes.
    Minutes,
    Text,
    Secret,
    Pick(&'static [(&'static str, &'static str)]),
}

const STRATEGY: &[(&str, &str)] = &[("PROMPT", "Ask"), ("KEEP_REMOTE", "Use remote progress"), ("KEEP_LOCAL", "Keep local progress"), ("DISABLED", "Don't sync")];

/// Suwayomi server settings shown in Settings, by group (Komikku: Library, Downloads, Backup, Advanced, Sync).
const SERVER: &[(&str, &str, &[(&str, &str, &str, K)])] = &[
    ("Library updates", "Global updates check every library entry for new chapters", &[
        ("globalUpdateInterval", "Automatic update interval (hours)", "0 = off; minimum 6", K::Float(0.0, 168.0)),
        ("updateMangas", "Refresh metadata", "Also update covers, titles and descriptions", K::Bool),
        ("excludeUnreadChapters", "Skip entries with unread chapters", "", K::Bool),
        ("excludeNotStarted", "Skip entries that haven't been started", "", K::Bool),
        ("excludeCompleted", "Skip completed entries", "", K::Bool),
    ]),
    ("Downloads", "", &[
        ("downloadsPath", "Downloads folder", "Empty = default", K::Text),
        ("downloadAsCbz", "Save as CBZ archive", "", K::Bool),
        ("autoDownloadNewChapters", "Auto-download new chapters", "", K::Bool),
        ("autoDownloadNewChaptersLimit", "Auto-download limit", "New chapters per entry per update, 0 = no limit", K::Int(0.0, 100.0)),
        ("excludeEntryWithUnreadChapters", "Skip entries with unread chapters", "Don't auto-download if there are unread chapters", K::Bool),
        ("autoDownloadIgnoreReUploads", "Ignore re-uploads", "Don't auto-download chapters that were already read", K::Bool),
    ]),
    ("Automatic backups", "Created by the backend on a schedule", &[
        ("backupInterval", "Backup interval (days)", "0 = off", K::Int(0.0, 30.0)),
        ("backupTime", "Backup time", "HH:MM", K::Text),
        ("backupTTL", "Keep backups for (days)", "0 = forever", K::Int(0.0, 365.0)),
        ("backupPath", "Backup folder", "Empty = default", K::Text),
        ("autoBackupIncludeManga", "Include library entries", "", K::Bool),
        ("autoBackupIncludeCategories", "Include categories", "", K::Bool),
        ("autoBackupIncludeChapters", "Include chapters", "", K::Bool),
        ("autoBackupIncludeTracking", "Include tracking", "", K::Bool),
        ("autoBackupIncludeHistory", "Include history", "", K::Bool),
        ("autoBackupIncludeClientData", "Include app settings", "", K::Bool),
        ("autoBackupIncludeServerSettings", "Include server settings", "", K::Bool),
    ]),
    ("Network", "", &[
        ("maxSourcesInParallel", "Sources in parallel", "", K::Int(1.0, 20.0)),
        ("kcefEnabled", "WebView for sources (KCEF)", "Needed by some sources; restart to apply", K::Bool),
        ("flareSolverrEnabled", "FlareSolverr", "Solve Cloudflare challenges through a FlareSolverr instance", K::Bool),
        ("flareSolverrUrl", "FlareSolverr URL", "", K::Text),
        ("flareSolverrTimeout", "FlareSolverr timeout (s)", "", K::Int(10.0, 600.0)),
        ("flareSolverrSessionName", "FlareSolverr session", "", K::Text),
        ("flareSolverrSessionTtl", "FlareSolverr session TTL (min)", "", K::Int(1.0, 1440.0)),
        ("flareSolverrAsResponseFallback", "Use FlareSolverr response as fallback", "", K::Bool),
        ("socksProxyEnabled", "SOCKS proxy", "", K::Bool),
        ("socksProxyVersion", "SOCKS version", "", K::Int(4.0, 5.0)),
        ("socksProxyHost", "Proxy host", "", K::Text),
        ("socksProxyPort", "Proxy port", "", K::Text),
        ("socksProxyUsername", "Proxy username", "", K::Text),
        ("socksProxyPassword", "Proxy password", "", K::Secret),
    ]),
    ("Sync (SyncYomi)", "Sync library, chapters and history with a SyncYomi server", &[
        ("syncYomiEnabled", "Enable sync", "", K::Bool),
        ("syncYomiHost", "Server", "", K::Text),
        ("syncYomiApiKey", "API key", "", K::Secret),
        ("syncInterval", "Sync interval (minutes)", "0 = manual only", K::Minutes),
        ("syncDataManga", "Sync library entries", "", K::Bool),
        ("syncDataCategories", "Sync categories", "", K::Bool),
        ("syncDataChapters", "Sync chapters", "", K::Bool),
        ("syncDataTracking", "Sync tracking", "", K::Bool),
        ("syncDataHistory", "Sync history", "", K::Bool),
    ]),
    ("KOReader sync", "Share reading progress with KOReader devices (kosync)", &[
        ("koreaderSyncStrategyForward", "Remote progress is ahead", "", K::Pick(STRATEGY)),
        ("koreaderSyncStrategyBackward", "Remote progress is behind", "", K::Pick(STRATEGY)),
        ("koreaderSyncChecksumMethod", "Document matching", "", K::Pick(&[("BINARY", "File contents"), ("FILENAME", "File name")])),
    ]),
    ("OPDS feed", "Catalog for e-readers at http://127.0.0.1:PORT/api/opds/v1.2 (reachable from other devices only with remote_access)", &[
        ("opdsItemsPerPage", "Items per page", "", K::Int(10.0, 5000.0)),
        ("opdsChapterSortOrder", "Chapter order", "", K::Pick(&[("DESC", "Newest first"), ("ASC", "Oldest first")])),
        ("opdsShowOnlyUnreadChapters", "Only unread chapters", "", K::Bool),
        ("opdsShowOnlyDownloadedChapters", "Only downloaded chapters", "", K::Bool),
        ("opdsMarkAsReadOnDownload", "Mark read when downloaded through OPDS", "", K::Bool),
        ("opdsEnablePageReadProgress", "Page-level read progress", "", K::Bool),
        ("opdsSkipChapterMetadataFeed", "Skip chapter metadata feed", "", K::Bool),
        ("opdsUseBinaryFileSizes", "Binary file sizes (KiB/MiB)", "", K::Bool),
        ("opdsCbzMimetype", "CBZ MIME type", "", K::Pick(&[("MODERN", "Modern"), ("LEGACY", "Legacy"), ("COMPATIBLE", "Compatible")])),
    ]),
    ("Advanced", "", &[
        ("localSourcePath", "Local source folder", "Series folders/archives shown under the Local source; empty = default", K::Text),
        ("debugLogsEnabled", "Verbose backend logs", "", K::Bool),
    ]),
];

/// "PT1H30M" → 90.
fn iso_minutes(v: &str) -> f64 {
    let (mut n, mut m) = (String::new(), 0.0);
    for c in v.chars() {
        match c {
            '0'..='9' | '.' => n.push(c),
            'D' | 'H' | 'M' | 'S' => {
                m += n.parse::<f64>().unwrap_or(0.0) * match c { 'D' => 1440.0, 'H' => 60.0, 'M' => 1.0, _ => 1.0 / 60.0 };
                n.clear();
            }
            _ => n.clear(),
        }
    }
    m
}

const SET: &str = "mutation($s:PartialSettingsTypeInput!){setSettings(input:{settings:$s}){clientMutationId}}";

/// One preferences group per SERVER entry; returns the groups (for extra rows) and a loader that fills them.
fn server_settings(ctx: &Ctx, page: &Sections) -> (std::collections::HashMap<&'static str, adw::PreferencesGroup>, Rc<dyn Fn()>) {
    let loading = Rc::new(Cell::new(true));
    let fill: Rc<RefCell<Vec<Box<dyn Fn(&Value)>>>> = Rc::default();
    let mut groups = std::collections::HashMap::new();
    let mut keys = vec![];
    for &(gname, desc, rows) in SERVER {
        let g = adw::PreferencesGroup::builder().title(gname).description(desc).build();
        for &(key, title, sub, kind) in rows {
            keys.push(key);
            let send = {
                let (ctx, loading) = (ctx.clone(), loading.clone());
                move |v: Value| {
                    if !loading.get() {
                        ctx.run(move |c| c.gql(SET, json!({"s": {key: v}})), |_| ())
                    }
                }
            };
            let w: gtk::Widget = match kind {
                K::Bool => {
                    let r = adw::SwitchRow::builder().title(title).subtitle(sub).build();
                    r.connect_active_notify(move |r| send(json!(r.is_active())));
                    let r2 = r.clone();
                    fill.borrow_mut().push(Box::new(move |st| r2.set_active(st[key] == true)));
                    r.upcast()
                }
                K::Int(a, b) | K::Float(a, b) => {
                    let r = adw::SpinRow::with_range(a, b, 1.0);
                    r.set_title(title);
                    r.set_subtitle(sub);
                    let float = matches!(kind, K::Float(..));
                    r.connect_value_notify(move |r| {
                        let v = r.value();
                        // Backend minimum update interval is 6 h unless disabled.
                        send(if float { json!(if key == "globalUpdateInterval" && v > 0.0 { v.max(6.0) } else { v }) } else { json!(v as i64) })
                    });
                    let r2 = r.clone();
                    fill.borrow_mut().push(Box::new(move |st| r2.set_value(st[key].as_f64().unwrap_or(0.0))));
                    r.upcast()
                }
                K::Minutes => {
                    let r = adw::SpinRow::with_range(0.0, 10080.0, 5.0);
                    r.set_title(title);
                    r.set_subtitle(sub);
                    r.connect_value_notify(move |r| send(json!(format!("PT{}M", r.value() as i64))));
                    let r2 = r.clone();
                    fill.borrow_mut().push(Box::new(move |st| r2.set_value(iso_minutes(&s(&st[key])))));
                    r.upcast()
                }
                K::Text | K::Secret => {
                    let r: adw::EntryRow = if matches!(kind, K::Secret) { adw::PasswordEntryRow::new().upcast() } else { adw::EntryRow::new() };
                    r.set_title(&if sub.is_empty() { title.to_string() } else { format!("{title} ({sub})") });
                    r.set_show_apply_button(true);
                    r.connect_apply(move |e| send(json!(e.text().to_string())));
                    let r2 = r.clone();
                    fill.borrow_mut().push(Box::new(move |st| r2.set_text(&s(&st[key]))));
                    r.upcast()
                }
                K::Pick(opts) => {
                    let labels: Vec<&str> = opts.iter().map(|o| o.1).collect();
                    let r = adw::ComboRow::builder().title(title).subtitle(sub).model(&gtk::StringList::new(&labels)).build();
                    r.connect_selected_notify(move |r| send(json!(opts[r.selected() as usize].0)));
                    let r2 = r.clone();
                    fill.borrow_mut().push(Box::new(move |st| r2.set_selected(opts.iter().position(|o| st[key] == o.0).unwrap_or(0) as u32)));
                    r.upcast()
                }
            };
            g.add(&w);
        }
        page.add(&g);
        groups.insert(gname, g);
    }
    let q = format!("{{settings{{{}}}}}", keys.join(" "));
    let ctx = ctx.clone();
    let load = Rc::new(move || {
        let (fill, loading, q) = (fill.clone(), loading.clone(), q.clone());
        ctx.run(move |c| c.gql(&q, json!({})), move |v| {
            loading.set(true);
            for f in fill.borrow().iter() {
                f(&v["settings"]);
            }
            loading.set(false);
        });
    });
    (groups, load)
}

/// Actions that aren't plain settings: sync now, KOReader account, cookies, server info.
fn extra_server_rows(ctx: &Ctx, groups: &std::collections::HashMap<&'static str, adw::PreferencesGroup>) {
    let (r, b) = button_row("Sync now", "", "Sync");
    let (c, rr) = (ctx.clone(), r.clone());
    let show_status = move |rr: &adw::ActionRow, st: &Value| {
        rr.set_subtitle(&match s(&st["state"]).as_str() {
            "" => "Never synced".to_string(),
            "ERROR" => format!("Last sync failed: {}", s(&st["errorMessage"])),
            state => format!("Last sync: {}", state.to_lowercase().replace('_', " ")),
        })
    };
    let ss = show_status.clone();
    b.connect_clicked(move |b| {
        let (c2, rr, b, b2, ss) = (c.clone(), rr.clone(), b.clone(), b.clone(), ss.clone());
        b.set_sensitive(false);
        c.run_or(
            |cl| {
                let r = s(&cl.gql("mutation{startSync(input:{}){result}}", json!({}))?["startSync"]["result"]);
                if r == "SYNC_DISABLED" {
                    return Err("Sync is disabled: enable it and set the server first".into());
                }
                for _ in 0..300 {
                    let st = cl.gql("{lastSyncStatus{state errorMessage}}", json!({}))?["lastSyncStatus"].clone();
                    if matches!(s(&st["state"]).as_str(), "SUCCESS" | "ERROR") {
                        return Ok(st);
                    }
                    std::thread::sleep(std::time::Duration::from_secs(1));
                }
                Err("Sync still running after 5 min".into())
            },
            move |st| {
                b.set_sensitive(true);
                ss(&rr, &st);
                c2.toast("Sync finished")
            },
            move |_| b2.set_sensitive(true),
        );
    });
    let rr = r.clone();
    ctx.run(|cl| cl.gql("{lastSyncStatus{state errorMessage}}", json!({})), move |v| show_status(&rr, &v["lastSyncStatus"]));
    groups["Sync (SyncYomi)"].add(&r);

    // KOReader account.
    let (kr, kb) = button_row("Account", "", "Log in");
    let refresh: Rc<dyn Fn()> = {
        let (ctx, kr, kb) = (ctx.clone(), kr.clone(), kb.clone());
        Rc::new(move || {
            let (kr, kb) = (kr.clone(), kb.clone());
            ctx.run(|cl| cl.gql("{koSyncStatus{isLoggedIn serverAddress username}}", json!({})), move |v| {
                let st = &v["koSyncStatus"];
                let on = st["isLoggedIn"] == true;
                kr.set_subtitle(&if on { format!("{} @ {}", s(&st["username"]), s(&st["serverAddress"])) } else { "Not connected".into() });
                kb.set_label(if on { "Log out" } else { "Log in" });
            });
        })
    };
    refresh();
    let c = ctx.clone();
    kb.connect_clicked(move |b| {
        let rf = refresh.clone();
        if b.label().as_deref() == Some("Log out") {
            return c.run(|cl| cl.gql("mutation{logoutKoSyncAccount(input:{}){clientMutationId}}", json!({})), move |_| rf());
        }
        let body = adw::PreferencesGroup::builder().margin_start(12).margin_end(12).margin_bottom(12).build();
        let server = adw::EntryRow::builder().title("Server").text("https://sync.koreader.rocks").build();
        let user = adw::EntryRow::builder().title("Username").build();
        let pass = adw::PasswordEntryRow::builder().title("Password").build();
        let go = gtk::Button::builder().label("Connect").margin_top(12).build();
        go.add_css_class("suggested-action");
        for w in [server.upcast_ref::<gtk::Widget>(), user.upcast_ref(), pass.upcast_ref(), go.upcast_ref()] {
            body.add(w);
        }
        let tv = adw::ToolbarView::new();
        tv.add_top_bar(&adw::HeaderBar::new());
        tv.set_content(Some(&body));
        let d = adw::Dialog::builder().title("KOReader sync").content_width(460).child(&tv).build();
        let (c2, d2) = (c.clone(), d.clone());
        go.connect_clicked(move |_| {
            let (a, u, p, d, rf, c3) = (server.text().to_string(), user.text().to_string(), pass.text().to_string(), d2.clone(), rf.clone(), c2.clone());
            c2.run(
                move |cl| cl.gql("mutation($a:String!,$u:String!,$p:String!){connectKoSyncAccount(input:{serverAddress:$a,username:$u,password:$p}){message status{isLoggedIn}}}", json!({"a": a, "u": u, "p": p})),
                move |v| {
                    let r = &v["connectKoSyncAccount"];
                    if r["status"]["isLoggedIn"] == true {
                        d.close();
                    }
                    c3.toast(if s(&r["message"]).is_empty() { "Connected".to_string() } else { s(&r["message"]) });
                    rf();
                },
            );
        });
        d.present(Some(&c.window));
    });
    groups["KOReader sync"].add(&kr);

    let adv = &groups["Advanced"];
    let (r, b) = button_row("Clear cookies", "Sign-ins and Cloudflare clearance stored for sources", "Clear");
    let c = ctx.clone();
    b.connect_clicked(move |_| {
        let c2 = c.clone();
        c.run(|cl| cl.gql("mutation{clearCookiesAndCache(input:{}){clientMutationId}}", json!({})), move |_| c2.toast("Cookies cleared"));
    });
    adv.add(&r);
    let about = row("Suwayomi Server", "");
    let a = about.clone();
    ctx.run(
        |cl| {
            let mut v = cl.gql("{aboutServer{version buildType}}", json!({}))?;
            // Asks GitHub, which rate-limits (HTTP 403): optional, never an error toast.
            v["checkForServerUpdates"] = cl.gql("{checkForServerUpdates{channel tag}}", json!({})).map(|u| u["checkForServerUpdates"].clone()).unwrap_or_default();
            Ok(v)
        },
        move |v| {
            let ver = s(&v["aboutServer"]["version"]);
            let newer: Vec<String> = arr(&v["checkForServerUpdates"]).iter().filter(|u| s(&u["tag"]) != ver).map(|u| format!("{} {}", s(&u["channel"]), s(&u["tag"]))).collect();
            a.set_subtitle(&format!("{ver} ({}) · data in {}{}", s(&v["aboutServer"]["buildType"]), data_dir().join("backend").display(), if newer.is_empty() { String::new() } else { format!(" · available: {}", newer.join(", ")) }));
        },
    );
    adv.add(&about);
    adv.add(&row("Port, remote access, JVM heap", "~/.config/tsukiyo/config.toml: port = 4567, remote_access = false, jvm_max_heap = \"1g\" (restart to apply)"));
    // Server password (basic auth). The app sends the same credentials, kept in config.toml (owner-only).
    let (ar, ab) = button_row("Password protection", "", "Enable");
    let refresh_auth: Rc<dyn Fn()> = {
        let (ctx, ar, ab) = (ctx.clone(), ar.clone(), ab.clone());
        Rc::new(move || {
            let (ar, ab) = (ar.clone(), ab.clone());
            ctx.run(|cl| cl.gql("{settings{authMode authUsername}}", json!({})), move |v| {
                let on = v["settings"]["authMode"] != "NONE";
                ar.set_subtitle(&if on { format!("On ({}) for user {}", s(&v["settings"]["authMode"]).to_lowercase().replace('_', " "), s(&v["settings"]["authUsername"])) } else { "Off: anyone who can reach the backend port can use it (relevant with remote_access)".into() });
                ab.set_label(if on { "Disable" } else { "Enable" });
            });
        })
    };
    refresh_auth();
    let c = ctx.clone();
    ab.connect_clicked(move |b| {
        let rf = refresh_auth.clone();
        if b.label().as_deref() == Some("Disable") {
            return c.run(
                |cl| {
                    cl.gql(SET, json!({"s": {"authMode": "NONE"}}))?;
                    cl.set_auth(None);
                    crate::config::set(&[("auth_user", None), ("auth_password", None)])?;
                    Ok(())
                },
                move |_| rf(),
            );
        }
        let body = adw::PreferencesGroup::builder().margin_start(12).margin_end(12).margin_bottom(12).description("HTTP basic auth for the backend API, OPDS and covers. Tsukiyo stores the same credentials in ~/.config/tsukiyo/config.toml.").build();
        let user = adw::EntryRow::builder().title("Username").build();
        let pass = adw::PasswordEntryRow::builder().title("Password").build();
        let go = gtk::Button::builder().label("Enable").margin_top(12).build();
        go.add_css_class("suggested-action");
        for w in [user.upcast_ref::<gtk::Widget>(), pass.upcast_ref(), go.upcast_ref()] {
            body.add(w);
        }
        let tv = adw::ToolbarView::new();
        tv.add_top_bar(&adw::HeaderBar::new());
        tv.set_content(Some(&body));
        let d = adw::Dialog::builder().title("Password protection").content_width(460).child(&tv).build();
        let (c2, d2) = (c.clone(), d.clone());
        go.connect_clicked(move |_| {
            let (u, p, d, rf) = (user.text().to_string(), pass.text().to_string(), d2.clone(), rf.clone());
            if u.is_empty() || p.is_empty() {
                return c2.toast("Enter a username and password");
            }
            c2.run(
                move |cl| {
                    // Persist first: if the app can't remember the password it must not turn auth on.
                    crate::config::set(&[("auth_user", Some(&u)), ("auth_password", Some(&p))])?;
                    cl.gql(SET, json!({"s": {"authMode": "BASIC_AUTH", "authUsername": u, "authPassword": p}}))?;
                    cl.set_auth(Some((&u, &p)));
                    Ok(())
                },
                move |_| {
                    d.close();
                    rf()
                },
            );
        });
        d.present(Some(&c.window));
    });
    adv.add(&ar);
    let (r, b) = button_row("Reset server settings", "Restore every backend setting above to its default", "Reset");
    b.add_css_class("destructive-action");
    let c = ctx.clone();
    b.connect_clicked(move |_| {
        let c2 = c.clone();
        c.run(|cl| cl.gql("mutation{resetSettings(input:{}){clientMutationId}}", json!({})), move |_| c2.toast("Server settings reset; reopen Settings to see them"));
    });
    adv.add(&r);
}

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
                Err(e) => return c2.toast(e.to_string()),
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
    fn parses_iso_durations_as_minutes() {
        assert_eq!(super::iso_minutes("PT0S"), 0.0);
        assert_eq!(super::iso_minutes("PT1H30M"), 90.0);
        assert_eq!(super::iso_minutes("P1DT2H"), 1560.0);
        assert_eq!(super::iso_minutes("PT90S"), 1.5);
    }

    #[test]
    fn redacts_secret_lines() {
        let out = super::redact("ok line\nSet-Cookie: cf=abc\nAuthorization: Bearer x\nfine");
        assert_eq!(out, "ok line\n[redacted line]\n[redacted line]\nfine");
    }
}
