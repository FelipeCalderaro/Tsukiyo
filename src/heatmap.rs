//! Library hero: a year of reading as a day-by-day heatmap (after bklit's heatmap chart), from this library's
//! last-read times and the public activity log of the trackers the user is logged in to.
use crate::backend::{Client, Result};
use crate::{Ctx, arr, s};
use adw::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, gio, glib, graphene, gsk};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

pub const PREF: &str = "md.library.heatmap";
const WEEKS: i64 = 53;
const DAY: i64 = 86_400;
/// Chapters read per local day (days since 1970-01-01).
type Days = BTreeMap<i64, u32>;

fn day_of(ts: i64) -> i64 {
    let offset = glib::DateTime::from_unix_local(ts).map(|d| d.utc_offset().as_seconds()).unwrap_or(0);
    (ts + offset).div_euclid(DAY)
}

fn day_fmt(day: i64, f: &str) -> String {
    glib::DateTime::from_unix_utc(day * DAY).and_then(|d| d.format(f)).map(|g| g.to_string()).unwrap_or_default()
}

/// 0 = Sunday, the first row (1970-01-01 was a Thursday).
fn weekday(day: i64) -> i64 {
    (day + 4).rem_euclid(7)
}

// ---- data

/// One day's number: the trackers averaged, or this library's own count when that is higher. The app pushes what it
/// reads to the trackers, so adding the two would count chapters twice.
fn combine(local: &Days, trackers: &[(String, Days)]) -> Days {
    let mut out = local.clone();
    for day in trackers.iter().flat_map(|t| t.1.keys()) {
        let sum: u32 = trackers.iter().map(|t| t.1.get(day).copied().unwrap_or(0)).sum();
        let mean = (f64::from(sum) / trackers.len() as f64).round() as u32;
        let e = out.entry(*day).or_default();
        *e = (*e).max(mean);
    }
    out.retain(|_, n| *n > 0);
    out
}

/// Quartiles of the active days, so one binge doesn't wash out every ordinary day.
fn cuts(days: &Days) -> [u32; 3] {
    let mut v: Vec<u32> = days.values().copied().collect();
    v.sort_unstable();
    [1, 2, 3].map(|q| v.get(v.len() * q / 4).copied().unwrap_or(u32::MAX))
}

fn level(n: u32, cuts: [u32; 3]) -> usize {
    if n == 0 { 0 } else { 1 + cuts.iter().filter(|c| n > **c).count() }
}

/// Days in a row with reading, ending today (or yesterday: today isn't over).
fn streak(days: &Days, today: i64) -> i64 {
    let end = if days.contains_key(&today) { today } else { today - 1 };
    (0..).take_while(|i| days.contains_key(&(end - i))).count() as i64
}

/// Suwayomi keeps only the latest read per chapter, so a reread moves the chapter to its new day.
fn local_days(c: &Client, since: i64) -> Result<Days> {
    let v = c.gql("query($t:LongString!){chapters(filter:{isRead:{equalTo:true},lastReadAt:{greaterThan:$t}}){nodes{lastReadAt}}}", json!({"t": since.to_string()}))?;
    let mut d = Days::new();
    for ch in arr(&v["chapters"]["nodes"]) {
        if let Ok(ts) = s(&ch["lastReadAt"]).parse() {
            *d.entry(day_of(ts)).or_default() += 1;
        }
    }
    Ok(d)
}

/// Chapters in an AniList activity: "12" or "12 - 15".
fn anilist_count(progress: &str) -> u32 {
    let mut n = progress.split(" - ").filter_map(|x| x.trim().parse::<u32>().ok());
    match (n.next(), n.next()) {
        (Some(a), Some(b)) => b.saturating_sub(a) + 1,
        (Some(_), None) => 1,
        _ => 0,
    }
}

