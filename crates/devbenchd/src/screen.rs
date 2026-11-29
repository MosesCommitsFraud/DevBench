//! A session's terminal as the daemon keeps it: every byte the program writes goes through a
//! terminal emulator, so a client that connects later gets the screen and its scrollback as
//! they are, not a replay of raw output that may have been cut off.

use std::sync::{Arc, Mutex};

use alacritty_terminal::event::{Event as TermEvent, EventListener};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, NamedColor, Processor};

struct Size {
    cols: usize,
    rows: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

/// Keeps the emulator's answers to the program's queries (cursor position, device attributes).
#[derive(Clone, Default)]
struct Replies(Arc<Mutex<Vec<String>>>);

impl EventListener for Replies {
    fn send_event(&self, event: TermEvent) {
        if let TermEvent::PtyWrite(text) = event {
            self.0.lock().unwrap().push(text);
        }
    }
}

pub struct Screen {
    term: Term<Replies>,
    parser: Processor,
    replies: Replies,
}

impl Screen {
    pub fn new(cols: u16, rows: u16, scrollback: usize) -> Screen {
        let config = Config { scrolling_history: scrollback, ..Config::default() };
        let size = Size { cols: cols.max(1) as usize, rows: rows.max(1) as usize };
        let replies = Replies::default();
        Screen { term: Term::new(config, &size, replies.clone()), parser: Processor::new(), replies }
    }

    /// What the emulator would answer to the queries fed since the last call. The daemon sends
    /// these to the program only while no client is attached (ConPTY, for one, asks for the
    /// cursor position at start and waits for the answer); an attached client's terminal
    /// answers itself, and answering here too would send every answer twice.
    pub fn take_replies(&self) -> Vec<String> {
        std::mem::take(&mut *self.replies.0.lock().unwrap())
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.term, bytes);
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.term.resize(Size { cols: cols.max(1) as usize, rows: rows.max(1) as usize });
    }

    /// Terminal output that draws this screen again, scrollback included, on a terminal that was
    /// just reset to the same size: text with its colours and attributes, the cursor, and the
    /// modes a full-screen program relies on (alternate screen, cursor keys, bracketed paste,
    /// mouse reporting).
    ///
    /// Not carried over: the scrollback of the main screen while the alternate screen is shown,
    /// the scroll region, the saved cursor and the kitty keyboard flags.
    pub fn snapshot(&self) -> Vec<u8> {
        let grid = self.term.grid();
        let mode = *self.term.mode();
        let mut out = String::new();
        if mode.contains(TermMode::ALT_SCREEN) {
            out.push_str("\x1b[?1049h\x1b[H\x1b[2J");
        }
        let cols = grid.columns();
        let (top, bottom) = (grid.topmost_line().0, grid.bottommost_line().0);
        let mut pen = Pen::default();
        for line in top..=bottom {
            let row = &grid[Line(line)];
            let wrapped = row[Column(cols - 1)].flags.contains(Flags::WRAPLINE);
            let end =
                if wrapped { cols } else { (0..cols).rev().find(|&c| !is_blank(&row[Column(c)])).map_or(0, |c| c + 1) };
            for col in 0..end {
                let cell = &row[Column(col)];
                if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    continue;
                }
                pen.write(&mut out, cell);
                out.push(cell.c);
                if let Some(zw) = cell.zerowidth() {
                    out.extend(zw);
                }
            }
            if line != bottom && !wrapped {
                pen.reset(&mut out);
                out.push_str("\r\n");
            }
        }
        let cursor = &grid.cursor;
        out.push_str(&format!("\x1b[{};{}H", cursor.point.line.0 + 1, cursor.point.column.0 + 1));
        pen.write(&mut out, &cursor.template);
        for (flag, on) in [
            (TermMode::APP_CURSOR, "\x1b[?1h"),
            (TermMode::APP_KEYPAD, "\x1b="),
            (TermMode::BRACKETED_PASTE, "\x1b[?2004h"),
            (TermMode::FOCUS_IN_OUT, "\x1b[?1004h"),
            (TermMode::MOUSE_REPORT_CLICK, "\x1b[?1000h"),
            (TermMode::MOUSE_DRAG, "\x1b[?1002h"),
            (TermMode::MOUSE_MOTION, "\x1b[?1003h"),
            (TermMode::SGR_MOUSE, "\x1b[?1006h"),
            (TermMode::ALTERNATE_SCROLL, "\x1b[?1007h"),
        ] {
            if mode.contains(flag) {
                out.push_str(on);
            }
        }
        if !mode.contains(TermMode::LINE_WRAP) {
            out.push_str("\x1b[?7l");
        }
        if !mode.contains(TermMode::SHOW_CURSOR) {
            out.push_str("\x1b[?25l");
        }
        out.into_bytes()
    }
}

