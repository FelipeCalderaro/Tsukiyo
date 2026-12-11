//! Chapter list view state (Komikku/Mihon chapter "Filter / Sort / Display" sheet + scanlator filter) and the
//! chapter list handed to the reader (skip read / filtered / duplicate chapters).
//! Per-series values live in manga meta; "Set as default" copies them to global prefs, which unset series fall back to.
use crate::reader::{Chapter, Open};
use crate::{Ctx, arr, s};
use adw::prelude::*;
use gtk::glib;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// JSON array of scanlators to show (per series only). Absent = all.
pub const SCANLATORS: &str = "md.scanlators";
const DOWNLOADED: &str = "md.ch.downloaded";
const UNREAD: &str = "md.ch.unread";
const BOOKMARKED: &str = "md.ch.bookmarked";
/// source | number | date | alpha (reading order is always ascending by this key).
const SORT: &str = "md.sort";
/// desc (newest first) | asc: list display direction only.
const DIR: &str = "md.sort.dir";
/// name | number
const DISPLAY: &str = "md.ch.display";
/// Keys "Set as default" copies (scanlators are series-specific).
const DEFAULTABLE: [&str; 6] = [DOWNLOADED, UNREAD, BOOKMARKED, SORT, DIR, DISPLAY];

pub const SKIP_READ: &str = "md.reader.skip_read";
pub const SKIP_FILTERED: &str = "md.reader.skip_filtered";
pub const SKIP_DUPES: &str = "md.reader.skip_dupes";

fn meta(m: &Value, key: &str) -> Option<String> {
    arr(&m["meta"]).iter().find(|x| x["key"] == key).map(|x| s(&x["value"]))
}

/// Series value, else global default, else `def`.
fn setting(ctx: &Ctx, m: &Value, key: &str, def: &str) -> String {
    meta(m, key).unwrap_or_else(|| ctx.pref(key, def))
}

#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub scanlators: Vec<String>,
    /// "" (any) | "only" | "exclude"
    pub downloaded: String,
    pub unread: String,
    pub bookmarked: String,
    pub sort: String,
    pub desc: bool,
    pub show_number: bool,
}

impl View {
    pub fn of(ctx: &Ctx, m: &Value) -> View {
        // Before per-series direction existed, list direction was the global md.chapters.oldest_first pref.
        let legacy_dir = if ctx.pref("md.chapters.oldest_first", "false") == "true" { "asc" } else { "desc" };
        View {
            scanlators: meta(m, SCANLATORS).and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default(),
            // Komikku "Downloaded only" mode forces the downloaded filter everywhere.
            downloaded: if ctx.pref(crate::DOWNLOADED_ONLY, "false") == "true" { "only".into() } else { setting(ctx, m, DOWNLOADED, "") },
            unread: setting(ctx, m, UNREAD, ""),
            bookmarked: setting(ctx, m, BOOKMARKED, ""),
            sort: setting(ctx, m, SORT, "source"),
            desc: setting(ctx, m, DIR, legacy_dir) != "asc",
            show_number: setting(ctx, m, DISPLAY, "name") == "number",
        }
    }

    /// Number of active filters (for the button label).
    pub fn active(&self, m: &Value) -> usize {
        [&self.downloaded, &self.unread, &self.bookmarked].iter().filter(|x| !x.is_empty()).count() + usize::from(self.scanlator_active(m))
    }

    /// A scanlator filter that matches no chapter (e.g. after a migration) is ignored.
    fn scanlator_active(&self, m: &Value) -> bool {
        !self.scanlators.is_empty() && arr(&m["chapters"]["nodes"]).iter().any(|c| self.scanlators.contains(&s(&c["scanlator"])))
    }

    fn passes(&self, c: &Value, scan: bool) -> bool {
        let tri = |t: &str, flag: bool| t.is_empty() || (t == "only") == flag;
        (!scan || self.scanlators.contains(&s(&c["scanlator"])))
            && tri(&self.downloaded, c["isDownloaded"] == true)
            && tri(&self.unread, c["isRead"] != true)
            && tri(&self.bookmarked, c["isBookmarked"] == true)
    }
}