/// Chapters in a Shikimori history line: "Прочитаны с 29-й по 43-ю главы" (29 to 43), "Прочитаны 16-я и 17-я главы",
/// "Прочитана 21 глава", "Прочитано 16 глав" (a count). Lists, scores and volumes are 0.
fn shikimori_count(text: &str) -> u32 {
    if !text.starts_with("Прочитан") || !text.contains("глав") {
        return 0;
    }
    let n: Vec<u32> = text.split(|c: char| !c.is_ascii_digit()).filter_map(|x| x.parse().ok()).collect();
    match n[..] {
        [a, b] => b.saturating_sub(a) + 1,
        [n] if text.starts_with("Прочитано") => n,
        [_] => 1,
        _ => 0,
    }
}

/// (user id, [(unix time, chapters)]) since `since`, found from one of the user's own list entries: the backend keeps
/// the login to itself, but an entry names its owner and the log is public (private profiles just yield an error).
type Fetch = fn(&ureq::Agent, i64, i64) -> Result<(i64, Vec<(i64, u32)>)>;
// MyAnimeList, MangaUpdates and Bangumi have no history without the user's credentials; Kitsu's log answers HTTP 500.
const LOGS: &[(&str, Fetch)] = &[("AniList", anilist), ("Shikimori", shikimori)];
/// ponytail: 2000 activities a fetch; anything older is missing on the first sync of a very busy year.
const PAGES: i64 = 40;

/// Retry once after a minute: both sites limit requests per minute.
fn patient<T>(f: impl Fn() -> Result<T>) -> Result<T> {
    f().or_else(|_| {
        std::thread::sleep(std::time::Duration::from_secs(61));
        f()
    })
}

fn anilist(agent: &ureq::Agent, entry: i64, since: i64) -> Result<(i64, Vec<(i64, u32)>)> {
    let ask = |q: &str, vars: Value| -> Result<Value> {
        // 30 requests a minute.
        std::thread::sleep(std::time::Duration::from_millis(2100));
        let mut v: Value = agent.post("https://graphql.anilist.co").send_json(json!({"query": q, "variables": vars}))?.body_mut().read_json()?;
        match v["errors"].get(0) {
            Some(e) => Err(s(&e["message"]).into()),
            None => Ok(v["data"].take()),
        }
    };
    let user = ask("query($i:Int){MediaList(id:$i){userId}}", json!({"i": entry}))?["MediaList"]["userId"].as_i64().ok_or("no AniList user")?;
    let mut out = vec![];
    for page in 1..=PAGES {
        let v = patient(|| ask("query($u:Int,$p:Int,$t:Int){Page(page:$p,perPage:50){pageInfo{hasNextPage} activities(userId:$u,type:MANGA_LIST,sort:ID_DESC,createdAt_greater:$t){... on ListActivity{createdAt progress}}}}", json!({"u": user, "p": page, "t": since})))?;
        out.extend(arr(&v["Page"]["activities"]).iter().filter_map(|a| Some((a["createdAt"].as_i64()?, anilist_count(a["progress"].as_str()?)))));
        if v["Page"]["pageInfo"]["hasNextPage"] != true {
            break;
        }
    }
    Ok((user, out))
}

fn shikimori(agent: &ureq::Agent, entry: i64, since: i64) -> Result<(i64, Vec<(i64, u32)>)> {
    let get = |path: String| -> Result<Value> {
        std::thread::sleep(std::time::Duration::from_secs(1));
        Ok(agent.get(format!("https://shikimori.io/api/{path}")).header("User-Agent", "Tsukiyo").call()?.body_mut().read_json()?)
    };
    let user = get(format!("v2/user_rates/{entry}"))?["user_id"].as_i64().ok_or("no Shikimori user")?;
    let mut out = vec![];
    for page in 1..=PAGES {
        let items = arr(&patient(|| get(format!("users/{user}/history?target_type=Manga&limit=100&page={page}")))?);
        let at = |x: &Value| glib::DateTime::from_iso8601(&s(&x["created_at"]), None).map(|d| d.to_unix()).unwrap_or(0);
        out.extend(items.iter().map(|x| (at(x), shikimori_count(&s(&x["description"])))).filter(|x| x.0 > since));
        if items.len() < 100 || items.last().is_none_or(|x| at(x) <= since) {
            break;
        }
    }
    Ok((user, out))
}

