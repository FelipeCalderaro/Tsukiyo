//! Quiet Atelier design system (claude.ai artifact TUXv5d9jQ4Pzro4cutgafG): tokens → GTK/libadwaita CSS, bundled fonts.
//! Two themes from the same materials: Paper (light) and Charcoal (dark), following the system. Warm matte grounds,
//! one quiet Prussian-blue accent, hairline structure, short cross-fades.

use gtk::gdk;
use std::cell::RefCell;

/// Color tokens as (name, Charcoal, Paper), copied from the design system's Color board.
const COLORS: &[(&str, &str, &str)] = &[
    ("qa_raised", "#292826", "#F8F7F3"),
    ("qa_view", "#21201E", "#F3F1EC"),
    ("qa_window", "#1C1B19", "#EBE8E1"),
    ("qa_well", "#2E2C29", "#E2DED5"),
    ("qa_rule", "#363431", "#D4CEC3"),
    ("qa_edge", "#78736A", "#857E71"),
    ("qa_text", "#DAD4C8", "#2B2925"),
    ("qa_text2", "#ABA496", "#5C574E"),
    ("qa_accent", "#93AECB", "#3A5A7A"),
    ("qa_accent_bg", "#3D5875", "#3A5A7A"),
    ("qa_accent_fg", "#E8E3D8", "#F8F7F3"),
    ("qa_accent_soft", "#27313C", "#DCE2E7"),
    ("qa_sage", "#9EB696", "#4A6645"),
    ("qa_sage_bg", "#4C6447", "#4A6645"),
    ("qa_sage_soft", "#263024", "#DFE5D9"),
    ("qa_ochre", "#CFAE69", "#7D5C14"),
    ("qa_ochre_bg", "#735719", "#7D5C14"),
    ("qa_ochre_soft", "#352D1C", "#EFE4C9"),
    ("qa_brick", "#DC9283", "#9A3F33"),
    ("qa_brick_bg", "#7E3A30", "#9A3F33"),
    ("qa_brick_fg", "#F1EBE0", "#F8F7F3"),
    ("qa_brick_soft", "#3A2523", "#F0DCD6"),
    ("qa_shade", "rgba(0,0,0,0.35)", "rgba(43,41,37,0.10)"),
    ("qa_cover_edge", "rgba(255,255,255,0.06)", "rgba(43,41,37,0.08)"),
];

/// libadwaita's named colors mapped onto the tokens (works on libadwaita ≥ 1.5 via @define-color).
const ADW: &[(&str, &str)] = &[
    ("window_bg_color", "qa_window"),
    ("window_fg_color", "qa_text"),
    ("view_bg_color", "qa_view"),
    ("view_fg_color", "qa_text"),
    ("headerbar_bg_color", "qa_window"),
    ("headerbar_fg_color", "qa_text"),
    ("headerbar_backdrop_color", "qa_window"),
    ("headerbar_border_color", "qa_rule"),
    ("headerbar_shade_color", "qa_rule"),
    ("sidebar_bg_color", "qa_window"),
    ("sidebar_fg_color", "qa_text"),
    ("card_bg_color", "qa_raised"),
    ("card_fg_color", "qa_text"),
    ("popover_bg_color", "qa_raised"),
    ("popover_fg_color", "qa_text"),
    ("dialog_bg_color", "qa_raised"),
    ("dialog_fg_color", "qa_text"),
    ("thumbnail_bg_color", "qa_well"),
    ("accent_bg_color", "qa_accent_bg"),
    ("accent_fg_color", "qa_accent_fg"),
    ("accent_color", "qa_accent"),
    ("destructive_bg_color", "qa_brick_bg"),
    ("destructive_fg_color", "qa_brick_fg"),
    ("destructive_color", "qa_brick"),
    ("error_bg_color", "qa_brick_bg"),
    ("error_fg_color", "qa_brick_fg"),
    ("error_color", "qa_brick"),
    ("warning_bg_color", "qa_ochre_bg"),
    ("warning_fg_color", "qa_accent_fg"),
    ("warning_color", "qa_ochre"),
    ("success_bg_color", "qa_sage_bg"),
    ("success_fg_color", "qa_accent_fg"),
    ("success_color", "qa_sage"),
];

const BASE_CSS: &str = include_str!("../resources/style.css");

pub const FONTS: &[(&str, &[u8])] = &[
    ("Geist.ttf", include_bytes!("../resources/fonts/Geist.ttf")),
    ("GeistMono.ttf", include_bytes!("../resources/fonts/GeistMono.ttf")),
    ("Literata.ttf", include_bytes!("../resources/fonts/Literata.ttf")),
    ("Literata-Italic.ttf", include_bytes!("../resources/fonts/Literata-Italic.ttf")),
];

#[link(name = "fontconfig")]
unsafe extern "C" {
    fn FcConfigAppFontAddFile(config: *mut std::ffi::c_void, file: *const std::ffi::c_char) -> std::ffi::c_int;
}

/// Make Geist, Geist Mono and Literata (variable fonts) available to this process only (no network, nothing installed system-wide).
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

fn token(name: &str, dark: bool) -> &'static str {
    COLORS.iter().find(|c| c.0 == name).map(|c| if dark { c.1 } else { c.2 }).unwrap_or("#ff00ff")
}

fn rgb(hex: &str) -> [f64; 3] {
    let h = |i: usize| hex.get(i..i + 2).and_then(|v| u8::from_str_radix(v, 16).ok()).unwrap_or(0) as f64;
    [h(1), h(3), h(5)]
}