fn num(c: &Value) -> f64 {
    c["chapterNumber"].as_f64().unwrap_or(-1.0)
}

/// All chapters in reading order (oldest → newest) by the series' sort key, unfiltered.
pub fn sorted(v: &View, m: &Value) -> Vec<Value> {
    let mut ch = arr(&m["chapters"]["nodes"]);
    // Backend sourceOrder: larger = newer in v2.4.2373 (verified against MangaDex/MangaPlus). Tie-breaker for all keys.
    ch.sort_by_key(|c| c["sourceOrder"].as_i64().unwrap_or(0));
    match v.sort.as_str() {
        "number" => ch.sort_by(|a, b| num(a).total_cmp(&num(b))),
        "date" => ch.sort_by_key(|c| c["uploadDate"].as_str().and_then(|d| d.parse::<i64>().ok()).unwrap_or(0)),
        "alpha" => ch.sort_by_key(|c| s(&c["name"]).to_lowercase()),
        _ => {}
    }
    ch
}

/// Chapters the list shows, in reading order.
pub fn visible(v: &View, m: &Value) -> Vec<Value> {
    let scan = v.scanlator_active(m);
    sorted(v, m).into_iter().filter(|c| v.passes(c, scan)).collect()
}

/// Reader chapter list around `chapter_id`, applying the reader's skip settings.
pub fn reader_open(ctx: &Ctx, m: &Value, chapter_id: i64) -> Open {
    let v = View::of(ctx, m);
    let flag = |k: &str, d: &str| ctx.pref(k, d) == "true";
    let list = reader_list(&v, m, chapter_id, flag(SKIP_FILTERED, "true"), flag(SKIP_READ, "false"), flag(SKIP_DUPES, "false"));
    let index = list.iter().position(|c| c["id"].as_i64() == Some(chapter_id)).unwrap_or(0);
    let chapters = list
        .iter()
        .map(|c| Chapter { id: c["id"].as_i64().unwrap_or(0), name: s(&c["name"]), last_page: c["lastPageRead"].as_u64().unwrap_or(0) as usize, is_read: c["isRead"] == true })
        .collect();
    Open { title: s(&m["title"]), manga_id: m["id"].as_i64(), chapters, index, local: None }
}

fn reader_list(v: &View, m: &Value, open: i64, skip_filtered: bool, skip_read: bool, skip_dupes: bool) -> Vec<Value> {
    let all = sorted(v, m);
    let Some(cur) = all.iter().find(|c| c["id"].as_i64() == Some(open)).cloned() else { return all };
    let is_cur = |c: &Value| c["id"].as_i64() == Some(open);
    let scan = v.scanlator_active(m);
    let mut list: Vec<Value> = all.into_iter().filter(|c| is_cur(c) || ((!skip_filtered || v.passes(c, scan)) && (!skip_read || c["isRead"] != true))).collect();
    if skip_dupes {
        // One chapter per number: the open one, else the open chapter's scanlator, else the first in order.
        let sc = s(&cur["scanlator"]);
        let mut best: HashMap<u64, i64> = HashMap::new();
        for c in &list {
            let n = num(c);
            if n < 0.0 {
                continue;
            }
            let id = c["id"].as_i64().unwrap_or(0);
            let e = best.entry(n.to_bits()).or_insert(id);
            if is_cur(c) || (s(&c["scanlator"]) == sc && *e != open && list.iter().find(|x| x["id"].as_i64() == Some(*e)).is_some_and(|x| s(&x["scanlator"]) != sc)) {
                *e = id;
            }
        }
        list.retain(|c| num(c) < 0.0 || best.get(&num(c).to_bits()) == c["id"].as_i64().as_ref());
    }
    list
}

/// Row title for a chapter (Display tab).
pub fn title(v: &View, c: &Value) -> String {
    match c["chapterNumber"].as_f64().filter(|n| v.show_number && *n >= 0.0) {
        Some(n) => format!("Chapter {}", if n.fract() == 0.0 { format!("{n:.0}") } else { n.to_string() }),
        None => s(&c["name"]),
    }
}

