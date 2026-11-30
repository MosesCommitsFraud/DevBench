//! What a key press sends to the program, as xterm does it: control characters for Ctrl+letter,
//! escape sequences for arrows, function and navigation keys (with the modifier parameter xterm
//! adds), and the cursor-key form the program switched on.
//!
//! Typed text is not handled here: it arrives through the terminal's text input handler, which
//! also gets dead keys, AltGr and input methods right.

use alacritty_terminal::term::TermMode;
use gpui_kit::Keystroke;

/// xterm's modifier parameter: 1 + Shift 1, Alt 2, Ctrl 4. `None` without modifiers.
fn modifier_param(k: &Keystroke) -> Option<u8> {
    let m = &k.modifiers;
    let n = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.control as u8;
    (n > 1).then_some(n)
}

/// `ESC [ 1 ; m X` with modifiers, else `ESC [ X` (or `ESC O X` in application cursor mode).
fn cursor_key(k: &Keystroke, letter: char, mode: TermMode) -> Vec<u8> {
    match modifier_param(k) {
        Some(m) => format!("\x1b[1;{m}{letter}").into_bytes(),
        None if mode.contains(TermMode::APP_CURSOR) => format!("\x1bO{letter}").into_bytes(),
        None => format!("\x1b[{letter}").into_bytes(),
    }
}

/// `ESC [ n ; m ~` with modifiers, else `ESC [ n ~`.
fn tilde_key(k: &Keystroke, n: u8) -> Vec<u8> {
    match modifier_param(k) {
        Some(m) => format!("\x1b[{n};{m}~").into_bytes(),
        None => format!("\x1b[{n}~").into_bytes(),
    }
}

/// F1–F4 are `ESC O P..S` without modifiers and `ESC [ 1 ; m P..S` with them.
fn ss3_key(k: &Keystroke, letter: char) -> Vec<u8> {
    match modifier_param(k) {
        Some(m) => format!("\x1b[1;{m}{letter}").into_bytes(),
        None => format!("\x1bO{letter}").into_bytes(),
    }
}

/// The bytes for `k`, or `None` when the key is left to text input (plain typing) or sends
/// nothing (a lone modifier, or a shortcut the app handles itself).
pub fn encode(k: &Keystroke, mode: TermMode) -> Option<Vec<u8>> {
    let m = &k.modifiers;
    if m.platform {
        return None;
    }
    let alt_prefix = |mut bytes: Vec<u8>| {
        if m.alt {
            bytes.insert(0, 0x1b);
        }
        bytes
    };
    let bytes = match k.key.as_str() {
        "enter" => alt_prefix(vec![b'\r']),
        "tab" if m.shift => b"\x1b[Z".to_vec(),
        "tab" => alt_prefix(vec![b'\t']),
        "escape" => alt_prefix(vec![0x1b]),
        // Ctrl+Backspace deletes a word in most shells as ^H; plain Backspace is DEL.
        "backspace" if m.control => alt_prefix(vec![0x08]),
        "backspace" => alt_prefix(vec![0x7f]),
        "space" if m.control => alt_prefix(vec![0x00]),
        "up" => cursor_key(k, 'A', mode),
        "down" => cursor_key(k, 'B', mode),
        "right" => cursor_key(k, 'C', mode),
        "left" => cursor_key(k, 'D', mode),
        "home" => cursor_key(k, 'H', mode),
        "end" => cursor_key(k, 'F', mode),
        "insert" => tilde_key(k, 2),
        "delete" => tilde_key(k, 3),
        "pageup" => tilde_key(k, 5),
        "pagedown" => tilde_key(k, 6),
        "f1" => ss3_key(k, 'P'),
        "f2" => ss3_key(k, 'Q'),
        "f3" => ss3_key(k, 'R'),
        "f4" => ss3_key(k, 'S'),
        "f5" => tilde_key(k, 15),
        "f6" => tilde_key(k, 17),
        "f7" => tilde_key(k, 18),
        "f8" => tilde_key(k, 19),
        "f9" => tilde_key(k, 20),
        "f10" => tilde_key(k, 21),
        "f11" => tilde_key(k, 23),
        "f12" => tilde_key(k, 24),
        key if m.control && !m.alt_graph() => {
            // Ctrl+letter and the punctuation xterm maps to control characters.
            let c = key.chars().next().filter(|_| key.chars().count() == 1)?;
            let code = match c.to_ascii_lowercase() {
                c @ 'a'..='z' => c as u8 - b'a' + 1,
                '@' | '2' => 0x00,
                '[' | '3' => 0x1b,
                '\\' | '4' => 0x1c,
                ']' | '5' => 0x1d,
                '^' | '6' => 0x1e,
                '_' | '-' | '7' => 0x1f,
                '/' => 0x1f,
                '8' | '?' => 0x7f,
                _ => return None,
            };
            alt_prefix(vec![code])
        }
        // Alt+key sends ESC and the key; with AltGr, Alt is part of typing the character.
        key if m.alt && !m.alt_graph() => {
            let text = k.key_char.as_deref().filter(|t| !t.is_empty()).unwrap_or(key);
            if text.chars().count() != 1 {
                return None;
            }
            alt_prefix(text.as_bytes().to_vec())
        }
        _ => return None,
    };
    Some(bytes)
}

