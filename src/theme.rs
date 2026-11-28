//! Inkwright design system (claude.ai artifact HwknCFVuLstpR86xUh6UJA): tokens → GTK/libadwaita CSS, bundled fonts.
//! Two themes: "Night shift" (dark, default) and "Newsprint" (light). Square, ruled, hard shadows, one red pen.

use gtk::gdk;
use std::cell::RefCell;

/// Color tokens as (name, Night shift, Newsprint) — values copied from the design system's tokens.json.
const COLORS: &[(&str, &str, &str)] = &[
    ("paper_0", "#0e0e0d", "#e4e2db"),
    ("paper_1", "#161615", "#efede7"),
    ("paper_2", "#1f1f1d", "#faf9f5"),
    ("paper_3", "#2b2b28", "#d6d3ca"),
    ("rule", "#3a3935", "#b9b5aa"),
    ("rule_strong", "#8e8b82", "#0e0e0d"),
    ("ink", "#edeae2", "#0e0e0d"),
    ("ink_2", "#a3a097", "#4f4d46"),
    ("ink_3", "#6e6c65", "#8c897f"),
    ("on_ink", "#0e0e0d", "#e4e2db"),
    ("proof", "#ff4a2e", "#d42a10"),
    ("on_proof", "#0e0e0d", "#ffffff"),
    ("proof_text", "#ff6a52", "#a8200a"),
    ("plate_cyan", "#36c6f4", "#0079ad"),
    ("on_cyan", "#0e0e0d", "#ffffff"),
    ("plate_yellow", "#ffd60a", "#ffd60a"),
    ("on_yellow", "#0e0e0d", "#0e0e0d"),
    ("flag_text", "#ffd60a", "#6b5000"),
    ("phosphor", "#3ddc84", "#0b6532"),
    ("shadow_float", "#000000", "#0e0e0d"),
];

/// libadwaita's named colors mapped onto the tokens (works on libadwaita ≥ 1.5 via @define-color).
const ADW: &[(&str, &str)] = &[
    ("window_bg_color", "paper_0"),
    ("window_fg_color", "ink"),
    ("view_bg_color", "paper_1"),
    ("view_fg_color", "ink"),
    ("headerbar_bg_color", "paper_1"),
    ("headerbar_fg_color", "ink"),
    ("headerbar_backdrop_color", "paper_1"),
    ("headerbar_border_color", "rule"),
    ("sidebar_bg_color", "paper_1"),
    ("card_bg_color", "paper_1"),
    ("card_fg_color", "ink"),
    ("popover_bg_color", "paper_2"),
    ("popover_fg_color", "ink"),
    ("dialog_bg_color", "paper_2"),
    ("dialog_fg_color", "ink"),
    ("thumbnail_bg_color", "paper_2"),
    ("accent_bg_color", "plate_cyan"),
    ("accent_fg_color", "on_cyan"),
    ("destructive_bg_color", "proof"),
    ("destructive_fg_color", "on_proof"),
    ("destructive_color", "proof_text"),
    ("error_bg_color", "proof"),
    ("error_fg_color", "on_proof"),
    ("error_color", "proof_text"),
    ("warning_bg_color", "plate_yellow"),
    ("warning_fg_color", "on_yellow"),
    ("warning_color", "flag_text"),
    ("success_color", "phosphor"),
];

const BASE_CSS: &str = include_str!("../resources/style.css");

const FONTS: &[(&str, &[u8])] = &[
    ("Archivo.ttf", include_bytes!("../resources/fonts/Archivo.ttf")),
    ("IBMPlexMono-Regular.ttf", include_bytes!("../resources/fonts/IBMPlexMono-Regular.ttf")),
    ("IBMPlexMono-Medium.ttf", include_bytes!("../resources/fonts/IBMPlexMono-Medium.ttf")),
    ("IBMPlexMono-SemiBold.ttf", include_bytes!("../resources/fonts/IBMPlexMono-SemiBold.ttf")),
];

#[link(name = "fontconfig")]
unsafe extern "C" {
    fn FcConfigAppFontAddFile(config: *mut std::ffi::c_void, file: *const std::ffi::c_char) -> std::ffi::c_int;
}