/// Filter / Sort / Display dialog. Changes save to the series (debounced) and `reload` the page behind it.
pub fn dialog(ctx: &Ctx, m: &Value, reload: Rc<dyn Fn(bool)>) {
    let id = m["id"].as_i64().unwrap_or(0);
    let v = View::of(ctx, m);
    // Pending writes, flushed 400 ms after the last change so rapid toggles don't race each other.
    let dirty: Rc<RefCell<HashMap<&'static str, String>>> = Rc::default();
    let generation: Rc<std::cell::Cell<u32>> = Rc::default();
    let current: Rc<RefCell<View>> = Rc::new(RefCell::new(v.clone()));
    let commit: Rc<dyn Fn(&'static str, String)> = {
        let (ctx, dirty, generation, reload, current) = (ctx.clone(), dirty.clone(), generation.clone(), reload.clone(), current.clone());
        Rc::new(move |k, val| {
            {
                let mut c = current.borrow_mut();
                match k {
                    DOWNLOADED => c.downloaded = val.clone(),
                    UNREAD => c.unread = val.clone(),
                    BOOKMARKED => c.bookmarked = val.clone(),
                    SORT => c.sort = val.clone(),
                    DIR => c.desc = val != "asc",
                    DISPLAY => c.show_number = val == "number",
                    _ => {}
                }
            }
            dirty.borrow_mut().insert(k, val);
            let n = generation.get().wrapping_add(1);
            generation.set(n);
            let (ctx, dirty, generation, reload) = (ctx.clone(), dirty.clone(), generation.clone(), reload.clone());
            glib::timeout_add_local_once(std::time::Duration::from_millis(400), move || {
                if generation.get() != n {
                    return;
                }
                let writes: Vec<(&str, String)> = dirty.borrow_mut().drain().collect();
                ctx.run(
                    move |c| {
                        for (k, val) in writes {
                            if val.is_empty() && k == SCANLATORS {
                                c.gql("mutation($i:Int!,$k:String!){deleteMangaMeta(input:{mangaId:$i,key:$k}){clientMutationId}}", json!({"i": id, "k": k}))?;
                            } else {
                                c.gql("mutation($i:Int!,$k:String!,$v:String!){setMangaMeta(input:{meta:{mangaId:$i,key:$k,value:$v}}){clientMutationId}}", json!({"i": id, "k": k, "v": val}))?;
                            }
                        }
                        Ok(())
                    },
                    move |_| reload(false),
                );
            });
        })
    };

    // ---- Filter
    let filter = adw::PreferencesPage::new();
    let g = adw::PreferencesGroup::builder().title("Chapters").build();
    for (key, title, cur) in [(DOWNLOADED, "Downloaded", &v.downloaded), (UNREAD, "Unread", &v.unread), (BOOKMARKED, "Bookmarked", &v.bookmarked)] {
        const VALS: [&str; 3] = ["", "only", "exclude"];
        let r = adw::ComboRow::builder().title(title).model(&gtk::StringList::new(&["Any", "Only", "Exclude"])).build();
        r.set_selected(VALS.iter().position(|x| x == cur).unwrap_or(0) as u32);
        let commit = commit.clone();
        r.connect_selected_notify(move |r| commit(key, VALS[r.selected() as usize].to_string()));
        g.add(&r);
    }
    filter.add(&g);

    let mut counts = std::collections::BTreeMap::<String, usize>::new();
    for c in arr(&m["chapters"]["nodes"]) {
        *counts.entry(s(&c["scanlator"])).or_default() += 1;
    }
    if counts.len() > 1 {
        let g = adw::PreferencesGroup::builder().title("Scanlators").description("Show and read only chapters from the checked groups. None checked shows all.").build();
        let active: Vec<String> = v.scanlators.iter().filter(|x| counts.contains_key(*x)).cloned().collect();
        let checks: Rc<RefCell<Vec<(String, gtk::CheckButton)>>> = Rc::default();
        let save: Rc<dyn Fn()> = {
            let (checks, commit) = (checks.clone(), commit.clone());
            Rc::new(move || {
                let picked: Vec<String> = checks.borrow().iter().filter(|(_, cb)| cb.is_active()).map(|(n, _)| n.clone()).collect();
                let all = picked.len() == checks.borrow().len();
                commit(SCANLATORS, if all || picked.is_empty() { String::new() } else { serde_json::to_string(&picked).unwrap_or_default() });
            })
        };
        for (name, n) in &counts {
            let cb = gtk::CheckButton::builder().active(active.contains(name)).valign(gtk::Align::Center).build();
            let r = adw::ActionRow::builder().title(if name.is_empty() { "(no scanlator)" } else { name }).subtitle(format!("{n} chapters")).use_markup(false).activatable_widget(&cb).build();
            r.add_prefix(&cb);
            let save = save.clone();
            cb.connect_toggled(move |_| save());
            checks.borrow_mut().push((name.clone(), cb));
            g.add(&r);
        }
        let clear = gtk::Button::builder().label("Show all").valign(gtk::Align::Center).build();
        clear.add_css_class("flat");
        let checks2 = checks.clone();
        clear.connect_clicked(move |_| checks2.borrow().iter().for_each(|(_, cb)| cb.set_active(false)));
        g.set_header_suffix(Some(&clear));
        filter.add(&g);
    }

    // ---- Sort
    let sort = adw::PreferencesPage::new();
    let g = adw::PreferencesGroup::builder().title("Sort by").description("Also the order the reader follows for next/previous chapter.").build();
    let mut group: Option<gtk::CheckButton> = None;
    for (key, label) in [("source", "By source"), ("number", "By chapter number"), ("date", "By upload date"), ("alpha", "Alphabetically")] {
        let cb = gtk::CheckButton::builder().active(v.sort == key).valign(gtk::Align::Center).build();
        cb.set_group(group.as_ref());
        group.get_or_insert(cb.clone());
        let r = adw::ActionRow::builder().title(label).activatable_widget(&cb).build();
        r.add_prefix(&cb);
        let commit = commit.clone();
        cb.connect_toggled(move |b| {
            if b.is_active() {
                commit(SORT, key.into());
            }
        });
        g.add(&r);
    }
    let dir = adw::ComboRow::builder().title("Direction").model(&gtk::StringList::new(&["Newest first", "Oldest first"])).selected(u32::from(!v.desc)).build();
    let commit2 = commit.clone();
    dir.connect_selected_notify(move |r| commit2(DIR, if r.selected() == 0 { "desc" } else { "asc" }.into()));
    g.add(&dir);
    sort.add(&g);

    // ---- Display
    let display = adw::PreferencesPage::new();
    let g = adw::PreferencesGroup::builder().title("Chapter titles").build();
    let mut group: Option<gtk::CheckButton> = None;
    for (key, label) in [("name", "Source title"), ("number", "Chapter number")] {
        let cb = gtk::CheckButton::builder().active(v.show_number == (key == "number")).valign(gtk::Align::Center).build();
        cb.set_group(group.as_ref());
        group.get_or_insert(cb.clone());
        let r = adw::ActionRow::builder().title(label).activatable_widget(&cb).build();
        r.add_prefix(&cb);
        let commit = commit.clone();
        cb.connect_toggled(move |b| {
            if b.is_active() {
                commit(DISPLAY, key.into());
            }
        });
        g.add(&r);
    }
    display.add(&g);

    // Text tabs: a view switcher wants an icon per page, and there's no fitting filter icon (it drew a missing-image glyph).
    let stack = gtk::Stack::builder().transition_type(gtk::StackTransitionType::Crossfade).build();
    stack.add_titled(&filter, Some("filter"), "Filter");
    stack.add_titled(&sort, Some("sort"), "Sort");
    stack.add_titled(&display, Some("display"), "Display");
    let header = adw::HeaderBar::builder().title_widget(&gtk::StackSwitcher::builder().stack(&stack).build()).build();
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&header);
    tv.set_content(Some(&stack));

    // "Set as default": make this series' current Filter/Sort/Display the default for series without their own.
    let bar = gtk::ActionBar::new();
    let def = gtk::Button::with_label("Set as default");
    def.set_tooltip_text(Some("Use these filter, sort and display settings for every series that has no settings of its own"));
    let (c2, cur2) = (ctx.clone(), current.clone());
    def.connect_clicked(move |_| {
        for (k, val) in DEFAULTABLE.iter().zip(defaults_of(&cur2.borrow())) {
            c2.set_pref(k, &val);
        }
        c2.toast("Saved as default");
    });
    bar.pack_end(&def);
    tv.add_bottom_bar(&bar);

    let dialog = adw::Dialog::builder().title("Chapters").content_width(460).content_height(620).child(&tv).build();
    dialog.present(Some(&ctx.window));
}