fn cache_file() -> std::path::PathBuf {
    crate::cache_dir().join("reading-activity.json")
}

/// {tracker: {user, at, days: {day: chapters}}}
fn cached() -> Value {
    std::fs::read(cache_file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_else(|| json!({}))
}

fn cached_days(v: &Value) -> Days {
    v["days"].as_object().into_iter().flatten().filter_map(|(k, n)| Some((k.parse().ok()?, n.as_u64()? as u32))).collect()
}

/// (tracker, one of the user's list entries) for logged-in trackers that have a public log.
fn logged_in(c: &Client) -> Result<Vec<(&'static str, Fetch, i64)>> {
    let v = c.gql("{trackers{nodes{name isLoggedIn trackRecords{nodes{libraryId}}}}}", json!({}))?;
    let entry = |name: &str| {
        let ts = arr(&v["trackers"]["nodes"]);
        let t = ts.iter().find(|t| t["name"] == name && t["isLoggedIn"] == true)?;
        // Newest first: an old entry may have been deleted on the tracker, or belong to an earlier account.
        arr(&t["trackRecords"]["nodes"]).iter().rev().find_map(|r| s(&r["libraryId"]).parse::<i64>().ok().filter(|i| *i > 0))
    };
    Ok(LOGS.iter().filter_map(|(n, f)| Some((*n, *f, entry(n)?))).collect())
}

/// Bring the cached logs up to date, at most every 30 minutes. Returns whether any changed.
fn sync_trackers(logs: &[(&'static str, Fetch, i64)]) -> bool {
    let now = glib::real_time() / 1_000_000;
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(std::time::Duration::from_secs(20))).build().into();
    let mut all = cached();
    let mut changed = false;
    for (name, fetch, entry) in logs {
        let old = all[*name].clone();
        if now - old["at"].as_i64().unwrap_or(0) < 1800 {
            continue;
        }
        let oldest = day_of(now) - WEEKS * 7;
        // Trackers merge and edit recent activity, so the last two days are read again.
        let from = old["synced"].as_i64().map_or(oldest, |t| (day_of(t) - 2).max(oldest));
        let read = |from: i64| fetch(&agent, *entry, (from - 1) * DAY);
        let fetched = read(from).and_then(|(user, log)| {
            // Another account: the old days aren't this user's.
            if from > oldest && old["user"] != user { read(oldest).map(|(u, l)| (u, l, oldest)) } else { Ok((user, log, from)) }
        });
        all[*name] = match fetched {
            Ok((user, log, from)) => {
                let mut days = cached_days(&old);
                days.retain(|d, _| (oldest..from).contains(d));
                for (d, n) in log.into_iter().map(|(t, n)| (day_of(t), n)).filter(|(d, n)| *d >= from && *n > 0) {
                    *days.entry(d).or_default() += n;
                }
                changed = true;
                json!({"user": user, "at": now, "synced": now, "days": days.iter().map(|(d, n)| (d.to_string(), json!(n))).collect::<serde_json::Map<_, _>>()})
            }
            Err(e) => {
                // Offline, private profile…: keep what we had and try again later.
                eprintln!("reading activity from {name}: {e}");
                let mut v = if old.is_object() { old } else { json!({}) };
                v["at"] = json!(now);
                v
            }
        };
    }
    let _ = std::fs::create_dir_all(crate::cache_dir());
    let _ = std::fs::write(cache_file(), all.to_string());
    changed
}

// ---- chart

const LEFT: f32 = 34.0;
const TOP: f32 = 20.0;
const CELL: f32 = 14.0;
const STEP: f32 = 17.0;
/// Enter: columns sweep in over 1100 ms, each cell settling over 450 ms.
const SWEEP: f64 = 1100.0;
const SETTLE: f64 = 450.0;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Chart {
        pub days: RefCell<Days>,
        pub local: RefCell<Days>,
        pub trackers: RefCell<Vec<(String, Days)>>,
        pub today: Cell<i64>,
        pub active: Cell<Option<i64>>,
        pub active_level: Cell<Option<usize>>,
        pub clock: Cell<f64>,
        /// Legend swatches: the stylesheet colours them, and the cells take each level's colour from them.
        pub swatches: RefCell<Vec<gtk::Box>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Chart {
        const NAME: &'static str = "TsukiyoHeatmap";
        type Type = super::Chart;
        type ParentType = gtk::Widget;

        fn class_init(c: &mut Self::Class) {
            c.set_css_name("heatmap");
            c.set_accessible_role(gtk::AccessibleRole::Img);
        }
    }

    impl ObjectImpl for Chart {}

    impl WidgetImpl for Chart {
        fn measure(&self, o: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            let (min, nat) = match o {
                gtk::Orientation::Horizontal => (LEFT + 8.0 * STEP, LEFT + WEEKS as f32 * STEP),
                _ => (TOP + 7.0 * STEP, TOP + 7.0 * STEP),
            };
            (min as i32, nat as i32, -1, -1)
        }

        fn snapshot(&self, snap: &gtk::Snapshot) {
            let w = self.obj();
            let (days, weeks, first, today) = (self.days.borrow(), w.weeks(), w.first(), self.today.get());
            let cuts = cuts(&days);
            let colors: Vec<gdk::RGBA> = self.swatches.borrow().iter().map(|s| s.color()).collect();
            let text = |t: &str, x: f32, y: f32| {
                let l = w.create_pango_layout(Some(t));
                snap.save();
                snap.translate(&graphene::Point::new(x, y));
                snap.append_layout(&l, &w.color());
                snap.restore();
            };
            for row in [1, 3, 5] {
                text(&day_fmt(first + row, "%a"), 0.0, TOP + row as f32 * STEP - 1.0);
            }
            let mut last = -3;
            for col in 0..weeks {
                let start = first + col * 7;
                let month = day_fmt(start, "%b");
                // A label needs three columns; the last ones would run off the edge.
                if (col == 0 || month != day_fmt(start - 7, "%b")) && col - last >= 3 && col + 2 <= weeks {
                    text(&month, LEFT + col as f32 * STEP, 0.0);
                    last = col;
                }
                let t = ((self.clock.get() - col as f64 / weeks as f64 * SWEEP) / SETTLE).clamp(0.0, 1.0);
                let shown = 1.0 - (1.0 - t).powi(3);
                for day in (start..start + 7).take_while(|d| *d <= today) {
                    let lv = level(days.get(&day).copied().unwrap_or(0), cuts);
                    let dim = self.active.get().is_some_and(|a| a != day) || self.active_level.get().is_some_and(|l| l != lv);
                    let Some(mut c) = colors.get(lv).copied() else { continue };
                    c.set_alpha(c.alpha() * shown as f32 * if dim { 0.3 } else { 1.0 });
                    let r = w.cell(day);
                    snap.push_rounded_clip(&gsk::RoundedRect::from_rect(r, 2.0));
                    snap.append_color(&c, &r);
                    snap.pop();
                }
            }
            if let (Some(day), true) = (self.active.get(), w.has_visible_focus()) {
                let ring = gsk::RoundedRect::from_rect(w.cell(day).inset_r(-2.0, -2.0), 4.0);
                snap.append_border(&ring, &[1.5; 4], &[w.color(); 4]);
            }
        }
    }
}

glib::wrapper! {
    pub struct Chart(ObjectSubclass<imp::Chart>) @extends gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Chart {
    fn new() -> Self {
        let w: Self = glib::Object::builder().property("focusable", true).property("has-tooltip", true).property("hexpand", true).build();
        let motion = gtk::EventControllerMotion::new();
        let c = w.downgrade();
        motion.connect_motion(move |_, x, y| if let Some(c) = c.upgrade() { c.activate_day(c.day_at(x as f32, y as f32)) });
        let c = w.downgrade();
        motion.connect_leave(move |_| if let Some(c) = c.upgrade() { c.activate_day(None) });
        w.add_controller(motion);
        let keys = gtk::EventControllerKey::new();
        let c = w.downgrade();
        keys.connect_key_pressed(move |_, k, _, _| {
            let Some(c) = c.upgrade() else { return glib::Propagation::Proceed };
            let step = match k {
                gdk::Key::Left => -7,
                gdk::Key::Right => 7,
                gdk::Key::Up => -1,
                gdk::Key::Down => 1,
                _ => return glib::Propagation::Proceed,
            };
            let today = c.imp().today.get();
            let day = c.imp().active.get().map_or(today, |d| (d + step).clamp(c.first(), today));
            c.activate_day(Some(day));
            c.update_property(&[gtk::accessible::Property::Description(&c.describe(day))]);
            c.trigger_tooltip_query();
            glib::Propagation::Stop
        });
        w.add_controller(keys);
        w.connect_has_focus_notify(|c| if !c.has_focus() { c.activate_day(None) });
        w.connect_query_tooltip(|c, x, y, keyboard, tip| {
            let day = if keyboard { c.imp().active.get() } else { c.day_at(x as f32, y as f32) };
            let Some(day) = day else { return false };
            let r = c.cell(day);
            tip.set_text(Some(&c.describe(day)));
            tip.set_tip_area(&gdk::Rectangle::new(r.x() as i32, r.y() as i32, CELL as i32, CELL as i32));
            true
        });
        w
    }

    /// As many recent weeks as fit, up to a year.
    fn weeks(&self) -> i64 {
        (((self.width() as f32 - LEFT) / STEP) as i64).clamp(1, WEEKS)
    }

    /// The Sunday of the first column.
    fn first(&self) -> i64 {
        let today = self.imp().today.get();
        today - weekday(today) - (self.weeks() - 1) * 7
    }

    fn cell(&self, day: i64) -> graphene::Rect {
        let i = day - self.first();
        graphene::Rect::new(LEFT + (i / 7) as f32 * STEP, TOP + (i % 7) as f32 * STEP, CELL, CELL)
    }

    fn day_at(&self, x: f32, y: f32) -> Option<i64> {
        if x < LEFT || !(TOP..TOP + 7.0 * STEP).contains(&y) {
            return None;
        }
        let day = self.first() + ((x - LEFT) / STEP) as i64 * 7 + ((y - TOP) / STEP) as i64;
        (day <= self.imp().today.get()).then_some(day)
    }

    fn activate_day(&self, day: Option<i64>) {
        if self.imp().active.replace(day) != day {
            self.queue_draw();
        }
    }

    /// "54 chapters on Tue 3 November", then where the number comes from when there is more than one source.
    fn describe(&self, day: i64) -> String {
        let i = self.imp();
        let of = |d: &Days| d.get(&day).copied().unwrap_or(0);
        let n = of(&i.days.borrow());
        let mut t = format!("{} on {}", chapters(n), day_fmt(day, "%a %-d %B"));
        let trackers = i.trackers.borrow();
        if n > 0 && !trackers.is_empty() {
            t += &format!("\nThis library {}", of(&i.local.borrow()));
            for (name, d) in trackers.iter() {
                t += &format!(" · {name} {}", of(d));
            }
        }
        t
    }
}

fn chapters(n: u32) -> String {
    match n {
        0 => "No chapters".into(),
        1 => "1 chapter".into(),
        n => format!("{n} chapters"),
    }
}

/// The hero card and its refresh. Hidden while there is nothing to show or the setting is off.
pub fn hero(ctx: &Ctx) -> (gtk::Widget, Rc<dyn Fn()>) {
    let chart = Chart::new();
    let label = |css: &[&str]| gtk::Label::builder().xalign(0.0).wrap(true).css_classes(css.iter().map(|c| c.to_string()).collect::<Vec<_>>()).build();
    let (total, sub, run, best) = (label(&["title-1", "numeric"]), label(&["dim-label"]), label(&["caption"]), label(&["caption", "dim-label"]));
    let stats = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).valign(gtk::Align::Center).width_request(170).build();
    let head = gtk::Label::builder().label("Reading activity").xalign(0.0).css_classes(["eyebrow"]).build();
    run.set_margin_top(8);
    for l in [&head, &total, &sub, &run, &best] {
        stats.append(l);
    }

    let source = gtk::Label::builder().xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).css_classes(["caption", "dim-label"]).build();
    let legend = gtk::Box::builder().spacing(3).margin_start(LEFT as i32).margin_top(6).build();
    let word = |t: &str| gtk::Label::builder().label(t).css_classes(["caption", "dim-label"]).margin_start(3).margin_end(3).build();
    legend.append(&source);
    legend.append(&word("Less"));
    for lv in 0..5 {
        let sw = gtk::Box::builder().width_request(11).height_request(11).valign(gtk::Align::Center).css_classes(["heat".to_string(), format!("heat-{lv}")]).build();
        let m = gtk::EventControllerMotion::new();
        let set = |c: &Chart, l| {
            c.imp().active_level.set(l);
            c.queue_draw()
        };
        let c = chart.clone();
        m.connect_enter(move |_, _, _| set(&c, Some(lv)));
        let c = chart.clone();
        m.connect_leave(move |_| set(&c, None));
        sw.add_controller(m);
        legend.append(&sw);
        chart.imp().swatches.borrow_mut().push(sw);
    }
    legend.append(&word("More"));
    let right = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).build();
    right.append(&chart);
    right.append(&legend);

    let card = gtk::Box::builder().spacing(24).css_classes(["reading-hero"]).visible(false).build();
    card.append(&stats);
    card.append(&right);
    crate::narrow().add_setter(&card, "orientation", Some(&gtk::Orientation::Vertical.to_value()));

    let show = {
        let (chart, card) = (chart.clone(), card.clone());
        Rc::new(move |local: Days, trackers: Vec<(String, Days)>| {
            let i = chart.imp();
            let today = day_of(glib::real_time() / 1_000_000);
            let mut days = combine(&local, &trackers);
            days.retain(|d, _| (today - weekday(today) - (WEEKS - 1) * 7..=today).contains(d));
            let first_show = !card.is_visible();
            card.set_visible(!days.is_empty());
            let n: u32 = days.values().sum();
            total.set_label(&n.to_string());
            sub.set_label("chapters in the last year");
            run.set_label(&match streak(&days, today) {
                0 => format!("{} active days", days.len()),
                1 => format!("1 day streak · {} active days", days.len()),
                k => format!("{k} day streak · {} active days", days.len()),
            });
            if let Some((d, n)) = days.iter().max_by_key(|x| x.1) {
                best.set_label(&format!("Best day: {n} on {}", day_fmt(*d, "%-d %b")));
            }
            let names: Vec<&str> = trackers.iter().map(|t| t.0.as_str()).collect();
            source.set_label(&match names[..] {
                [] => String::new(),
                [one] => format!("With {one}"),
                _ => format!("Average of {}", names.join(" and ")),
            });
            chart.update_property(&[gtk::accessible::Property::Label(&format!("Reading activity: {n} chapters in the last year, {} active days", days.len()))]);
            i.today.set(today);
            *i.days.borrow_mut() = days;
            *i.local.borrow_mut() = local;
            *i.trackers.borrow_mut() = trackers;
            if first_show && card.is_visible() {
                let c = chart.clone();
                let target = adw::CallbackAnimationTarget::new(move |v| {
                    c.imp().clock.set(v);
                    c.queue_draw()
                });
                // Jumps to the end when the desktop's animations are off.
                adw::TimedAnimation::builder().widget(&chart).value_from(0.0).value_to(SWEEP + SETTLE).duration((SWEEP + SETTLE) as u32).easing(adw::Easing::Linear).target(&target).build().play();
            }
            chart.queue_draw();
        })
    };

    let busy: Rc<Cell<bool>> = Rc::default();
    let (c, out) = (ctx.clone(), card.clone());
    let refresh = Rc::new(move || {
        if c.pref(PREF, "true") != "true" {
            return card.set_visible(false);
        }
        if busy.replace(true) {
            return;
        }
        let (client, show, busy) = (c.client.clone(), show.clone(), busy.clone());
        // Silent: the library's own query already reports a backend that doesn't answer.
        glib::spawn_future_local(async move {
            let since = glib::real_time() / 1_000_000 - (WEEKS * 7 + 1) * DAY;
            let first = gio::spawn_blocking(move || -> Result<_> { Ok((local_days(&client, since)?, logged_in(&client)?)) }).await;
            if let Ok(Ok((local, logs))) = first {
                let names: Vec<&str> = logs.iter().map(|l| l.0).collect();
                let known = move || {
                    let v = cached();
                    names.iter().filter(|n| v[**n]["synced"].is_i64()).map(|n| (n.to_string(), cached_days(&v[*n]))).collect::<Vec<_>>()
                };
                show(local.clone(), known());
                if let Ok(true) = gio::spawn_blocking(move || sync_trackers(&logs)).await {
                    show(local, known());
                }
            }
            busy.set(false);
        });
    });
    (out.upcast(), refresh)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn averages_trackers_without_double_counting() {
        let d = |v: &[(i64, u32)]| v.iter().copied().collect::<Days>();
        let (a, b) = (("A".to_string(), d(&[(1, 4), (2, 10)])), ("B".to_string(), d(&[(1, 8)])));
        assert_eq!(combine(&d(&[(1, 5), (3, 2)]), &[a.clone(), b]), d(&[(1, 6), (2, 5), (3, 2)]));
        assert_eq!(combine(&d(&[(1, 9)]), &[a]), d(&[(1, 9), (2, 10)]), "the higher of library and tracker, never the sum");
        assert_eq!(combine(&d(&[(1, 9)]), &[]), d(&[(1, 9)]));
    }

    #[test]
    fn levels_and_streaks() {
        let days: Days = [(1, 1), (2, 2), (3, 3), (4, 4), (5, 5), (6, 6), (7, 7), (8, 500)].into();
        let c = cuts(&days);
        assert_eq!([0, 1, 4, 6, 7, 500].map(|n| level(n, c)), [0, 1, 2, 3, 3, 4], "{c:?}");
        assert_eq!((streak(&days, 8), streak(&days, 9), streak(&days, 10)), (8, 8, 0));
        assert_eq!((weekday(0), weekday(3)), (4, 0));
    }

    #[test]
    fn reads_tracker_logs() {
        assert_eq!(["12", "12 - 15", "", "1 - 155"].map(anilist_count), [1, 4, 0, 155]);
        let t = ["Прочитаны с 29-й по 43-ю главы", "Прочитаны 16-я и 17-я главы", "Прочитана 21 глава", "Прочитано 16 глав", "Прочитано 10 томов", "Прочитано и оценено на <b>7</b>", "Добавлено в список"];
        assert_eq!(t.map(shikimori_count), [15, 2, 1, 16, 0, 0, 0]);
    }
}
