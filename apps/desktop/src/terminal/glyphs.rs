//! Box-drawing, block and Braille characters, drawn as shapes instead of taken from the font.
//! Fonts draw these slightly smaller or larger than a cell and at their own line height, so
//! boxes get gaps between rows and lines that do not meet. Drawn here, each one fills its cell
//! exactly and joins its neighbours.
//!
//! Coordinates are pixels relative to the cell's top left corner.

/// One piece of a character.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    /// A filled rectangle; `alpha` below 1 for the shade characters.
    Rect { x: f32, y: f32, w: f32, h: f32, alpha: f32 },
    /// A quarter circle stroked with `width`, from `from` to `to` around `corner`'s side.
    Arc { from: (f32, f32), to: (f32, f32), radius: f32, width: f32, clockwise: bool },
    /// A straight stroked line, for the diagonals.
    Line { from: (f32, f32), to: (f32, f32), width: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stroke {
    None,
    Light,
    Heavy,
    Double,
}

fn stroke(c: u8) -> Stroke {
    match c {
        b'1' => Stroke::Light,
        b'2' => Stroke::Heavy,
        b'3' => Stroke::Double,
        _ => Stroke::None,
    }
}

/// U+2500 to U+257F: the arms up, right, down, left of each line character ('0' none, '1' light,
/// '2' heavy, '3' double). Dashes, arcs and diagonals are `----` here and handled apart.
const LINES: [&[u8; 4]; 128] = [
    b"0101", b"0202", b"1010", b"2020", b"----", b"----", b"----", b"----", // 2500
    b"----", b"----", b"----", b"----", b"0110", b"0210", b"0120", b"0220", // 2508
    b"0011", b"0012", b"0021", b"0022", b"1100", b"1200", b"2100", b"2200", // 2510
    b"1001", b"1002", b"2001", b"2002", b"1110", b"1210", b"2110", b"1120", // 2518
    b"2120", b"2210", b"1220", b"2220", b"1011", b"1012", b"2011", b"1021", // 2520
    b"2021", b"2012", b"1022", b"2022", b"0111", b"0112", b"0211", b"0212", // 2528
    b"0121", b"0122", b"0221", b"0222", b"1101", b"1102", b"1201", b"1202", // 2530
    b"2101", b"2102", b"2201", b"2202", b"1111", b"1112", b"1211", b"1212", // 2538
    b"2111", b"1121", b"2121", b"2112", b"2211", b"1122", b"1221", b"2212", // 2540
    b"1222", b"2122", b"2221", b"2222", b"----", b"----", b"----", b"----", // 2548
    b"0303", b"3030", b"0310", b"0130", b"0330", b"0013", b"0031", b"0033", // 2550
    b"1300", b"3100", b"3300", b"1003", b"3001", b"3003", b"1310", b"3130", // 2558
    b"3330", b"1013", b"3031", b"3033", b"0313", b"0131", b"0333", b"1303", // 2560
    b"3101", b"3303", b"1313", b"3131", b"3333", b"----", b"----", b"----", // 2568
    b"----", b"----", b"----", b"----", b"0001", b"1000", b"0100", b"0010", // 2570
    b"0002", b"2000", b"0200", b"0020", b"0201", b"1020", b"0102", b"2010", // 2578
];

/// Whether `c` is drawn here rather than by the font.
pub fn is_drawn(c: char) -> bool {
    matches!(c as u32, 0x2500..=0x259F | 0x2800..=0x28FF)
}

/// The shapes for `c` in a cell of `w` × `h` pixels, with light lines `thin` pixels wide.
pub fn shapes(c: char, w: f32, h: f32, thin: f32) -> Option<Vec<Shape>> {
    let code = c as u32;
    match code {
        0x2500..=0x257F => Some(line_shapes(code, w, h, thin)),
        0x2580..=0x259F => Some(block_shapes(code, w, h)),
        0x2800..=0x28FF => Some(braille_shapes((code - 0x2800) as u8, w, h)),
        _ => None,
    }
}

/// Where a line of `width` sits so that it is centred in `extent` on whole pixels.
fn centre(extent: f32, width: f32) -> f32 {
    ((extent - width) / 2.).round()
}

fn line_shapes(code: u32, w: f32, h: f32, thin: f32) -> Vec<Shape> {
    let heavy = (thin * 2.).max(thin + 1.);
    let width = |s: Stroke| match s {
        Stroke::None => 0.,
        Stroke::Light | Stroke::Double => thin,
        Stroke::Heavy => heavy,
    };
    let rect = |x: f32, y: f32, rw: f32, rh: f32| Shape::Rect { x, y, w: rw, h: rh, alpha: 1. };

    match code {
        // Dashed lines: 2, 3 or 4 dashes, horizontal or vertical, light or heavy.
        0x2504..=0x250B | 0x254C..=0x254F => {
            let (dashes, vertical, heavy_line) = match code {
                0x2504 => (3, false, false),
                0x2505 => (3, false, true),
                0x2506 => (3, true, false),
                0x2507 => (3, true, true),
                0x2508 => (4, false, false),
                0x2509 => (4, false, true),
                0x250A => (4, true, false),
                0x250B => (4, true, true),
                0x254C => (2, false, false),
                0x254D => (2, false, true),
                0x254E => (2, true, false),
                _ => (2, true, true),
            };
            let t = if heavy_line { heavy } else { thin };
            let length = if vertical { h } else { w };
            let step = length / dashes as f32;
            let dash = (step * 0.6).max(1.);
            (0..dashes)
                .map(|i| {
                    let start = (i as f32 * step + (step - dash) / 2.).round();
                    if vertical {
                        rect(centre(w, t), start, t, dash.round())
                    } else {
                        rect(start, centre(h, t), dash.round(), t)
                    }
                })
                .collect()
        }
        // Rounded corners: a straight bit from each edge, joined by a quarter circle.
        0x256D..=0x2570 => {
            let cx = centre(w, thin) + thin / 2.;
            let cy = centre(h, thin) + thin / 2.;
            let r = (w.min(h) / 2.).floor().max(1.);
            // (vertical edge y, horizontal edge x, clockwise) for ╭ ╮ ╯ ╰
            let (down, right) = match code {
                0x256D => (true, true),
                0x256E => (true, false),
                0x256F => (false, false),
                _ => (false, true),
            };
            let vy = if down { cy + r } else { cy - r };
            let hx = if right { cx + r } else { cx - r };
            let mut out = Vec::new();
            // From the top or bottom edge to where the arc starts.
            let (y0, y1) = if down { (vy, h) } else { (0., vy) };
            out.push(rect(cx - thin / 2., y0, thin, y1 - y0));
            let (x0, x1) = if right { (hx, w) } else { (0., hx) };
            out.push(rect(x0, cy - thin / 2., x1 - x0, thin));
            out.push(Shape::Arc { from: (cx, vy), to: (hx, cy), radius: r, width: thin, clockwise: down != right });
            out
        }
        0x2571..=0x2573 => {
            let mut out = Vec::new();
            if code != 0x2572 {
                out.push(Shape::Line { from: (w, 0.), to: (0., h), width: thin });
            }
            if code != 0x2571 {
                out.push(Shape::Line { from: (0., 0.), to: (w, h), width: thin });
            }
            out
        }
        _ => {
            let arms = LINES[(code - 0x2500) as usize];
            let [up, right, down, left] = arms.map(stroke);
            let mut out = Vec::new();
            // How far an arm reaches past the centre: half the widest crossing line, so joints
            // are filled and corners closed.
            let vertical_reach = width(up).max(width(down)) / 2.;
            let horizontal_reach = width(left).max(width(right)) / 2.;
            let gap = thin.max(1.) + 1.; // between the two lines of a double stroke
            let mid_x = w / 2.;
            let mid_y = h / 2.;
            let horizontal = |s: Stroke, towards_right: bool, out: &mut Vec<Shape>| {
                if s == Stroke::None {
                    return;
                }
                let t = width(s);
                let reach = if s == Stroke::Double { gap } else { vertical_reach };
                let (x0, x1) = if towards_right { ((mid_x - reach).floor(), w) } else { (0., (mid_x + reach).ceil()) };
                let offsets: &[f32] = if s == Stroke::Double { &[-gap, gap] } else { &[0.] };
                for o in offsets {
                    out.push(rect(x0, centre(h, t) + o, x1 - x0, t));
                }
            };
            horizontal(right, true, &mut out);
            horizontal(left, false, &mut out);
            let vertical = |s: Stroke, towards_bottom: bool, out: &mut Vec<Shape>| {
                if s == Stroke::None {
                    return;
                }
                let t = width(s);
                let reach = if s == Stroke::Double { gap } else { horizontal_reach };
                let (y0, y1) = if towards_bottom { ((mid_y - reach).floor(), h) } else { (0., (mid_y + reach).ceil()) };
                let offsets: &[f32] = if s == Stroke::Double { &[-gap, gap] } else { &[0.] };
                for o in offsets {
                    out.push(rect(centre(w, t) + o, y0, t, y1 - y0));
                }
            };
            vertical(down, true, &mut out);
            vertical(up, false, &mut out);
            out
        }
    }
}

fn block_shapes(code: u32, w: f32, h: f32) -> Vec<Shape> {
    // Fractions of the cell, snapped to whole pixels so neighbours meet.
    let rect = |x0: f32, y0: f32, x1: f32, y1: f32, alpha: f32| {
        let (x0, x1) = ((x0 * w).round(), (x1 * w).round());
        let (y0, y1) = ((y0 * h).round(), (y1 * h).round());
        Shape::Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0, alpha }
    };
    let eighth = |n: u32| n as f32 / 8.;
    let (ul, ur, ll, lr) = (
        rect(0., 0., 0.5, 0.5, 1.),
        rect(0.5, 0., 1., 0.5, 1.),
        rect(0., 0.5, 0.5, 1., 1.),
        rect(0.5, 0.5, 1., 1., 1.),
    );
    match code {
        0x2580 => vec![rect(0., 0., 1., 0.5, 1.)],
        // ▁ to █: lower eighths.
        0x2581..=0x2588 => vec![rect(0., 1. - eighth(code - 0x2580), 1., 1., 1.)],
        // ▉ to ▏: left eighths, from seven down to one.
        0x2589..=0x258F => vec![rect(0., 0., eighth(8 - (code - 0x2588)), 1., 1.)],
        0x2590 => vec![rect(0.5, 0., 1., 1., 1.)],
        0x2591 => vec![rect(0., 0., 1., 1., 0.25)],
        0x2592 => vec![rect(0., 0., 1., 1., 0.5)],
        0x2593 => vec![rect(0., 0., 1., 1., 0.75)],
        0x2594 => vec![rect(0., 0., 1., eighth(1), 1.)],
        0x2595 => vec![rect(1. - eighth(1), 0., 1., 1., 1.)],
        0x2596 => vec![ll],
        0x2597 => vec![lr],
        0x2598 => vec![ul],
        0x2599 => vec![ul, ll, lr],
        0x259A => vec![ul, lr],
        0x259B => vec![ul, ur, ll],
        0x259C => vec![ul, ur, lr],
        0x259D => vec![ur],
        0x259E => vec![ur, ll],
        _ => vec![ur, ll, lr],
    }
}

