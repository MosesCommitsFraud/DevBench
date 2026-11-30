//! Every server and VM gets a colour and a monogram, so it is recognisable at a glance on the
//! Servers page and in the file browser. The colour can be chosen in its settings; left empty, it
//! follows from the name. Same colours and rules as before, so a server keeps its look.

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::{Palette, color};

pub struct Hue {
    /// Stored in the config.
    pub key: &'static str,
    pub light: u32,
    pub dark: u32,
}

pub const HUES: [Hue; 10] = [
    Hue { key: "blue", light: 0x2457e6, dark: 0x5b86f5 },
    Hue { key: "teal", light: 0x0f9d8a, dark: 0x2dd4bf },
    Hue { key: "violet", light: 0x7c4ddb, dark: 0xa78bfa },
    Hue { key: "pink", light: 0xd6457f, dark: 0xf472b6 },
    Hue { key: "orange", light: 0xe0701a, dark: 0xfb923c },
    Hue { key: "amber", light: 0xc48a06, dark: 0xfbbf24 },
    Hue { key: "green", light: 0x2f9e44, dark: 0x4ade80 },
    Hue { key: "sky", light: 0x0b84c6, dark: 0x38bdf8 },
    Hue { key: "red", light: 0xd6453d, dark: 0xf87171 },
    Hue { key: "slate", light: 0x5b6478, dark: 0x94a3b8 },
];

/// The chosen colour, else one that follows from the name.
pub fn hue(name: &str, chosen: &str) -> &'static Hue {
    if let Some(h) = HUES.iter().find(|h| h.key == chosen) {
        return h;
    }
    let seed = name.trim().to_lowercase();
    let seed = if seed.is_empty() { "devbench".to_string() } else { seed };
    let i = seed.chars().fold(0usize, |i, c| (i * 31 + c as usize) % HUES.len());
    &HUES[i]
}

/// "Windows-Test-VM" → "WT", "Devbench" → "D", "nas" → "N".
pub fn monogram(name: &str) -> String {
    let mut words: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut prev_lower = false;
    for c in name.chars() {
        if !c.is_alphanumeric() {
            if !current.is_empty() {
                words.push(std::mem::take(&mut current));
            }
            prev_lower = false;
            continue;
        }
        if c.is_uppercase() && prev_lower && !current.is_empty() {
            words.push(std::mem::take(&mut current));
        }
        prev_lower = c.is_lowercase();
        current.push(c);
    }
    if !current.is_empty() {
        words.push(current);
    }
    let first = |w: &String| w.chars().next().map(|c| c.to_uppercase().collect::<String>()).unwrap_or_default();
    match words.as_slice() {
        [] => "?".into(),
        [one] => first(one),
        [a, b, ..] => first(a) + &first(b),
    }
}

/// A small square with the monogram in the colour, its fill faint so the page stays calm.
pub fn tile(name: &str, chosen: &str, side: f32, p: &Palette) -> Div {
    let h = hue(name, chosen);
    let c = color(if p.dark { h.dark } else { h.light });
    div()
        .size(px(side))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px((side / 4.0).round()))
        .bg(c.opacity(0.16))
        .text_color(c)
        .text_size(px((side * 0.48).round()))
        .font_weight(FontWeight::SEMIBOLD)
        .child(monogram(name))
}

/// The colours to pick from: "follows the name" first, then each colour.
pub fn picker<T: 'static>(
    id: impl Into<SharedString>,
    chosen: &str,
    name: &str,
    p: &Palette,
    cx: &mut Context<T>,
    set: impl Fn(&mut T, String, &mut Context<T>) + Clone + 'static,
) -> Div {
    let id: SharedString = id.into();
    let auto = hue(name, "");
    let swatch = |key: &str, rgb: u32, i: usize, cx: &mut Context<T>| {
        let (on, key, set) = (chosen == key, key.to_string(), set.clone());
        div()
            .id(SharedString::from(format!("{id}-{i}")))
            .size(px(16.))
            .rounded_full()
            .cursor_pointer()
            .bg(color(rgb))
            .when(on, |d| d.border_2().border_color(color(p.text)))
            .when(key.is_empty(), |d| d.opacity(0.45))
            .on_click(cx.listener(move |this, _, _, cx| {
                set(this, key.clone(), cx);
                cx.notify();
            }))
    };
    let shade = |h: &Hue| if p.dark { h.dark } else { h.light };
    let mut row = div().flex().items_center().gap_1p5().child(swatch("", shade(auto), 0, cx));
    for (i, h) in HUES.iter().enumerate() {
        row = row.child(swatch(h.key, shade(h), i + 1, cx));
    }
    row
}

#[cfg(test)]
mod tests {
    use super::{hue, monogram};

    #[test]
    fn monograms_from_words_and_camel_case() {
        assert_eq!(monogram("Windows-Test-VM"), "WT");
        assert_eq!(monogram("Devbench"), "D");
        assert_eq!(monogram("nas"), "N");
        assert_eq!(monogram("myServer"), "MS");
        assert_eq!(monogram("büro pc"), "BP");
        assert_eq!(monogram("--"), "?");
    }

    #[test]
    fn colours_follow_the_name_unless_chosen() {
        assert_eq!(hue("Devbench", "red").key, "red");
        assert_eq!(hue("Devbench", "").key, hue("devbench ", "nonsense").key);
        // The same rule as before: (i * 31 + code point) % 10 over "nas" → 2, violet.
        assert_eq!(hue("nas", "").key, "violet");
    }
}