fn hex([r, g, b]: [f64; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", r.round() as u8, g.round() as u8, b.round() as u8)
}

/// WCAG contrast ratio of two colours.
fn contrast(a: [f64; 3], b: [f64; 3]) -> f64 {
    let lum = |c: [f64; 3]| {
        let l = c.map(|v| {
            let v = v / 255.0;
            if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        });
        0.2126 * l[0] + 0.7152 * l[1] + 0.0722 * l[2]
    };
    let (x, y) = (lum(a), lum(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// A custom accent made safe for the current theme: (accent as text, accent fill, text on the fill). Any colour can
/// be picked, so the text use is pulled toward the theme's Text until it reads at 4.5:1 on every ground, and the
/// label on a fill is whichever of the light or dark ink reads better on it.
fn custom_accent(c: &str, dark: bool) -> (String, String, String) {
    let base = rgb(c);
    let ink = rgb(token("qa_text", dark));
    let grounds = ["qa_raised", "qa_view", "qa_window", "qa_well", "qa_accent_soft"].map(|g| rgb(token(g, dark)));
    let mut text = base;
    for i in 1..=10 {
        if grounds.iter().all(|g| contrast(text, *g) >= 4.5) {
            break;
        }
        let t = f64::from(i) / 10.0;
        text = [0, 1, 2].map(|k| base[k] + (ink[k] - base[k]) * t);
    }
    let (light, dark_ink) = (rgb("#F8F7F3"), rgb("#2B2925"));
    let (fg, mut fill) = if contrast(base, light) >= contrast(base, dark_ink) { (light, base) } else { (dark_ink, base) };
    // Mid tones read at under 4.5:1 with either ink: deepen the fill under a light label until it does.
    if contrast(fill, fg) < 4.5 {
        for i in 1..=10 {
            fill = base.map(|v| v * (1.0 - f64::from(i) * 0.06));
            if contrast(fill, light) >= 4.5 {
                break;
            }
        }
        return (hex(text), hex(fill), "#F8F7F3".into());
    }
    (hex(text), hex(fill), hex(fg))
}

fn palette_css(dark: bool) -> String {
    let custom = ACCENT.with_borrow(|a| a.as_deref().map(|c| custom_accent(c, dark)));
    let value = |name: &str| match (&custom, name) {
        // Komikku custom theme colour replaces the Prussian accent (fills, links, focus), kept readable.
        (Some((text, ..)), "qa_accent") => text.clone(),
        (Some((_, fill, _)), "qa_accent_bg") => fill.clone(),
        (Some((.., fg)), "qa_accent_fg") => fg.clone(),
        _ => token(name, dark).to_string(),
    };
    let mut css = String::new();
    for (name, ..) in COLORS {
        css.push_str(&format!("@define-color {name} {};\n", value(name)));
    }
    for (adw, token) in ADW {
        css.push_str(&format!("@define-color {adw} @{token};\n"));
    }
    // libadwaita ≥ 1.6 styles through CSS variables; @define-color above covers the 1.5 baseline.
    css.push_str(":root {\n");
    for (adw, token) in ADW {
        css.push_str(&format!("  --{}: {};\n", adw.replace('_', "-"), value(token)));
    }
    css.push_str(&format!("  --shade-color: {};\n  --document-font-family: \"Literata\";\n}}\n", value("qa_shade")));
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
    // Paper by day, Charcoal by night: follow the desktop unless the user picks one.
    sm.set_color_scheme(adw::ColorScheme::Default);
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

/// Custom accent colour ("#rrggbb"), or None for the design system's Prussian blue.
pub fn set_accent(hex: Option<&str>) {
    ACCENT.with_borrow_mut(|a| *a = hex.filter(|h| h.len() == 7 && h.starts_with('#')).map(String::from));
    refresh(&adw::StyleManager::default());
}

/// Theme preference: "dark" (Charcoal), "light" (Paper) or "system".
pub fn set_scheme(pref: &str) {
    adw::StyleManager::default().set_color_scheme(match pref {
        "light" => adw::ColorScheme::ForceLight,
        "dark" => adw::ColorScheme::ForceDark,
        _ => adw::ColorScheme::Default,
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
            assert!(d.starts_with('#') == l.starts_with('#') && (d.starts_with('#') || d.starts_with("rgba(")), "{n}");
        }
        let css = palette_css(true);
        assert!(css.contains("@define-color window_bg_color @qa_window;"));
        assert!(css.contains("--window-bg-color: #1C1B19;"));
        assert!(palette_css(false).contains("--accent-bg-color: #3A5A7A;"));
        assert!(!css.contains("#ff00ff"), "unmapped token");
    }

    /// Any custom accent stays readable in both themes, as text and as a fill with its label.
    #[test]
    fn custom_accent_is_readable() {
        for c in ["#FFEE00", "#FFFFFF", "#000000", "#3A5A7A", "#E01B24", "#33D17A", "#9141AC", "#808080", "#FF7800", "#3584E4"] {
            for dark in [false, true] {
                let (text, fill, fg) = custom_accent(c, dark);
                for g in ["qa_raised", "qa_view", "qa_window", "qa_well"] {
                    assert!(contrast(rgb(&text), rgb(token(g, dark))) >= 4.5, "{c} text on {g} dark={dark}: {text}");
                }
                assert!(contrast(rgb(&fill), rgb(&fg)) >= 4.5, "{c} label {fg} dark={dark}");
            }
        }
        // The design's own Prussian accent is left as picked on Paper.
        assert_eq!(custom_accent("#3A5A7A", false).0, "#3A5A7A");
    }
}
