//! Turns the colours a terminal program asks for into the colours drawn: the 16 named ones and
//! foreground and background from the app's palette, the 256-colour cube and grey ramp as
//! xterm defines them, and 24-bit colours as they are. A program can override palette entries
//! (OSC 4, 10, 11); those overrides win.

use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};

use crate::theme::TerminalColors;

/// A colour as 0xRRGGBB.
pub type Hex = u32;

fn hex(rgb: Rgb) -> Hex {
    (rgb.r as u32) << 16 | (rgb.g as u32) << 8 | rgb.b as u32
}

/// Entry `index` of xterm's 256-colour table, for 16 and up.
pub fn indexed(index: u8) -> Hex {
    match index {
        16..=231 => {
            let i = index - 16;
            let level = |v: u8| if v == 0 { 0 } else { 55 + 40 * v as u32 };
            level(i / 36) << 16 | level(i / 6 % 6) << 8 | level(i % 6)
        }
        232..=255 => {
            let v = 8 + 10 * (index - 232) as u32;
            v << 16 | v << 8 | v
        }
        // The first 16 come from the palette; this is only reached when a caller skips it.
        _ => 0,
    }
}

/// Mixes `a` toward `b` by `t` (0 = a, 1 = b).
pub fn mix(a: Hex, b: Hex, t: f32) -> Hex {
    let ch = |s: u32| {
        let (x, y) = (((a >> s) & 0xff) as f32, ((b >> s) & 0xff) as f32);
        ((x + (y - x) * t).round() as u32).min(255) << s
    };
    ch(16) | ch(8) | ch(0)
}

pub struct Resolver<'a> {
    pub palette: &'a TerminalColors,
    pub overrides: &'a Colors,
}

impl Resolver<'_> {
    pub fn named(&self, name: NamedColor) -> Hex {
        if let Some(rgb) = self.overrides[name] {
            return hex(rgb);
        }
        let p = self.palette;
        match name as usize {
            n @ 0..=15 => p.ansi[n],
            _ => match name {
                NamedColor::Foreground | NamedColor::BrightForeground => p.foreground,
                NamedColor::Background => p.background,
                NamedColor::Cursor => p.cursor,
                NamedColor::DimForeground => mix(p.foreground, p.background, 0.35),
                dim => {
                    // DimBlack ..= DimWhite follow Cursor in the enum and map onto the first 8.
                    let base = dim as usize - NamedColor::DimBlack as usize;
                    mix(p.ansi[base.min(7)], p.background, 0.35)
                }
            },
        }
    }

    pub fn resolve(&self, color: Color) -> Hex {
        match color {
            Color::Named(name) => self.named(name),
            Color::Spec(rgb) => hex(rgb),
            Color::Indexed(i) => match self.overrides[i as usize] {
                Some(rgb) => hex(rgb),
                None if i < 16 => self.palette.ansi[i as usize],
                None => indexed(i),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::DARK;

    #[test]
    fn the_cube_and_the_grey_ramp_match_xterm() {
        assert_eq!(indexed(16), 0x000000);
        assert_eq!(indexed(21), 0x0000ff);
        assert_eq!(indexed(196), 0xff0000);
        assert_eq!(indexed(231), 0xffffff);
        assert_eq!(indexed(232), 0x080808);
        assert_eq!(indexed(255), 0xeeeeee);
    }

    #[test]
    fn named_colours_come_from_the_palette_unless_overridden() {
        let mut overrides = Colors::default();
        let r = Resolver { palette: &DARK.terminal, overrides: &overrides };
        assert_eq!(r.resolve(Color::Named(NamedColor::Red)), DARK.terminal.ansi[1]);
        assert_eq!(r.resolve(Color::Indexed(9)), DARK.terminal.ansi[9]);
        assert_eq!(r.resolve(Color::Named(NamedColor::Background)), DARK.terminal.background);
        assert_eq!(r.resolve(Color::Spec(Rgb { r: 1, g: 2, b: 3 })), 0x010203);

        overrides[NamedColor::Background] = Some(Rgb { r: 0x10, g: 0x20, b: 0x30 });
        let r = Resolver { palette: &DARK.terminal, overrides: &overrides };
        assert_eq!(r.resolve(Color::Named(NamedColor::Background)), 0x102030);
    }

    #[test]
    fn dim_colours_lean_toward_the_background() {
        let overrides = Colors::default();
        let r = Resolver { palette: &DARK.terminal, overrides: &overrides };
        let dim = r.named(NamedColor::DimRed);
        assert_ne!(dim, DARK.terminal.ansi[1]);
        assert_eq!(dim, mix(DARK.terminal.ansi[1], DARK.terminal.background, 0.35));
        assert_eq!(mix(0x000000, 0xffffff, 0.5), 0x808080);
    }
}
