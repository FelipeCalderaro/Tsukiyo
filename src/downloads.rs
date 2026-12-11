//! Download queue (SPEC §13.1, §14.4): active/failed queue with controls, completed downloads, disk usage.
use crate::backend::data_dir;
use crate::{Ctx, arr, boxed_list, column, row, s, scrolled};
use adw::prelude::*;
use gtk::glib;
use serde_json::json;
use std::cell::RefCell;
use std::rc::Rc;

fn dir_size(p: &std::path::Path) -> u64 {
    std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| match e.metadata() {
        Ok(m) if m.is_dir() => dir_size(&e.path()),
        Ok(m) => m.len(),
        Err(_) => 0,
    }).sum()
}

fn mutate(ctx: &Ctx, q: &'static str, vars: serde_json::Value) {
    ctx.run(move |c| c.gql(q, vars), |_| ());
}

pub fn page(ctx: &Ctx) -> (gtk::Widget, Rc<dyn Fn(bool)>) {
    let state = gtk::Label::builder().xalign(0.0).hexpand(true).build();
    let toggle = gtk::Button::with_label("Start");
    let clear = gtk::Button::with_label("Clear queue");
    let usage = gtk::Label::new(None);
    usage.add_css_class("dim-label");
    usage.add_css_class("numeric");
    state.add_css_class("heading");
    let bar = crate::wrap_bar(6);
    bar.append(&state);
    bar.append(&usage);
    bar.append(&toggle);
    bar.append(&clear);
    let queue = boxed_list();
    let done_title = gtk::Label::builder().label("Downloaded chapters").xalign(0.0).margin_top(12).build();
    done_title.add_css_class("eyebrow");
    let done = boxed_list();
    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
    body.append(&bar);
    body.append(&queue);
    body.append(&done_title);
    body.append(&done);

    let running = Rc::new(RefCell::new(false));
    let c = ctx.clone();
    let r = running.clone();
    toggle.connect_clicked(move |_| {
        if *r.borrow() {
            mutate(&c, "mutation{stopDownloader(input:{}){clientMutationId}}", json!({}));
        } else {
            // Times out harmlessly when the queue drains before STARTED is reported (seen in extension compatibility runs).
            c.run(|cl| cl.gql("mutation{startDownloader(input:{}){clientMutationId}}", json!({})).or_else(|e| if e.to_string().contains("Timed out") { Ok(json!(null)) } else { Err(e) }), |_| ());
        }
    });
    let c = ctx.clone();
    clear.connect_clicked(move |_| {
        let c2 = c.clone();
        crate::confirm(&c, "Clear the download queue?", "Queued chapters are removed. Chapters already downloaded stay.", "Clear queue", move || {
            mutate(&c2, "mutation{clearDownloader(input:{}){clientMutationId}}", json!({}))
        });
    });

    // Only re-render the queue when it changed, so buttons don't flicker under the pointer.
    let last_sig = Rc::new(RefCell::new("\u{0}".to_string())); // never a real signature, so the first poll renders (empty queue too)
    let poll: Rc<dyn Fn(bool)> = {
        let (ctx, queue, done, state, toggle, running, usage) = (ctx.clone(), queue.clone(), done.clone(), state.clone(), toggle.clone(), running.clone(), usage.clone());
        Rc::new(move |full: bool| {
            let (ctx2, queue, done, state, toggle, running, usage, last_sig, done_title) = (ctx.clone(), queue.clone(), done.clone(), state.clone(), toggle.clone(), running.clone(), usage.clone(), last_sig.clone(), done_title.clone());
            ctx.run(
                move |c| {
                    let q = c.gql("{downloadStatus{state queue{state progress tries position chapter{id name} manga{title thumbnailUrl}}}}", json!({}))?;
                    let d = if full {
                        Some((c.gql("{chapters(condition:{isDownloaded:true},order:[{by:FETCHED_AT,byType:DESC}],first:100){totalCount nodes{id name manga{title thumbnailUrl}}}}", json!({}))?, dir_size(&data_dir().join("backend/downloads"))))
                    } else {
                        None
                    };
                    Ok((q, d))
                },
                move |(q, d)| {
                    let st = &q["downloadStatus"];
                    let is_running = st["state"] == "STARTED";
                    *running.borrow_mut() = is_running;
                    toggle.set_label(if is_running { "Pause" } else { "Start" });
                    let items = arr(&st["queue"]);
                    let failed = items.iter().filter(|x| x["state"] == "ERROR").count();
                    state.set_text(&format!("{} {} queued · {failed} failed", if is_running { "Downloading ·" } else { "Paused ·" }, items.len()));
                    let sig = items.iter().map(|x| format!("{}{}{}", x["chapter"]["id"], x["state"], x["tries"])).collect::<String>();
                    if *last_sig.borrow() != sig {
                        *last_sig.borrow_mut() = sig;
                        queue.remove_all();
                        for it in &items {
                            let cid = it["chapter"]["id"].as_i64().unwrap_or(0);
                            let err = it["state"] == "ERROR";
                            let r = row(&format!("{} · {}", s(&it["manga"]["title"]), s(&it["chapter"]["name"])), &if err { format!("Failed after {} tries", it["tries"]) } else if it["state"] == "DOWNLOADING" { format!("Downloading · {:.0}%", it["progress"].as_f64().unwrap_or(0.0) * 100.0) } else { "Queued".to_string() });
                            let pb = gtk::ProgressBar::builder().fraction(it["progress"].as_f64().unwrap_or(0.0)).valign(gtk::Align::Center).width_request(120).build();
                            pb.set_widget_name(&format!("pb{cid}"));
                            r.add_prefix(&cover_thumb(&ctx2, &s(&it["manga"]["thumbnailUrl"])));
                            r.add_suffix(&pb);
                            if err {
                                let retry = gtk::Button::builder().label("Retry").tooltip_text("Download again").valign(gtk::Align::Center).build();
                                retry.add_css_class("compact");
                                r.add_css_class("failed");
                                let c = ctx2.clone();
                                retry.connect_clicked(move |_| c.run(move |cl| {
                                    cl.gql("mutation($i:Int!){dequeueChapterDownload(input:{id:$i}){clientMutationId}}", json!({"i": cid}))?;
                                    cl.gql("mutation($i:Int!){enqueueChapterDownload(input:{id:$i}){clientMutationId}}", json!({"i": cid}))
                                }, |_| ()));
                                r.add_suffix(&retry);
                            }
                            let top = gtk::Button::builder().icon_name("go-top-symbolic").tooltip_text("Move to top").valign(gtk::Align::Center).build();
                            top.add_css_class("flat");
                            let c = ctx2.clone();
                            top.connect_clicked(move |_| mutate(&c, "mutation($i:Int!){reorderChapterDownload(input:{chapterId:$i,to:0}){clientMutationId}}", json!({"i": cid})));
                            let cancel = gtk::Button::builder().icon_name("window-close-symbolic").tooltip_text("Cancel").valign(gtk::Align::Center).build();
                            cancel.add_css_class("flat");
                            let c = ctx2.clone();
                            cancel.connect_clicked(move |_| mutate(&c, "mutation($i:Int!){dequeueChapterDownload(input:{id:$i}){clientMutationId}}", json!({"i": cid})));
                            r.add_suffix(&top);
                            r.add_suffix(&cancel);
                            queue.append(&r);
                        }
                        if items.is_empty() {
                            queue.append(&row("Queue is empty", "Download chapters from a manga's page"));
                        }
                    } else {
                        // Same rows: just update progress bars.
                        let mut child = queue.first_child();
                        let mut i = 0;
                        while let Some(w) = child {
                            if let (Some(it), Some(pb)) = (items.get(i), find_pb(&w)) {
                                pb.set_fraction(it["progress"].as_f64().unwrap_or(0.0));
                            }
                            child = w.next_sibling();
                            i += 1;
                        }
                    }
                    if let Some((d, bytes)) = d {
                        usage.set_text(&format!("{} on disk", glib::format_size(bytes)));
                        done.remove_all();
                        for ch in arr(&d["chapters"]["nodes"]) {
                            let cid = ch["id"].as_i64().unwrap_or(0);
                            let r = row(&s(&ch["manga"]["title"]), &s(&ch["name"]));
                            r.add_prefix(&cover_thumb(&ctx2, &s(&ch["manga"]["thumbnailUrl"])));
                            let del = gtk::Button::builder().icon_name("user-trash-symbolic").tooltip_text("Remove downloaded chapter").valign(gtk::Align::Center).build();
                            del.add_css_class("flat");
                            let (c, rr) = (ctx2.clone(), r.clone());
                            del.connect_clicked(move |_| {
                                let (c2, rr) = (c.clone(), rr.clone());
                                crate::confirm(&c, "Delete this download?", "The file is removed from this computer. You can download it again.", "Delete", move || {
                                    rr.set_sensitive(false);
                                    mutate(&c2, "mutation($i:Int!){deleteDownloadedChapter(input:{id:$i}){clientMutationId}}", json!({"i": cid}));
                                });
                            });
                            r.add_suffix(&del);
                            done.append(&r);
                        }
                        let total = d["chapters"]["totalCount"].as_i64().unwrap_or(0);
                        done_title.set_text(&format!("Downloaded chapters ({total}{})", if total > 100 { ", newest 100 shown" } else { "" }));
                    }
                },
            );
        })
    };

    // Poll while the tab is visible (1 s queue, full refresh on show).
    // shortcut: polling instead of the GraphQL subscription; switch to the websocket `downloadStatusChanged` if this shows up in profiles.
    let timer: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
    let active: Rc<dyn Fn(bool)> = Rc::new(move |on: bool| {
        let mut t = timer.borrow_mut();
        if on && t.is_none() {
            poll(true);
            let p = poll.clone();
            *t = Some(glib::timeout_add_local(std::time::Duration::from_secs(1), move || {
                p(false);
                glib::ControlFlow::Continue
            }));
        } else if !on {
            if let Some(id) = t.take() {
                id.remove();
            }
        }
    });
    (scrolled(&column(&body)).upcast(), active)
}

fn find_pb(row: &gtk::Widget) -> Option<gtk::ProgressBar> {
    let mut stack = vec![row.clone()];
    while let Some(w) = stack.pop() {
        if let Ok(pb) = w.clone().downcast::<gtk::ProgressBar>() {
            return Some(pb);
        }
        let mut c = w.first_child();
        while let Some(x) = c {
            stack.push(x.clone());
            c = x.next_sibling();
        }
    }
    None
}

/// Queue-row cover: 32 × 48, 2:3 like every cover (Quiet Atelier feedback rows).
fn cover_thumb(ctx: &Ctx, url: &str) -> gtk::Widget {
    let t = crate::thumb(ctx, url, 32, 48, gtk::ContentFit::Cover);
    t.add_css_class("cover");
    t.set_overflow(gtk::Overflow::Hidden);
    t.set_valign(gtk::Align::Center);
    t
}
