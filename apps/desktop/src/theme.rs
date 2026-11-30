//! The app's look in one place: colours, spacing, radii and fonts. Views read everything visual
//! from here; no view names a colour of its own.
//!
//! Monochrome and quiet: near-black surfaces in the dark theme, hairlines instead of cards, one
//! typeface for the interface and one for terminals, figures and paths. Colour appears only
//! where it means something: a session's status, errors, and what programs print in a terminal.

use std::borrow::Cow;

use gpui_kit::component::{Theme as KitTheme, ThemeMode};
use gpui_kit::{App, Global, Hsla, Pixels, Rgba, SharedString, Window, WindowAppearance, px, rgb};
use serde::{Deserialize, Serialize};

/// Light, dark, or whatever the system uses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Choice {
    #[default]
    System,
    Light,
    Dark,
}

struct Chosen(Choice);

impl Global for Chosen {}

pub fn dark_for(choice: Choice, appearance: WindowAppearance) -> bool {
    match choice {
        Choice::Light => false,
        Choice::Dark => true,
        Choice::System => matches!(appearance, WindowAppearance::Dark | WindowAppearance::VibrantDark),
    }
}

/// The app's own settings (not the servers'): `<config dir>/app-settings.json`.
fn settings_path() -> Option<std::path::PathBuf> {
    devbench_core::config::config_dir().ok().map(|d| d.join("app-settings.json"))
}

/// The theme in a settings file's text; anything unreadable means "system".
pub fn choice_in(text: &str) -> Choice {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|v| v.get("theme").cloned())
        .and_then(|t| serde_json::from_value(t).ok())
        .unwrap_or_default()
}

/// The settings file's text with the theme set, other entries kept.
pub fn with_choice(text: &str, choice: Choice) -> String {
    let mut v = serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .filter(|v| v.is_object())
        .unwrap_or_else(|| serde_json::json!({}));
    v["theme"] = serde_json::to_value(choice).unwrap_or_default();
    serde_json::to_string_pretty(&v).unwrap_or_default()
}

pub fn choice(cx: &App) -> Choice {
    cx.try_global::<Chosen>().map(|c| c.0).unwrap_or_default()
}

/// Sets and keeps the theme, and redraws the window in it.
pub fn choose(choice: Choice, window: &mut Window, cx: &mut App) {
    if let Some(path) = settings_path() {
        let old = std::fs::read_to_string(&path).unwrap_or_default();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).ok();
        }
        if let Err(e) = std::fs::write(&path, with_choice(&old, choice)) {
            log::warn!("keeping the theme: {e}");
        }
    }
    cx.set_global(Chosen(choice));
    apply(window.appearance(), cx);
    window.refresh();
}

/// The 16 ANSI colours a terminal program can ask for, then foreground, background, cursor and
/// selection.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TerminalColors {
    pub ansi: [u32; 16],
    pub foreground: u32,
    pub background: u32,
    pub cursor: u32,
    /// Drawn over selected cells, with its own transparency.
    pub selection: Rgba,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Palette {
    pub dark: bool,
    /// The window behind everything: title bar, sidebar and terminal sit right on it.
    pub background: u32,
    /// Lists and the sidebar.
    pub panel: u32,
    /// Menus, dialogs and fields, one step forward.
    pub raised: u32,
    pub hover: u32,
    /// The selected row.
    pub active: u32,
    pub border: u32,
    pub border_strong: u32,
    pub text: u32,
    pub muted: u32,
    pub faint: u32,
    pub danger: u32,
    /// Status dots.
    pub working: u32,
    pub waiting: u32,
    pub done: u32,
    pub ended: u32,
    /// The terminal's scrollbar thumb.
    pub scrollbar: u32,
    /// Behind added and removed lines in a diff: the only colour in it.
    pub diff_added: Rgba,
    pub diff_removed: Rgba,
    pub terminal: TerminalColors,
}

pub const DARK: Palette = Palette {
    dark: true,
    background: 0x0a0a0b,
    panel: 0x0e0e10,
    raised: 0x161618,
    hover: 0x161618,
    active: 0x1c1c1f,
    border: 0x1c1c1f,
    border_strong: 0x2a2a2e,
    text: 0xeeeef0,
    muted: 0x8b8b92,
    faint: 0x5c5c63,
    danger: 0xeb5757,
    working: 0x6e9bf5,
    waiting: 0xf2c94c,
    done: 0x4cb782,
    ended: 0x4a4a50,
    scrollbar: 0x3a3a40,
    diff_added: Rgba { r: 0.30, g: 0.72, b: 0.51, a: 0.14 },
    diff_removed: Rgba { r: 0.92, g: 0.34, b: 0.34, a: 0.14 },
    terminal: TerminalColors {
        ansi: [
            0x2a2a2e, 0xeb6f6f, 0x7cc48f, 0xe2c27a, 0x7aa7f0, 0xc49bea, 0x6cc7c7, 0xc9cbd0, // normal
            0x5c5c63, 0xf28b8b, 0x9ad6a8, 0xecd49b, 0x9bbcf5, 0xd5b5f0, 0x8fd9d9, 0xf4f4f6, // bright
        ],
        foreground: 0xdcdce0,
        background: 0x0a0a0b,
        cursor: 0xeeeef0,
        selection: Rgba { r: 1., g: 1., b: 1., a: 0.16 },
    },
};