fn is_blank(cell: &Cell) -> bool {
    cell.c == ' '
        && cell.fg == Color::Named(NamedColor::Foreground)
        && cell.bg == Color::Named(NamedColor::Background)
        && !cell.flags.intersects(Flags::INVERSE | Flags::ALL_UNDERLINES | Flags::STRIKEOUT)
        && cell.zerowidth().is_none()
}

/// The attributes last written, so each cell only adds an escape sequence when they change.
#[derive(Default, PartialEq)]
struct Pen {
    state: Option<(Color, Color, Flags)>,
}

const STYLE: Flags = Flags::from_bits_truncate(
    Flags::BOLD.bits()
        | Flags::DIM.bits()
        | Flags::ITALIC.bits()
        | Flags::ALL_UNDERLINES.bits()
        | Flags::INVERSE.bits()
        | Flags::HIDDEN.bits()
        | Flags::STRIKEOUT.bits(),
);

impl Pen {
    fn reset(&mut self, out: &mut String) {
        if self.state.is_some_and(|s| s != Self::plain()) {
            out.push_str("\x1b[0m");
        }
        self.state = Some(Self::plain());
    }

    fn plain() -> (Color, Color, Flags) {
        (Color::Named(NamedColor::Foreground), Color::Named(NamedColor::Background), Flags::empty())
    }

    fn write(&mut self, out: &mut String, cell: &Cell) {
        let want = (cell.fg, cell.bg, cell.flags & STYLE);
        if self.state == Some(want) || (self.state.is_none() && want == Self::plain()) {
            self.state = Some(want);
            return;
        }
        self.state = Some(want);
        out.push_str("\x1b[0");
        let f = want.2;
        for (flag, code) in [
            (Flags::BOLD, ";1"),
            (Flags::DIM, ";2"),
            (Flags::ITALIC, ";3"),
            (Flags::INVERSE, ";7"),
            (Flags::HIDDEN, ";8"),
            (Flags::STRIKEOUT, ";9"),
        ] {
            if f.contains(flag) {
                out.push_str(code);
            }
        }
        if f.contains(Flags::DOUBLE_UNDERLINE) {
            out.push_str(";21");
        } else if f.contains(Flags::UNDERCURL) {
            out.push_str(";4:3");
        } else if f.contains(Flags::DOTTED_UNDERLINE) {
            out.push_str(";4:4");
        } else if f.contains(Flags::DASHED_UNDERLINE) {
            out.push_str(";4:5");
        } else if f.contains(Flags::UNDERLINE) {
            out.push_str(";4");
        }
        color(out, want.0, true);
        color(out, want.1, false);
        out.push('m');
    }
}

