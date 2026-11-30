//! A devbenchd session's terminal: the daemon's output goes through a terminal emulator
//! (`alacritty_terminal`) here, and the app draws its screen. Keys, pasted text and the
//! emulator's answers to the program's queries go back to the daemon as input.
//!
//! Closing the view only detaches: the program keeps running in the daemon, and opening it
//! again shows the screen as it is.

mod colors;
mod element;
pub mod glyphs;
mod keys;

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use alacritty_terminal::event::{Event as TermEvent, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point as GridPoint, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::Processor;
use devbench_proto::{Frame, Request, SessionId};
use gpui_kit::*;

use crate::daemon::Daemon;
use element::{Layout, TerminalElement};

/// Lines kept above the screen, as many as the daemon keeps.
const SCROLLBACK: usize = 10_000;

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

/// Collects what the emulator wants to tell the program (answers to cursor position and device
/// attribute queries) and text a program asks to put on the clipboard.
#[derive(Clone, Default)]
pub struct Listener {
    replies: Arc<Mutex<Vec<String>>>,
    clipboard: Arc<Mutex<Option<String>>>,
}

impl EventListener for Listener {
    fn send_event(&self, event: TermEvent) {
        match event {
            TermEvent::PtyWrite(text) => self.replies.lock().unwrap().push(text),
            TermEvent::ClipboardStore(_, text) => *self.clipboard.lock().unwrap() = Some(text),
            _ => {}
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Attach {
    /// Waiting for the first layout, which gives the terminal its size.
    NotYet,
    Pending,
    Attached,
    Failed(String),
}

pub struct TerminalView {
    pub session: SessionId,
    daemon: Entity<Daemon>,
    term: Term<Listener>,
    parser: Processor,
    listener: Listener,
    focus: FocusHandle,
    /// Columns and rows in use, once the first layout gave them.
    grid: Option<(u16, u16)>,
    attach: Attach,
    /// Where the element drew the cells last frame, to map the mouse onto them.
    layout: Rc<Cell<Option<Layout>>>,
    /// Scrolled pixels not yet a whole line.
    scroll_rest: f32,
    selecting: bool,
}

fn new_term(cols: u16, rows: u16, listener: Listener) -> Term<Listener> {
    let config = Config { scrolling_history: SCROLLBACK, ..Config::default() };
    Term::new(config, &Size { cols: cols.max(1) as usize, rows: rows.max(1) as usize }, listener)
}

impl TerminalView {
    pub fn new(session: SessionId, daemon: Entity<Daemon>, cx: &mut Context<Self>) -> Self {
        let listener = Listener::default();
        let weak = cx.entity().downgrade();
        daemon.update(cx, |d, _| d.register(session, weak));
        cx.on_release(|this: &mut Self, cx| {
            let session = this.session;
            this.daemon.update(cx, |d, cx| {
                d.unregister(session);
                d.request(Request::Detach { session }, cx).detach();
            });
        })
        .detach();
        TerminalView {
            session,
            daemon,
            term: new_term(80, 24, listener.clone()),
            parser: Processor::new(),
            listener,
            focus: cx.focus_handle(),
            grid: None,
            attach: Attach::NotYet,
            layout: Rc::default(),
            scroll_rest: 0.,
            selecting: false,
        }
    }

    /// A frame the daemon sent for this session.
    pub fn frame(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        let Ok(frame) = Frame::decode(bytes) else { return };
        match frame {
            Frame::Snapshot { data, .. } => {
                let (cols, rows) = self.grid.unwrap_or((80, 24));
                self.term = new_term(cols, rows, self.listener.clone());
                self.parser = Processor::new();
                self.parser.advance(&mut self.term, data);
            }
            Frame::Output { data, .. } => self.parser.advance(&mut self.term, data),
            Frame::Input { .. } => return,
        }
        self.after_output(cx);
        cx.notify();
    }

    /// Sends the emulator's answers to the program and passes on clipboard requests.
    fn after_output(&mut self, cx: &mut Context<Self>) {
        let replies = std::mem::take(&mut *self.listener.replies.lock().unwrap());
        if self.attach == Attach::Attached {
            for reply in replies {
                self.send(reply.as_bytes(), cx);
            }
        }
        if let Some(text) = self.listener.clipboard.lock().unwrap().take() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn send(&self, bytes: &[u8], cx: &mut Context<Self>) {
        self.daemon.read(cx).input(self.session, bytes);
    }

    /// The daemon's connection was made again: attach anew.
    pub fn reattach(&mut self, cx: &mut Context<Self>) {
        if self.grid.is_some() {
            self.start_attach(cx);
        } else {
            self.attach = Attach::NotYet;
        }
    }

    /// The daemon went away; the screen stays as it was.
    pub fn lost(&mut self, cx: &mut Context<Self>) {
        self.attach = Attach::Failed("devbenchd stopped".into());
        cx.notify();
    }

    /// The element measured how many cells fit.
    fn set_grid(&mut self, cols: u16, rows: u16, cx: &mut Context<Self>) {
        if self.grid == Some((cols, rows)) {
            return;
        }
        self.grid = Some((cols, rows));
        self.term.resize(Size { cols: cols as usize, rows: rows as usize });
        match self.attach {
            Attach::NotYet => self.start_attach(cx),
            Attach::Attached | Attach::Pending => {
                let session = self.session;
                self.daemon.update(cx, |d, cx| d.request(Request::Resize { session, cols, rows }, cx).detach());
            }
            Attach::Failed(_) => {}
        }
    }

    fn start_attach(&mut self, cx: &mut Context<Self>) {
        let Some((cols, rows)) = self.grid else { return };
        self.attach = Attach::Pending;
        let session = self.session;
        let (resize, attach) = self.daemon.update(cx, |d, cx| {
            (d.request(Request::Resize { session, cols, rows }, cx), d.request(Request::Attach { session }, cx))
        });
        cx.spawn(async move |this, cx| {
            let result = async {
                resize.await?;
                attach.await
            }
            .await;
            this.update(cx, |this, cx| {
                this.attach = match result {
                    Ok(_) => Attach::Attached,
                    Err(e) => Attach::Failed(format!("{e:#}")),
                };
                cx.notify();
            })
        })
        .detach();
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &event.keystroke;
        let m = &k.modifiers;
        let has_selection = self.term.selection.as_ref().is_some_and(|s| !s.is_empty());
        // Copy: Ctrl+Shift+C always, Ctrl+C while something is selected (otherwise it is ^C).
        if k.key == "c" && m.control && !m.alt && (m.shift || has_selection) || k.key == "c" && m.platform {
            self.copy(cx);
            cx.stop_propagation();
            return;
        }
        if k.key == "v" && (m.control && !m.alt || m.platform) {
            self.paste(cx);
            cx.stop_propagation();
            return;
        }
        if k.key == "insert" && m.shift {
            self.paste(cx);
            cx.stop_propagation();
            return;
        }
        let mode = *self.term.mode();
        if let Some(bytes) = keys::encode(k, mode) {
            self.term.selection = None;
            self.term.scroll_display(Scroll::Bottom);
            self.send(&bytes, cx);
            cx.stop_propagation();
            cx.notify();
        }
        let _ = window;
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.term.selection_to_string().filter(|t| !t.is_empty()) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        self.term.selection = None;
        cx.notify();
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else { return };
        let bytes = keys::paste(&text, *self.term.mode());
        self.term.scroll_display(Scroll::Bottom);
        self.send(&bytes, cx);
        cx.notify();
    }

    /// The cell under `position`, and which half of it.
    fn cell_at(&self, position: Point<Pixels>) -> Option<(GridPoint, Side)> {
        let layout = self.layout.get()?;
        let x = f32::from(position.x - layout.origin.x).max(0.);
        let y = f32::from(position.y - layout.origin.y).max(0.);
        let cols = self.term.columns();
        let rows = self.term.screen_lines();
        let col_f = x / layout.cell_width;
        let col = (col_f as usize).min(cols.saturating_sub(1));
        let row = ((y / layout.line_height) as usize).min(rows.saturating_sub(1));
        let side = if col_f.fract() < 0.5 { Side::Left } else { Side::Right };
        let line = row as i32 - self.term.grid().display_offset() as i32;
        Some((GridPoint::new(Line(line), Column(col)), side))
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        if event.button != MouseButton::Left {
            return;
        }
        let Some((point, side)) = self.cell_at(event.position) else { return };
        let ty = match event.click_count {
            2 => SelectionType::Semantic,
            3 => SelectionType::Lines,
            _ => SelectionType::Simple,
        };
        self.term.selection = Some(Selection::new(ty, point, side));
        self.selecting = true;
        cx.notify();
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selecting || event.pressed_button != Some(MouseButton::Left) {
            return;
        }
        if let Some((point, side)) = self.cell_at(event.position)
            && let Some(selection) = self.term.selection.as_mut()
        {
            selection.update(point, side);
            cx.notify();
        }
    }

    fn mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.selecting = false;
        if self.term.selection.as_ref().is_some_and(|s| s.is_empty()) {
            self.term.selection = None;
        }
        cx.notify();
    }

    fn scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(layout) = self.layout.get() else { return };
        self.scroll_rest += f32::from(event.delta.pixel_delta(px(layout.line_height)).y);
        let lines = (self.scroll_rest / layout.line_height) as i32;
        if lines == 0 {
            return;
        }
        self.scroll_rest -= lines as f32 * layout.line_height;
        let mode = *self.term.mode();
        if mode.contains(TermMode::ALT_SCREEN) && mode.contains(TermMode::ALTERNATE_SCROLL) {
            // A full-screen program without mouse reporting: the wheel moves its cursor.
            let key: &[u8] = match (lines > 0, mode.contains(TermMode::APP_CURSOR)) {
                (true, true) => b"\x1bOA",
                (true, false) => b"\x1b[A",
                (false, true) => b"\x1bOB",
                (false, false) => b"\x1b[B",
            };
            let bytes = key.repeat(lines.unsigned_abs() as usize);
            self.send(&bytes, cx);
        } else {
            self.term.scroll_display(Scroll::Delta(lines));
            cx.notify();
        }
    }
}

/// Typed text, including what dead keys, AltGr and input methods produce, goes to the program
/// as it is. The terminal has no editable text of its own, so ranges are empty.
impl EntityInputHandler for TerminalView {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: 0..0, reversed: false })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        None
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {}

    fn replace_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        if text.is_empty() {
            return;
        }
        self.term.selection = None;
        self.term.scroll_display(Scroll::Bottom);
        self.send(text.as_bytes(), cx);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        _: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
        // An input method composing: the finished text arrives through `replace_text_in_range`.
    }

    /// Where an input method puts its window: at the cursor.
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = self.layout.get()?;
        let cursor = self.term.grid().cursor.point;
        let row = cursor.line.0 + self.term.grid().display_offset() as i32;
        Some(Bounds::new(
            point(
                layout.origin.x + px(cursor.column.0 as f32 * layout.cell_width),
                layout.origin.y + px(row as f32 * layout.line_height),
            ),
            size(px(layout.cell_width), px(layout.line_height)),
        ))
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

impl Focusable for TerminalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = crate::theme::Look::get(cx);
        let palette = &look.palette;
        let problem = match &self.attach {
            Attach::Failed(message) => Some(message.clone()),
            _ => None,
        };
        let focused = self.focus.is_focused(window);
        div()
            .id(("terminal", self.session))
            .track_focus(&self.focus)
            .key_context("Terminal")
            .relative()
            .size_full()
            .bg(crate::theme::color(palette.terminal.background))
            .cursor(CursorStyle::IBeam)
            .on_key_down(cx.listener(Self::key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_scroll(cx.listener(Self::scroll))
            .child(TerminalElement::new(cx.entity(), self.layout.clone(), self.focus.clone(), focused))
            .children(problem.map(|message| {
                div()
                    .absolute()
                    .bottom(crate::theme::size::TERMINAL_PADDING)
                    .left(crate::theme::size::TERMINAL_PADDING)
                    .text_xs()
                    .text_color(crate::theme::color(palette.danger))
                    .child(message)
            }))
    }
}