/// Text from the clipboard as the program expects it: line breaks as carriage returns, and
/// wrapped in bracketed-paste markers when the program asked for them (it then knows the text
/// was pasted, not typed, and does not run it line by line).
pub fn paste(text: &str, mode: TermMode) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    if mode.contains(TermMode::BRACKETED_PASTE) {
        // A pasted end marker would end the paste early and run the rest as typed input.
        let text = text.replace("\x1b[201~", "");
        format!("\x1b[200~{text}\x1b[201~").into_bytes()
    } else {
        text.into_bytes()
    }
}

/// On Windows, AltGr arrives as Ctrl+Alt; treat that pair as typing, not as a shortcut.
trait AltGraph {
    fn alt_graph(&self) -> bool;
}

impl AltGraph for gpui_kit::Modifiers {
    fn alt_graph(&self) -> bool {
        cfg!(windows) && self.control && self.alt
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(s: &'static str) -> Keystroke {
        let mut k = Keystroke::parse(s).unwrap_or_else(|_| panic!("not a key: {s}"));
        if k.key_char.is_none() && k.key.chars().count() == 1 && !k.modifiers.control {
            let c = if k.modifiers.shift { k.key.to_uppercase() } else { k.key.clone() };
            k.key_char = Some(c);
        }
        k
    }

    fn enc(s: &'static str) -> Vec<u8> {
        encode(&key(s), TermMode::empty()).unwrap_or_default()
    }

    #[test]
    fn plain_keys() {
        // Typed text comes through text input, not as a key.
        assert_eq!(encode(&key("a"), TermMode::empty()), None);
        assert_eq!(encode(&key("shift-a"), TermMode::empty()), None);
        assert_eq!(enc("alt-b"), b"\x1bb");
        assert_eq!(enc("enter"), b"\r");
        assert_eq!(enc("backspace"), b"\x7f");
        assert_eq!(enc("escape"), b"\x1b");
        assert_eq!(enc("tab"), b"\t");
        assert_eq!(enc("shift-tab"), b"\x1b[Z");
    }

    #[test]
    fn control_characters() {
        assert_eq!(enc("ctrl-c"), [0x03]);
        assert_eq!(enc("ctrl-d"), [0x04]);
        assert_eq!(enc("ctrl-z"), [0x1a]);
        assert_eq!(enc("ctrl-["), [0x1b]);
        assert_eq!(enc("ctrl-space"), [0x00]);
    }

    #[test]
    fn arrows_follow_the_cursor_mode_and_modifiers() {
        assert_eq!(enc("up"), b"\x1b[A");
        assert_eq!(encode(&key("up"), TermMode::APP_CURSOR).unwrap(), b"\x1bOA");
        assert_eq!(enc("ctrl-left"), b"\x1b[1;5D");
        assert_eq!(enc("shift-right"), b"\x1b[1;2C");
        assert_eq!(enc("home"), b"\x1b[H");
    }

    #[test]
    fn function_and_navigation_keys() {
        assert_eq!(enc("f1"), b"\x1bOP");
        assert_eq!(enc("f5"), b"\x1b[15~");
        assert_eq!(enc("shift-f5"), b"\x1b[15;2~");
        assert_eq!(enc("delete"), b"\x1b[3~");
        assert_eq!(enc("pageup"), b"\x1b[5~");
    }

    #[test]
    fn pasting_brackets_the_text_when_asked() {
        assert_eq!(paste("a\nb", TermMode::empty()), b"a\rb");
        assert_eq!(paste("a\r\nb", TermMode::BRACKETED_PASTE), b"\x1b[200~a\rb\x1b[201~");
        assert_eq!(paste("x\x1b[201~y", TermMode::BRACKETED_PASTE), b"\x1b[200~xy\x1b[201~");
    }
}