fn color(out: &mut String, c: Color, fg: bool) {
    let (base, bright, ext) = if fg { (30, 90, 38) } else { (40, 100, 48) };
    match c {
        Color::Named(n) => {
            let i = n as usize;
            let dim = NamedColor::DimBlack as usize;
            match i {
                0..=7 => out.push_str(&format!(";{}", base + i)),
                8..=15 => out.push_str(&format!(";{}", bright + i - 8)),
                _ if (dim..dim + 8).contains(&i) => out.push_str(&format!(";{}", base + i - dim)),
                _ => {} // the terminal's own foreground or background: what the reset already set
            }
        }
        Color::Spec(rgb) => out.push_str(&format!(";{ext};2;{};{};{}", rgb.r, rgb.g, rgb.b)),
        Color::Indexed(i) => out.push_str(&format!(";{ext};5;{i}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Dump = (Vec<Vec<(char, Color, Color, Flags)>>, (i32, usize));

    /// Text, attributes and wrap flag of every line, scrollback included, plus the cursor.
    fn dump(s: &Screen) -> Dump {
        let g = s.term.grid();
        let lines = (g.topmost_line().0..=g.bottommost_line().0)
            .map(|l| {
                let row = &g[Line(l)];
                (0..g.columns())
                    .map(|c| {
                        let cell = &row[Column(c)];
                        (cell.c, cell.fg, cell.bg, cell.flags & (STYLE | Flags::WRAPLINE | Flags::WIDE_CHAR))
                    })
                    .collect()
            })
            .collect();
        (lines, (g.cursor.point.line.0, g.cursor.point.column.0))
    }

    fn roundtrip(input: &[u8], cols: u16, rows: u16) -> Screen {
        let mut a = Screen::new(cols, rows, 1000);
        a.feed(input);
        let mut b = Screen::new(cols, rows, 1000);
        b.feed(&a.snapshot());
        assert_eq!(dump(&b), dump(&a), "snapshot of {:?}", String::from_utf8_lossy(input));
        assert_eq!(b.term.mode(), a.term.mode());
        b
    }

    #[test]
    fn plain_text_and_cursor() {
        roundtrip(b"hello\r\nworld", 20, 5);
    }

    #[test]
    fn scrollback_survives() {
        let input: String = (1..=50).map(|i| format!("line {i}\r\n")).collect();
        let b = roundtrip(input.as_bytes(), 20, 5);
        assert!(b.term.grid().history_size() >= 45);
    }

    #[test]
    fn colours_and_attributes() {
        roundtrip(
            b"\x1b[1;31mbold red\x1b[0m \x1b[3;4;38;5;208mitalic orange\x1b[0m\r\n\x1b[7;48;2;10;20;30m inverse rgb \x1b[0m\x1b[2;9mdim strike",
            40,
            4,
        );
    }

    #[test]
    fn coloured_background_to_the_end_of_a_line() {
        roundtrip(b"\x1b[44mblue            \x1b[0m\r\nnext", 20, 3);
    }

    #[test]
    fn soft_wrapped_lines_stay_wrapped() {
        roundtrip(b"0123456789abcdefghij", 8, 4);
    }

    #[test]
    fn wide_characters() {
        roundtrip("日本語 ok\r\n✓ done".as_bytes(), 12, 3);
    }

    #[test]
    fn full_screen_program_modes() {
        let b = roundtrip(b"\x1b[?1049h\x1b[?2004h\x1b[?1h\x1b[?25l\x1b[?1000h\x1b[?1006h\x1b[5;3Hmenu", 30, 8);
        assert!(b.term.mode().contains(TermMode::ALT_SCREEN | TermMode::BRACKETED_PASTE | TermMode::SGR_MOUSE));
        assert!(!b.term.mode().contains(TermMode::SHOW_CURSOR));
    }

    #[test]
    fn the_pen_continues_after_the_snapshot() {
        // A program that set a colour and keeps writing must keep that colour after re-attach.
        let mut a = Screen::new(20, 3, 100);
        a.feed(b"\x1b[32mgreen ");
        let mut b = Screen::new(20, 3, 100);
        b.feed(&a.snapshot());
        a.feed(b"more");
        b.feed(b"more");
        assert_eq!(dump(&b), dump(&a));
    }
}
