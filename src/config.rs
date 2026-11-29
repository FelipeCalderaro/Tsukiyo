//! ~/.config/tsukiyo/{config,shortcuts}.toml (SPEC §12.2, §9.7).
//! shortcut: flat `key = value` lines only (no tables/arrays), enough for these two files; switch to the toml crate if they grow sections.
use gtk::{gdk, glib};
use std::collections::HashMap;
use std::path::PathBuf;

pub fn dir() -> PathBuf {
    glib::user_config_dir().join("tsukiyo")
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
    /// Backend basic-auth credentials (auth_user / auth_password), sent when the backend requires them.
    pub auth: Option<(String, String)>,
}

impl Config {
    pub fn load() -> Self {
        let m = read("config.toml");
        Config {
            port: m.get("port").cloned().unwrap_or_else(|| "4567".into()),
            remote_access: m.get("remote_access").is_some_and(|v| v == "true"),
            jvm_max_heap: m.get("jvm_max_heap").cloned(),
            auth: m.get("auth_user").filter(|u| !u.is_empty()).map(|u| (u.clone(), m.get("auth_password").cloned().unwrap_or_default())),
        }
    }
}

/// Set (or with None, remove) `key = "value"` lines in config.toml, keeping everything else. The file holds a
/// password once auth is on, so it's written owner-only.
pub fn set(pairs: &[(&str, Option<&str>)]) -> std::io::Result<()> {
    let path = dir().join("config.toml");
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let mut lines: Vec<String> = text.lines().filter(|l| !pairs.iter().any(|(k, _)| l.split_once('=').is_some_and(|(a, _)| a.trim() == *k))).map(String::from).collect();
    for (k, v) in pairs {
        if let Some(v) = v {
            lines.push(format!("{k} = \"{}\"", v.replace('"', "")));
        }
    }
    std::fs::create_dir_all(dir())?;
    std::fs::write(&path, lines.join("\n") + "\n")?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
}

pub const ACTIONS: &[(&str, &str)] = &[
    ("right", "Right"),
    ("left", "Left"),
    ("next", "space Page_Down"),
    ("prev", "BackSpace Page_Up"),
    ("scroll_down", "Down j"),
    ("scroll_up", "Up k"),
    ("first", "Home"),
    ("last", "End"),
    ("fullscreen", "f F11"),
    ("zoom_in", "plus equal KP_Add"),
    ("zoom_out", "minus KP_Subtract"),
    ("zoom_reset", "0 KP_0"),
    ("exit", "Escape"),
    ("next_chapter", "bracketright n"),
    ("prev_chapter", "bracketleft"),
    ("cycle_mode", "m"),
    ("toggle_direction", "d"),
    ("toggle_overlay", "o Return"),
    ("autoscroll", "a p"), // P "plays": start/stop autoscroll
    ("autoscroll_faster", "period"),
    ("autoscroll_slower", "comma"),
    ("display_menu", "c"),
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
    fn default_reader_keys() {
        let k = Keymap::from(&HashMap::new());
        assert_eq!(k.action(gdk::Key::Down), Some("scroll_down"));
        assert_eq!(k.action(gdk::Key::Up), Some("scroll_up"));
        assert_eq!(k.action(gdk::Key::j), Some("scroll_down"));
        assert_eq!(k.action(gdk::Key::space), Some("next"));
        assert_eq!(k.action(gdk::Key::Right), Some("right"));
        assert_eq!(k.action(gdk::Key::c), Some("display_menu"));
        assert_eq!(k.action(gdk::Key::p), Some("autoscroll"));
        assert_eq!(k.action(gdk::Key::P), Some("autoscroll"));
    }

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