pub const LIGHT: Palette = Palette {
    dark: false,
    background: 0xfcfcfd,
    panel: 0xf7f7f8,
    raised: 0xffffff,
    hover: 0xf0f0f2,
    active: 0xe9e9ec,
    border: 0xebebee,
    border_strong: 0xdcdce0,
    text: 0x1b1b1f,
    muted: 0x6b6b73,
    faint: 0xa0a0a8,
    danger: 0xd03b3b,
    working: 0x3d6fd9,
    waiting: 0xc78b00,
    done: 0x2f9a62,
    ended: 0xc4c4ca,
    scrollbar: 0xc8c8ce,
    diff_added: Rgba { r: 0.18, g: 0.60, b: 0.38, a: 0.12 },
    diff_removed: Rgba { r: 0.82, g: 0.23, b: 0.23, a: 0.10 },
    terminal: TerminalColors {
        ansi: [
            0x1f2023, 0xc4383f, 0x2f7d4a, 0x8f6a00, 0x2f5fc4, 0x8a45b8, 0x18797f, 0x6b6e76, // normal
            0x8a8d94, 0xd9474f, 0x3a925a, 0xa67c00, 0x3d6fd9, 0x9c56cc, 0x1f8c92, 0x2b2d31, // bright
        ],
        foreground: 0x1f2023,
        background: 0xfcfcfd,
        cursor: 0x1b1b1f,
        selection: Rgba { r: 0.24, g: 0.44, b: 0.85, a: 0.2 },
    },
};

/// Sizes the views share.
pub mod size {
    use super::*;

    pub const TITLE_BAR: Pixels = px(38.);
    pub const SIDEBAR: Pixels = px(248.);
    pub const ROW: Pixels = px(30.);
    pub const RADIUS: Pixels = px(6.);
    pub const RADIUS_LG: Pixels = px(10.);
    pub const DOT: Pixels = px(7.);
    /// Space around a terminal's text.
    pub const TERMINAL_PADDING: Pixels = px(12.);
    pub const TERMINAL_FONT: Pixels = px(13.);
    /// A terminal row is this many times the font size, rounded to whole pixels.
    pub const TERMINAL_LINE: f32 = 1.35;
}

/// Inter for the interface and JetBrains Mono for terminals ship with the app (SIL Open Font
/// License, see assets/fonts), so the app looks the same on every system.
const BUNDLED_FONTS: &[&[u8]] = &[
    include_bytes!("../assets/fonts/Inter-Regular.ttf"),
    include_bytes!("../assets/fonts/Inter-Medium.ttf"),
    include_bytes!("../assets/fonts/Inter-SemiBold.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Bold.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-Italic.ttf"),
    include_bytes!("../assets/fonts/JetBrainsMono-BoldItalic.ttf"),
];

/// Hands the bundled fonts to GPUI. Call once at start, before [`apply`].
pub fn load_fonts(cx: &mut App) {
    let fonts = BUNDLED_FONTS.iter().map(|bytes| Cow::Borrowed(*bytes)).collect();
    if let Err(e) = cx.text_system().add_fonts(fonts) {
        log::warn!("loading the bundled fonts: {e:#}; using the system's");
    }
}

/// The typefaces in use: the bundled ones, or the system's if those could not be loaded.
#[derive(Clone, Debug)]
pub struct Fonts {
    pub ui: SharedString,
    pub mono: SharedString,
}

const UI_FONTS: &[&str] = &["Inter", "Inter Variable", "Segoe UI Variable Text", "Segoe UI", "Cantarell", "Ubuntu"];
const MONO_FONTS: &[&str] =
    &["JetBrains Mono", "Cascadia Mono", "Cascadia Code", "SF Mono", "Menlo", "DejaVu Sans Mono", "Consolas"];

fn first_available(wanted: &[&str], available: &[String], fallback: &str) -> SharedString {
    wanted
        .iter()
        .find(|w| available.iter().any(|a| a.eq_ignore_ascii_case(w)))
        .map_or_else(|| SharedString::from(fallback.to_string()), |w| SharedString::from(w.to_string()))
}

/// The palette and fonts in effect, as a GPUI global.
#[derive(Clone, Debug)]
pub struct Look {
    pub palette: Palette,
    pub fonts: Fonts,
}

impl Global for Look {}

impl Look {
    pub fn get(cx: &App) -> &Look {
        cx.global::<Look>()
    }
}