/// Values for DEFAULTABLE, in order.
fn defaults_of(v: &View) -> [String; 6] {
    [v.downloaded.clone(), v.unread.clone(), v.bookmarked.clone(), v.sort.clone(), if v.desc { "desc" } else { "asc" }.into(), if v.show_number { "number" } else { "name" }.into()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view() -> View {
        View { scanlators: vec![], downloaded: "".into(), unread: "".into(), bookmarked: "".into(), sort: "source".into(), desc: true, show_number: false }
    }
    fn ch(id: i64, n: f64, sc: &str, read: bool) -> Value {
        json!({"id": id, "sourceOrder": id, "chapterNumber": n, "scanlator": sc, "isRead": read, "name": format!("c{id}"), "uploadDate": (100 - id).to_string()})
    }
    fn ids(v: &[Value]) -> Vec<i64> {
        v.iter().map(|c| c["id"].as_i64().unwrap()).collect()
    }

    #[test]
    fn filter_sort_and_reader_skips() {
        let m = json!({"chapters": {"nodes": [ch(1, 1.0, "A", true), ch(2, 1.0, "B", true), ch(3, 2.0, "B", false), ch(4, 2.0, "A", false), ch(5, 3.0, "A", false)]}, "meta": []});
        let mut v = view();
        assert_eq!(ids(&visible(&v, &m)), [1, 2, 3, 4, 5]);
        v.sort = "date".into();
        assert_eq!(ids(&sorted(&v, &m)), [5, 4, 3, 2, 1], "upload date ascending");
        v.sort = "number".into();
        assert_eq!(ids(&sorted(&v, &m)), [1, 2, 3, 4, 5], "stable on equal numbers");
        v.sort = "source".into();

        v.scanlators = vec!["A".into()];
        assert_eq!(ids(&visible(&v, &m)), [1, 4, 5], "scanlator filter hides the others");
        v.scanlators = vec!["Gone".into()];
        assert_eq!(ids(&visible(&v, &m)), [1, 2, 3, 4, 5], "stale scanlator filter is ignored");
        v.scanlators = vec![];
        v.unread = "only".into();
        assert_eq!(ids(&visible(&v, &m)), [3, 4, 5]);
        v.unread = "exclude".into();
        assert_eq!(ids(&visible(&v, &m)), [1, 2]);
        v.unread = "".into();

        v.scanlators = vec!["A".into()];
        assert_eq!(ids(&reader_list(&v, &m, 1, true, false, false)), [1, 4, 5], "skip filtered");
        assert_eq!(ids(&reader_list(&v, &m, 1, false, false, false)), [1, 2, 3, 4, 5], "filtered kept when not skipping");
        v.scanlators = vec![];
        assert_eq!(ids(&reader_list(&v, &m, 1, true, true, false)), [1, 3, 4, 5], "skip read keeps the open chapter");
        assert_eq!(ids(&reader_list(&v, &m, 1, true, false, true)), [1, 4, 5], "dupes: prefer the open chapter's scanlator");
        assert_eq!(ids(&reader_list(&v, &m, 2, true, false, true)), [2, 3, 5], "dupes from B's point of view");
        assert_eq!(title(&View { show_number: true, ..view() }, &ch(9, 12.5, "", false)), "Chapter 12.5");
    }
}
