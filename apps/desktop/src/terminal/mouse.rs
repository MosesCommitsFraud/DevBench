//! Mouse reports for programs that ask for them (full-screen programs such as editors and
//! pagers): presses, releases, wheel turns and, when asked, movement, as xterm encodes them.
//! Holding Shift bypasses reporting, so text can still be selected.

use alacritty_terminal::term::TermMode;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
    /// Movement with no button held.
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Press,
    Release,
    Move,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub alt: bool,
    pub control: bool,
}

/// Whether the program wants mouse reports at all.
pub fn wanted(mode: TermMode) -> bool {
    mode.intersects(TermMode::MOUSE_MODE)
}

/// The report for a mouse event at the 0-based cell `col`, `row`, or `None` when the program
/// did not ask for this kind of event or the position cannot be encoded.
pub fn report(button: Button, action: Action, col: usize, row: usize, mods: Mods, mode: TermMode) -> Option<Vec<u8>> {
    if !wanted(mode) {
        return None;
    }
    if action == Action::Move {
        let dragging = button != Button::None;
        let asked = mode.contains(TermMode::MOUSE_MOTION) || (dragging && mode.contains(TermMode::MOUSE_DRAG));
        if !asked {
            return None;
        }
    }
    let mut code: u32 = match button {
        Button::Left => 0,
        Button::Middle => 1,
        Button::Right => 2,
        Button::None => 3,
        Button::WheelUp => 64,
        Button::WheelDown => 65,
    };
    if action == Action::Move {
        code += 32;
    }
    code += 4 * mods.shift as u32 + 8 * mods.alt as u32 + 16 * mods.control as u32;
    let (x, y) = (col + 1, row + 1);
    if mode.contains(TermMode::SGR_MOUSE) {
        let end = if action == Action::Release { 'm' } else { 'M' };
        return Some(format!("\x1b[<{code};{x};{y}{end}").into_bytes());
    }
    // The original encoding: a release does not say which button, and positions are single bytes.
    if action == Action::Release {
        code = 3 + (code & !3);
    }
    if x > 223 || y > 223 {
        return None;
    }
    Some(vec![0x1b, b'[', b'M', 32 + code as u8, 32 + x as u8, 32 + y as u8])
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLICK: TermMode = TermMode::MOUSE_REPORT_CLICK;

    #[test]
    fn nothing_without_a_request() {
        assert_eq!(report(Button::Left, Action::Press, 0, 0, Mods::default(), TermMode::empty()), None);
    }

    #[test]
    fn sgr_reports_press_and_release() {
        let mode = CLICK | TermMode::SGR_MOUSE;
        assert_eq!(report(Button::Left, Action::Press, 4, 9, Mods::default(), mode).unwrap(), b"\x1b[<0;5;10M");
        assert_eq!(report(Button::Left, Action::Release, 4, 9, Mods::default(), mode).unwrap(), b"\x1b[<0;5;10m");
        assert_eq!(report(Button::WheelDown, Action::Press, 0, 0, Mods::default(), mode).unwrap(), b"\x1b[<65;1;1M");
        let ctrl = Mods { control: true, ..Mods::default() };
        assert_eq!(report(Button::Right, Action::Press, 0, 0, ctrl, mode).unwrap(), b"\x1b[<18;1;1M");
    }

    #[test]
    fn the_original_encoding_and_its_limits() {
        assert_eq!(report(Button::Left, Action::Press, 0, 0, Mods::default(), CLICK).unwrap(), b"\x1b[M !!");
        assert_eq!(report(Button::Left, Action::Release, 0, 0, Mods::default(), CLICK).unwrap(), b"\x1b[M#!!");
        assert_eq!(report(Button::Left, Action::Press, 300, 0, Mods::default(), CLICK), None);
    }

    #[test]
    fn movement_only_when_asked() {
        let mode = CLICK | TermMode::SGR_MOUSE;
        assert_eq!(report(Button::Left, Action::Move, 1, 1, Mods::default(), mode), None);
        let drag = mode | TermMode::MOUSE_DRAG;
        assert_eq!(report(Button::Left, Action::Move, 1, 1, Mods::default(), drag).unwrap(), b"\x1b[<32;2;2M");
        assert_eq!(report(Button::None, Action::Move, 1, 1, Mods::default(), drag), None);
        let motion = mode | TermMode::MOUSE_MOTION;
        assert_eq!(report(Button::None, Action::Move, 1, 1, Mods::default(), motion).unwrap(), b"\x1b[<35;2;2M");
    }
}