pub fn color(hex: u32) -> Hsla {
    rgb(hex).into()
}

/// Picks palette and fonts and hands them to gpui-kit's components, so its buttons, fields,
/// menus and scrollbars look like the rest of the app. Call again when the system switches
/// between light and dark.
pub fn apply(appearance: WindowAppearance, cx: &mut App) {
    let choice = match cx.try_global::<Chosen>() {
        Some(c) => c.0,
        None => {
            let c = settings_path()
                .and_then(|p| std::fs::read_to_string(p).ok())
                .map_or_else(Choice::default, |t| choice_in(&t));
            cx.set_global(Chosen(c));
            c
        }
    };
    let dark = dark_for(choice, appearance);
    let palette = if dark { DARK } else { LIGHT };
    let fonts = match cx.try_global::<Look>() {
        Some(look) => look.fonts.clone(),
        None => {
            let available = cx.text_system().all_font_names();
            Fonts {
                ui: first_available(UI_FONTS, &available, ".SystemUIFont"),
                mono: first_available(MONO_FONTS, &available, "monospace"),
            }
        }
    };

    // gpui-kit's own light or dark defaults first, outside `update`: changing the mode inside it
    // would reload the theme and drop the colours set there.
    KitTheme::change(if dark { ThemeMode::Dark } else { ThemeMode::Light }, None, cx);
    let p = &palette;
    KitTheme::update(cx, |t| {
        t.font_family = fonts.ui.clone();
        t.mono_font_family = fonts.mono.clone();
        t.background = color(p.background);
        t.foreground = color(p.text);
        t.muted = color(p.hover);
        t.muted_foreground = color(p.muted);
        t.border = color(p.border_strong);
        t.input = color(p.border_strong);
        t.popover = color(p.raised);
        t.popover_foreground = color(p.text);
        t.accent = color(p.active);
        t.accent_foreground = color(p.text);
        t.secondary = color(p.hover);
        t.secondary_hover = color(p.active);
        t.secondary_active = color(p.active);
        t.secondary_foreground = color(p.text);
        t.list_hover = color(p.hover);
        t.list_active = color(p.active);
        // Monochrome: the strongest button is the text colour on the page.
        t.primary = color(p.text);
        t.primary_hover = color(p.muted);
        t.primary_active = color(p.muted);
        t.primary_foreground = color(p.background);
        t.danger = color(p.danger);
        t.ring = color(p.border_strong);
        t.caret = color(p.text);
        t.selection = Hsla { a: 0.25, ..color(p.muted) };
        t.scrollbar_thumb = color(p.border_strong);
        t.scrollbar_thumb_hover = color(p.faint);
        t.title_bar = color(p.background);
        t.title_bar_border = color(p.border);
        t.sidebar = color(p.background);
        t.sidebar_border = color(p.border);
        t.radius = size::RADIUS;
        t.radius_lg = size::RADIUS_LG;
        t.shadow = false;
    });
    cx.set_global(Look { palette, fonts });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_theme_choice_is_kept_with_the_other_settings() {
        assert_eq!(choice_in(""), Choice::System);
        assert_eq!(choice_in("{\"theme\":\"dark\"}"), Choice::Dark);
        assert_eq!(choice_in("{\"theme\":\"purple\"}"), Choice::System);
        let text = with_choice("{\"other\":1}", Choice::Light);
        assert_eq!(choice_in(&text), Choice::Light);
        assert!(text.contains("\"other\": 1"));
        assert_eq!(choice_in(&with_choice("not json", Choice::Dark)), Choice::Dark);
        assert!(dark_for(Choice::System, WindowAppearance::Dark));
        assert!(!dark_for(Choice::Light, WindowAppearance::Dark));
        assert!(dark_for(Choice::Dark, WindowAppearance::Light));
    }

    #[test]
    fn picks_the_first_installed_font() {
        let installed = vec!["Consolas".to_string(), "cascadia mono".to_string()];
        assert_eq!(first_available(MONO_FONTS, &installed, "monospace").as_ref(), "Cascadia Mono");
        assert_eq!(first_available(&["Nope"], &installed, "monospace").as_ref(), "monospace");
    }

    #[test]
    fn both_palettes_keep_text_readable_on_their_background() {
        for p in [DARK, LIGHT] {
            let contrast = contrast(p.text, p.background);
            assert!(
                contrast > 12.,
                "text contrast {contrast} in the {} palette",
                if p.dark { "dark" } else { "light" }
            );
            assert_eq!(p.terminal.background, p.background, "the terminal sits on the window's background");
        }
    }

    fn contrast(a: u32, b: u32) -> f32 {
        fn lum(c: u32) -> f32 {
            let ch = |s: u32| {
                let v = ((c >> s) & 0xff) as f32 / 255.;
                if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * ch(16) + 0.7152 * ch(8) + 0.0722 * ch(0)
        }
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }
}
