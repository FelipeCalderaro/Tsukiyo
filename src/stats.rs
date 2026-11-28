//! Statistics (Komikku "More → Statistics"): library, chapter and tracker totals.
use crate::{Ctx, arr, row, s};
use adw::prelude::*;
use serde_json::json;

const Q: &str = "{mangas(condition:{inLibrary:true}){nodes{status unreadCount downloadCount latestReadChapter{id} source{id}
  chapters{totalCount} trackRecords{nodes{score trackerId}}}} trackers{nodes{id name isLoggedIn}}}";

pub fn open(ctx: &Ctx) {
    let page = adw::PreferencesPage::new();
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&adw::HeaderBar::new());
    tv.set_content(Some(&page));
    ctx.nav.push(&adw::NavigationPage::builder().title("Statistics").child(&tv).build());
    ctx.run(|c| c.gql(Q, json!({})), move |v| {
        let ms = arr(&v["mangas"]["nodes"]);
        let n = |f: &dyn Fn(&serde_json::Value) -> bool| ms.iter().filter(|m| f(m)).count();
        let sum = |f: &dyn Fn(&serde_json::Value) -> i64| ms.iter().map(f).sum::<i64>();
        let total = sum(&|m| m["chapters"]["totalCount"].as_i64().unwrap_or(0));
        let unread = sum(&|m| m["unreadCount"].as_i64().unwrap_or(0));
        let scores: Vec<f64> = ms.iter().flat_map(|m| arr(&m["trackRecords"]["nodes"])).filter_map(|t| t["score"].as_f64()).filter(|x| *x > 0.0).collect();
        let used: std::collections::BTreeSet<i64> = ms.iter().flat_map(|m| arr(&m["trackRecords"]["nodes"])).filter_map(|t| t["trackerId"].as_i64()).collect();
        let tracker_names: Vec<String> = arr(&v["trackers"]["nodes"]).iter().filter(|t| t["id"].as_i64().is_some_and(|i| used.contains(&i))).map(|t| s(&t["name"])).collect();
        let groups: [(&str, Vec<(&str, String)>); 3] = [
            ("Library", vec![
                ("Entries", ms.len().to_string()),
                ("Started", n(&|m| !m["latestReadChapter"].is_null()).to_string()),
                ("Completed (by status)", n(&|m| s(&m["status"]) == "COMPLETED").to_string()),
                ("Fully read", n(&|m| m["unreadCount"] == 0 && m["chapters"]["totalCount"].as_i64().unwrap_or(0) > 0).to_string()),
                ("Local entries", n(&|m| s(&m["source"]["id"]) == "0").to_string()),
            ]),
            ("Chapters", vec![
                ("Total", total.to_string()),
                ("Read", (total - unread).to_string()),
                ("Unread", unread.to_string()),
                ("Downloaded", sum(&|m| m["downloadCount"].as_i64().unwrap_or(0)).to_string()),
            ]),
            ("Trackers", vec![
                ("Tracked entries", n(&|m| !arr(&m["trackRecords"]["nodes"]).is_empty()).to_string()),
                ("Mean score", if scores.is_empty() { "—".into() } else { format!("{:.2}", scores.iter().sum::<f64>() / scores.len() as f64) }),
                ("Trackers used", if tracker_names.is_empty() { "—".into() } else { tracker_names.join(", ") }),
            ]),
        ];
        for (title, rows) in groups {
            let g = adw::PreferencesGroup::builder().title(title).build();
            for (k, val) in rows {
                let r = row(k, "");
                let l = gtk::Label::new(Some(&val));
                l.add_css_class("mono");
                r.add_suffix(&l);
                g.add(&r);
            }
            page.add(&g);
        }
    });
}
