//! ~/.config/manga-desktop/{config,shortcuts}.toml (SPEC §12.2, §9.7).
//! shortcut: flat `key = value` lines only (no tables/arrays), enough for these two files; switch to the toml crate if they grow sections.
use gtk::{gdk, glib};
use std::collections::HashMap;
use std::path::PathBuf;

fn dir() -> PathBuf {
    glib::user_config_dir().join("manga-desktop")
}

fn parse(text: &str) -> HashMap<String, String> {
    text.lines()
        .map(|l| l.split_once('#').map_or(l, |(a, _)| a).trim())
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), v.trim().trim_matches('"').to_string()))
        .filter(|(k, _)| !k.is_empty())
        .collect()
}

fn read(name: &str) -> HashMap<String, String> {
    std::fs::read_to_string(dir().join(name)).map(|t| parse(&t)).unwrap_or_default()
}

/// Settings that must be known before the backend starts (so they can't live in backend meta).
pub struct Config {
    pub port: String,
    /// Bind 0.0.0.0 instead of loopback. Off unless the user opts in (SPEC §6.2, §16.3).
    pub remote_access: bool,
    /// Passed to the JVM as -Xmx, e.g. "1g".
    pub jvm_max_heap: Option<String>,
}

impl Config {
    pub fn load() -> Self {
        let m = read("config.toml");
        Config {
            port: m.get("port").cloned().unwrap_or_else(|| "4567".into()),
            remote_access: m.get("remote_access").is_some_and(|v| v == "true"),
            jvm_max_heap: m.get("jvm_max_heap").cloned(),
        }
    }
}

pub const ACTIONS: &[(&str, &str)] = &[
    ("right", "Right"),
    ("left", "Left"),
    ("next", "space Page_Down Down"),
    ("prev", "BackSpace Page_Up Up"),
    ("first", "Home"),
    ("last", "End"),
    ("fullscreen", "f F11"),
    ("zoom_in", "plus equal KP_Add"),
    ("zoom_out", "minus KP_Subtract"),
    ("zoom_reset", "0 KP_0"),
    ("exit", "Escape"),
    ("next_chapter", "bracketright n"),
    ("prev_chapter", "bracketleft p"),
    ("cycle_mode", "m"),
    ("toggle_direction", "d"),
    ("toggle_overlay", "o Return"),
    ("autoscroll", "a"),
    ("autoscroll_faster", "period"),
    ("autoscroll_slower", "comma"),
];

/// Key name -> action. Defaults from ACTIONS, overridden per action by shortcuts.toml (`next = space Page_Down`).
pub struct Keymap(HashMap<gdk::Key, &'static str>);

impl Keymap {
    pub fn load() -> Self {
        Self::from(&read("shortcuts.toml"))
    }

    fn from(overrides: &HashMap<String, String>) -> Self {
        let mut map = HashMap::new();
        // Defaults first, user overrides second so a reassigned key wins over another action's default.
        for user in [false, true] {
            for (action, default) in ACTIONS {
                let keys = match (user, overrides.get(*action)) {
                    (false, None) => *default,
                    (true, Some(s)) => s.as_str(),
                    _ => continue,
                };
                for k in keys.split_whitespace().filter_map(gdk::Key::from_name) {
                    map.insert(k.to_lower(), *action);
                }
            }
        }
        Keymap(map)
    }

    pub fn action(&self, key: gdk::Key) -> Option<&'static str> {
        self.0.get(&key.to_lower()).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_overrides() {
        let m = parse("# c\nport = \"4600\" # trailing\nremote_access=true\n\nbad line\nnext = n\n");
        assert_eq!(m["port"], "4600");
        assert_eq!(m["remote_access"], "true");
        assert!(!m.contains_key("bad line"));
        let k = Keymap::from(&m);
        assert_eq!(k.action(gdk::Key::n), Some("next"));
        assert_eq!(k.action(gdk::Key::space), None, "override replaces the default keys");
        assert_eq!(k.action(gdk::Key::Right), Some("right"));
        assert_eq!(k.action(gdk::Key::F), Some("fullscreen"), "case-insensitive");
    }
}