/// Dots in a 2 × 4 grid. Bit 0–2 are the left column top down, 3–5 the right column, 6 and 7
/// the bottom row left and right.
fn braille_shapes(bits: u8, w: f32, h: f32) -> Vec<Shape> {
    const DOTS: [(u8, u8); 8] = [(0, 0), (0, 1), (0, 2), (1, 0), (1, 1), (1, 2), (0, 3), (1, 3)];
    let size = (w / 4.).min(h / 8.).round().max(1.);
    let col_x = |c: u8| ((c as f32 * 2. + 1.) * w / 4. - size / 2.).round();
    let row_y = |r: u8| ((r as f32 * 2. + 1.) * h / 8. - size / 2.).round();
    DOTS.iter()
        .enumerate()
        .filter(|(i, _)| bits & (1 << i) != 0)
        .map(|(_, &(c, r))| Shape::Rect { x: col_x(c), y: row_y(r), w: size, h: size, alpha: 1. })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: f32 = 8.;
    const H: f32 = 18.;

    fn rects(c: char) -> Vec<(f32, f32, f32, f32)> {
        shapes(c, W, H, 1.)
            .unwrap()
            .into_iter()
            .filter_map(|s| match s {
                Shape::Rect { x, y, w, h, .. } => Some((x, y, w, h)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_table_covers_every_line_character() {
        assert_eq!(LINES.len(), 0x80);
        for code in 0x2500..=0x257F {
            let c = char::from_u32(code).unwrap();
            assert!(is_drawn(c));
            assert!(!shapes(c, W, H, 1.).unwrap().is_empty(), "{c} (U+{code:04X}) draws nothing");
        }
    }

    #[test]
    fn horizontal_and_vertical_lines_span_the_whole_cell() {
        // ─ meets its neighbours left and right, │ above and below: no gap between rows.
        let horizontal = rects('─');
        assert_eq!(horizontal.iter().map(|r| r.0).fold(f32::MAX, f32::min), 0.);
        assert_eq!(horizontal.iter().map(|r| r.0 + r.2).fold(0., f32::max), W);
        let vertical = rects('│');
        assert_eq!(vertical.iter().map(|r| r.1).fold(f32::MAX, f32::min), 0.);
        assert_eq!(vertical.iter().map(|r| r.1 + r.3).fold(0., f32::max), H);
    }

    #[test]
    fn a_corner_joins_its_two_arms() {
        // ┌: one arm to the right edge, one to the bottom, overlapping at the centre.
        let r = rects('┌');
        assert_eq!(r.len(), 2);
        let (h, v) = (r[0], r[1]);
        assert_eq!(h.0 + h.2, W);
        assert_eq!(v.1 + v.3, H);
        assert!(h.0 <= v.0 && v.1 <= h.1, "arms {h:?} and {v:?} do not meet");
    }

    #[test]
    fn rounded_corners_have_an_arc() {
        for c in ['╭', '╮', '╯', '╰'] {
            let s = shapes(c, W, H, 1.).unwrap();
            assert!(s.iter().any(|s| matches!(s, Shape::Arc { .. })), "{c}");
        }
    }

    #[test]
    fn blocks_fill_their_part_of_the_cell() {
        assert_eq!(rects('█'), vec![(0., 0., W, H)]);
        assert_eq!(rects('▀'), vec![(0., 0., W, H / 2.)]);
        assert_eq!(rects('▌'), vec![(0., 0., W / 2., H)]);
        assert_eq!(rects('▐'), vec![(W / 2., 0., W / 2., H)]);
        assert_eq!(rects('▁'), vec![(0., 16., W, 2.)]);
        assert_eq!(rects('▙').len(), 3);
        match shapes('░', W, H, 1.).unwrap()[0] {
            Shape::Rect { alpha, .. } => assert_eq!(alpha, 0.25),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn braille_draws_one_dot_per_bit() {
        assert!(shapes('\u{2800}', W, H, 1.).unwrap().is_empty());
        assert_eq!(shapes('\u{28FF}', W, H, 1.).unwrap().len(), 8);
        assert_eq!(shapes('\u{2801}', W, H, 1.).unwrap().len(), 1);
    }

    #[test]
    fn ordinary_characters_are_left_to_the_font() {
        assert!(!is_drawn('a'));
        assert!(shapes('a', W, H, 1.).is_none());
    }
}