/// Make Archivo + IBM Plex Mono available to this process only (no network, nothing installed system-wide).
/// Call before GTK creates its font map.
pub fn register_fonts() {
    let dir = crate::cache_dir().join("fonts");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    for (name, data) in FONTS {
        let path = dir.join(name);
        if std::fs::metadata(&path).map(|m| m.len() as usize).ok() != Some(data.len()) && std::fs::write(&path, data).is_err() {
            continue;
        }
        let Ok(c) = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()) else { continue };
        // SAFETY: NULL = current fontconfig config; the path is a valid NUL-terminated string that outlives the call.
        unsafe { FcConfigAppFontAddFile(std::ptr::null_mut(), c.as_ptr()) };
    }
}

fn palette_css(dark: bool) -> String {
    let mut css = String::new();
    for (name, d, l) in COLORS {
        css.push_str(&format!("@define-color {name} {};\n", if dark { d } else { l }));
    }
    for (adw, token) in ADW {
        css.push_str(&format!("@define-color {adw} @{token};\n"));
    }
    // plate-cyan is only text-safe in Night shift; Newsprint links/accents use ink.
    let accent = if dark { "plate_cyan" } else { "ink" };
    css.push_str(&format!("@define-color accent_color @{accent};\n"));
    // libadwaita ≥ 1.6 styles through CSS variables; @define-color above covers the 1.5 baseline.
    let custom = ACCENT.with_borrow(|a| a.clone());
    let value = |token: &str| match (&custom, token) {
        // Komikku custom theme colour replaces plate-cyan (accent backgrounds, focus).
        (Some(c), "plate_cyan") => c.clone(),
        _ => COLORS.iter().find(|c| c.0 == token).map(|c| if dark { c.1 } else { c.2 }).unwrap_or("#ff00ff").to_string(),
    };
    if let Some(c) = &custom {
        css.push_str(&format!("@define-color plate_cyan {c};\n@define-color accent_bg_color {c};\n"));
    }
    css.push_str(":root {\n");
    for (adw, token) in ADW.iter().chain(&[("accent_color", accent)]) {
        css.push_str(&format!("  --{}: {};\n", adw.replace('_', "-"), value(token)));
    }
    css.push_str("}\n");
    css
}

thread_local! {
    static PALETTE: RefCell<Option<gtk::CssProvider>> = const { RefCell::new(None) };
    static ACCENT: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Install the stylesheet and keep the palette in sync with the light/dark state.
pub fn install() {
    let display = gdk::Display::default().expect("display");
    let base = gtk::CssProvider::new();
    base.load_from_string(BASE_CSS);
    gtk::style_context_add_provider_for_display(&display, &base, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    let palette = gtk::CssProvider::new();
    gtk::style_context_add_provider_for_display(&display, &palette, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);
    PALETTE.with_borrow_mut(|p| *p = Some(palette));
    let sm = adw::StyleManager::default();
    // Night shift is the default; "system" still prefers it unless the desktop asks for light.
    sm.set_color_scheme(adw::ColorScheme::PreferDark);
    refresh(&sm);
    sm.connect_dark_notify(refresh);
}

fn refresh(sm: &adw::StyleManager) {
    PALETTE.with_borrow(|p| {
        if let Some(p) = p {
            p.load_from_string(&palette_css(sm.is_dark()));
        }
    });
}

/// Custom accent colour ("#rrggbb"), or None for the design system's plate cyan.
pub fn set_accent(hex: Option<&str>) {
    ACCENT.with_borrow_mut(|a| *a = hex.filter(|h| h.len() == 7 && h.starts_with('#')).map(String::from));
    refresh(&adw::StyleManager::default());
}

/// Theme preference: "dark" (Night shift), "light" (Newsprint) or "system".
pub fn set_scheme(pref: &str) {
    adw::StyleManager::default().set_color_scheme(match pref {
        "light" => adw::ColorScheme::ForceLight,
        "dark" => adw::ColorScheme::ForceDark,
        _ => adw::ColorScheme::PreferDark,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every adwaita mapping must point at a defined token, and every token must have both themes.
    #[test]
    fn palette_is_complete() {
        for (_, t) in ADW {
            assert!(COLORS.iter().any(|c| c.0 == *t), "missing token {t}");
        }
        for (n, d, l) in COLORS {
            assert!(d.starts_with('#') && l.starts_with('#'), "{n}");
        }
        let css = palette_css(true);
        assert!(css.contains("@define-color window_bg_color @paper_0;"));
        assert!(css.contains("--window-bg-color: #0e0e0d;"));
        assert!(!css.contains("#ff00ff"), "unmapped token");
    }
}
