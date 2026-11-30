//! A terminal: the program's output goes through a terminal emulator (`alacritty_terminal`)
//! here, and the app draws its screen. Keys, pasted text and the emulator's answers to the
//! program's queries go back to the program as input.
//!
//! The program is a devbenchd session or a shell on a server (or in a guest) over SSH. Closing
//! a session's view only detaches: the program keeps running in the daemon, and opening it
//! again shows the screen as it is. Closing a server's terminal ends its shell.

mod colors;
mod element;
pub mod glyphs;
mod keys;
mod links;
mod mouse;
mod scrollbar;

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event as TermEvent, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point as GridPoint, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::Processor;
use devbench_core::shell::{ShellInput, ShellOutput};
use devbench_proto::{Frame, Request, SessionId};
use gpui_kit::*;
use tokio::sync::mpsc::UnboundedSender;

use crate::daemon::Daemon;
use crate::machines::Machines;
use element::{Layout, TerminalElement};

/// Lines kept above the screen, as many as the daemon keeps.
const SCROLLBACK: usize = 10_000;

/// How long the scrollbar stays after the last scroll.
const SCROLLBAR_LINGER: Duration = Duration::from_millis(1000);

/// Rows a printed address may wrap over and still be found.
const LINK_ROWS: usize = 20;

/// A link under the pointer while Ctrl is held: where it is, to underline it, and where it goes.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub url: String,
    pub cells: Vec<GridPoint>,
}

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
    /// The program ended (a server's shell); the screen stays.
    Ended(String),
}

/// What a server's terminal runs, and where.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteTarget {
    pub machine: String,
    pub vm: Option<String>,
    /// A setup step instead of the login shell.
    pub step: Option<String>,
}

/// Where the program runs.
enum Source {
    Session { id: SessionId, daemon: Entity<Daemon> },
    Remote { target: RemoteTarget, machines: Entity<Machines>, input: Option<UnboundedSender<ShellInput>> },
}

/// Ids for server terminals' elements, apart from session ids.
static NEXT_REMOTE: AtomicU64 = AtomicU64::new(1);

pub struct TerminalView {
    source: Source,
    /// Tells this terminal's element apart from others.
    element_id: ElementId,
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
    /// The link under the pointer while Ctrl is held.
    link: Option<Link>,
    /// When the view last scrolled, for showing the scrollbar a moment longer.
    last_scroll: Option<Instant>,
    hide_scrollbar: Option<Task<()>>,
    /// The mouse button held while the program gets mouse reports, and the last cell reported.
    pressed: Option<mouse::Button>,
    reported_cell: Option<(usize, usize)>,
}

fn new_term(cols: u16, rows: u16, listener: Listener) -> Term<Listener> {
    let config = Config { scrolling_history: SCROLLBACK, ..Config::default() };
    Term::new(config, &Size { cols: cols.max(1) as usize, rows: rows.max(1) as usize }, listener)
}

impl TerminalView {
    pub fn new(session: SessionId, daemon: Entity<Daemon>, cx: &mut Context<Self>) -> Self {
        let weak = cx.entity().downgrade();
        daemon.update(cx, |d, _| d.register(session, weak));
        cx.on_release(|this: &mut Self, cx| {
            if let Source::Session { id, daemon } = &this.source {
                let session = *id;
                daemon.update(cx, |d, cx| {
                    d.unregister(session);
                    d.request(Request::Detach { session }, cx).detach();
                });
            }
        })
        .detach();
        Self::with_source(Source::Session { id: session, daemon }, ("terminal", session).into(), cx)
    }

    /// A shell (or a setup step) on a server or in a guest; it opens once the view has a size.
    pub fn remote(target: RemoteTarget, machines: Entity<Machines>, cx: &mut Context<Self>) -> Self {
        let id = NEXT_REMOTE.fetch_add(1, Ordering::Relaxed);
        Self::with_source(Source::Remote { target, machines, input: None }, ("remote-terminal", id).into(), cx)
    }

    fn with_source(source: Source, element_id: ElementId, cx: &mut Context<Self>) -> Self {
        let listener = Listener::default();
        TerminalView {
            source,
            element_id,
            term: new_term(80, 24, listener.clone()),
            parser: Processor::new(),
            listener,
            focus: cx.focus_handle(),
            grid: None,
            attach: Attach::NotYet,
            layout: Rc::default(),
            scroll_rest: 0.,
            selecting: false,
            link: None,
            last_scroll: None,
            hide_scrollbar: None,
            pressed: None,
            reported_cell: None,
        }
    }

    /// The devbenchd session shown, if it is one.
    pub fn session(&self) -> Option<SessionId> {
        match &self.source {
            Source::Session { id, .. } => Some(*id),
            Source::Remote { .. } => None,
        }
    }

    /// Whether the program ended (a server's shell).
    pub fn ended(&self) -> bool {
        matches!(self.attach, Attach::Ended(_) | Attach::Failed(_))
    }

    /// Whether the scrollbar shows: while scrolled up, and a moment after each scroll.
    fn scrollbar_visible(&self) -> bool {
        self.term.grid().display_offset() > 0 || self.last_scroll.is_some_and(|t| t.elapsed() < SCROLLBAR_LINGER)
    }

    fn scrolled(&mut self, cx: &mut Context<Self>) {
        self.last_scroll = Some(Instant::now());
        // Replacing the task cancels the previous one.
        self.hide_scrollbar = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SCROLLBAR_LINGER).await;
            this.update(cx, |_, cx| cx.notify()).ok();
        }));
        cx.notify();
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
        match &self.source {
            Source::Session { id, daemon } => daemon.read(cx).input(*id, bytes),
            Source::Remote { input: Some(input), .. } => {
                input.send(ShellInput::Data(bytes.to_vec())).ok();
            }
            Source::Remote { input: None, .. } => {}
        }
    }

    /// What a server's shell wrote.
    fn output(&mut self, bytes: &[u8], cx: &mut Context<Self>) {
        self.parser.advance(&mut self.term, bytes);
        self.after_output(cx);
        cx.notify();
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
            Attach::Attached | Attach::Pending => match &self.source {
                Source::Session { id, daemon } => {
                    let session = *id;
                    daemon.update(cx, |d, cx| d.request(Request::Resize { session, cols, rows }, cx).detach());
                }
                Source::Remote { input, .. } => {
                    if let Some(input) = input {
                        input.send(ShellInput::Resize { cols: cols.into(), rows: rows.into() }).ok();
                    }
                }
            },
            Attach::Failed(_) | Attach::Ended(_) => {}
        }
    }

    fn start_attach(&mut self, cx: &mut Context<Self>) {
        let Some((cols, rows)) = self.grid else { return };
        self.attach = Attach::Pending;
        let (session, daemon) = match &self.source {
            Source::Session { id, daemon } => (*id, daemon.clone()),
            Source::Remote { target, machines, .. } => {
                let task = machines.update(cx, |m, cx| m.open_shell(target, cols, rows, cx));
                self.serve_remote(task, cx);
                return;
            }
        };
        let (resize, attach) = daemon.update(cx, |d, cx| {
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

    /// Waits for the server's shell to open, then passes its output to the screen until it ends.
    fn serve_remote(&mut self, task: Task<anyhow::Result<devbench_core::shell::Shell>>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let mut shell = match task.await {
                Ok(shell) => shell,
                Err(e) => {
                    this.update(cx, |this, cx| {
                        this.attach = Attach::Failed(format!("{e:#}"));
                        cx.notify();
                    })
                    .ok();
                    return;
                }
            };
            let input = shell.input.clone();
            let opened = this.update(cx, |this, cx| {
                if let Source::Remote { input: slot, .. } = &mut this.source {
                    *slot = Some(input);
                }
                this.attach = Attach::Attached;
                // The size may have changed while it opened.
                if let Some((cols, rows)) = this.grid {
                    this.set_grid_now(cols, rows);
                }
                cx.notify();
            });
            if opened.is_err() {
                return;
            }
            while let Some(msg) = shell.output.recv().await {
                let alive = this.update(cx, |this, cx| match msg {
                    ShellOutput::Data(bytes) => this.output(&bytes, cx),
                    ShellOutput::Ended { status, error } => {
                        this.attach = Attach::Ended(match (error, status) {
                            (Some(e), _) => e,
                            (None, Some(0)) | (None, None) => "Ended.".into(),
                            (None, Some(code)) => format!("Ended with exit code {code}."),
                        });
                        if let Source::Remote { input, .. } = &mut this.source {
                            *input = None;
                        }
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// Tells a server's shell the size it has now.
    fn set_grid_now(&self, cols: u16, rows: u16) {
        if let Source::Remote { input: Some(input), .. } = &self.source {
            input.send(ShellInput::Resize { cols: cols.into(), rows: rows.into() }).ok();
        }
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

    /// The row on screen of a grid point.
    fn screen_row(&self, point: GridPoint) -> usize {
        (point.line.0 + self.term.grid().display_offset() as i32).max(0) as usize
    }

    /// Whether mouse events go to the program: it asked for them and Shift is not held.
    fn reporting(&self, modifiers: &Modifiers) -> bool {
        mouse::wanted(*self.term.mode()) && !modifiers.shift
    }

    fn report(
        &mut self,
        button: mouse::Button,
        action: mouse::Action,
        point: GridPoint,
        modifiers: &Modifiers,
        cx: &mut Context<Self>,
    ) {
        let mods = mouse::Mods { shift: modifiers.shift, alt: modifiers.alt, control: modifiers.control };
        let cell = (point.column.0, self.screen_row(point));
        if action == mouse::Action::Move && self.reported_cell == Some(cell) {
            return;
        }
        self.reported_cell = Some(cell);
        if let Some(bytes) = mouse::report(button, action, cell.0, cell.1, mods, *self.term.mode()) {
            self.send(&bytes, cx);
        }
    }

    /// The link at `point`: one the program marked (OSC 8), or an address printed as text,
    /// followed over wrapped rows.
    fn link_at(&self, point: GridPoint) -> Option<Link> {
        let grid = self.term.grid();
        let cols = grid.columns();
        let screen = grid.screen_lines() as i32;
        if let Some(target) = grid[point].hyperlink() {
            let offset = grid.display_offset() as i32;
            let cells = (-offset..screen - offset)
                .flat_map(|line| (0..cols).map(move |col| GridPoint::new(Line(line), Column(col))))
                .filter(|p| grid[*p].hyperlink().as_ref() == Some(&target))
                .collect();
            return Some(Link { url: target.uri().to_string(), cells });
        }
        let wraps = |line: i32| grid[Line(line)][Column(cols - 1)].flags.contains(Flags::WRAPLINE);
        let (top, bottom) = (grid.topmost_line().0, grid.bottommost_line().0);
        let mut first = point.line.0;
        while first > top && point.line.0 - first < LINK_ROWS as i32 && wraps(first - 1) {
            first -= 1;
        }
        let mut last = point.line.0;
        while last < bottom && last - point.line.0 < LINK_ROWS as i32 && wraps(last) {
            last += 1;
        }
        let mut chars = Vec::new();
        let mut points = Vec::new();
        for line in first..=last {
            for col in 0..cols {
                let p = GridPoint::new(Line(line), Column(col));
                let cell = &grid[p];
                if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    continue;
                }
                chars.push(cell.c);
                points.push(p);
            }
        }
        let at = points.iter().position(|p| *p == point)?;
        let (range, url) = links::url_at(&chars, at)?;
        Some(Link { url, cells: points[range].to_vec() })
    }

    /// Underlines the link under the pointer while Ctrl is held.
    fn hover_link(&mut self, position: Point<Pixels>, modifiers: &Modifiers, cx: &mut Context<Self>) {
        let link = if modifiers.control || modifiers.platform {
            self.cell_at(position).and_then(|(point, _)| self.link_at(point))
        } else {
            None
        };
        if link != self.link {
            self.link = link;
            cx.notify();
        }
    }

    fn modifiers_changed(&mut self, event: &ModifiersChangedEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.hover_link(window.mouse_position(), &event.modifiers, cx);
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let Some((point, side)) = self.cell_at(event.position) else { return };
        let link_click = event.modifiers.control || event.modifiers.platform;
        if event.button == MouseButton::Left
            && link_click
            && let Some(link) = self.link_at(point)
        {
            cx.open_url(&link.url);
            return;
        }
        if self.reporting(&event.modifiers) {
            let button = match event.button {
                MouseButton::Left => mouse::Button::Left,
                MouseButton::Middle => mouse::Button::Middle,
                MouseButton::Right => mouse::Button::Right,
                _ => return,
            };
            self.pressed = Some(button);
            self.reported_cell = None;
            self.report(button, mouse::Action::Press, point, &event.modifiers, cx);
            return;
        }
        if event.button != MouseButton::Left {
            return;
        }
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
        self.hover_link(event.position, &event.modifiers, cx);
        if self.reporting(&event.modifiers) && !self.selecting {
            if let Some((point, _)) = self.cell_at(event.position) {
                let button = self.pressed.unwrap_or(mouse::Button::None);
                self.report(button, mouse::Action::Move, point, &event.modifiers, cx);
            }
            return;
        }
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

    fn mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(button) = self.pressed.take() {
            if let Some((point, _)) = self.cell_at(event.position) {
                self.reported_cell = None;
                self.report(button, mouse::Action::Release, point, &event.modifiers, cx);
            }
            return;
        }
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
        if self.reporting(&event.modifiers) {
            // The program scrolls itself: one wheel report per line.
            let Some((point, _)) = self.cell_at(event.position) else { return };
            let button = if lines > 0 { mouse::Button::WheelUp } else { mouse::Button::WheelDown };
            for _ in 0..lines.unsigned_abs() {
                self.reported_cell = None;
                self.report(button, mouse::Action::Press, point, &event.modifiers, cx);
            }
        } else if mode.contains(TermMode::ALT_SCREEN) && mode.contains(TermMode::ALTERNATE_SCROLL) {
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
            self.scrolled(cx);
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
            Attach::Failed(message) => Some((message.clone(), palette.danger)),
            Attach::Ended(message) => Some((message.clone(), palette.muted)),
            Attach::NotYet | Attach::Pending if matches!(self.source, Source::Remote { .. }) => {
                Some(("Connecting…".to_string(), palette.muted))
            }
            _ => None,
        };
        let focused = self.focus.is_focused(window);
        let pointer = if self.link.is_some() { CursorStyle::PointingHand } else { CursorStyle::IBeam };
        div()
            .id(self.element_id.clone())
            .track_focus(&self.focus)
            .key_context("Terminal")
            .relative()
            .size_full()
            .bg(crate::theme::color(palette.terminal.background))
            .cursor(pointer)
            .on_key_down(cx.listener(Self::key_down))
            .on_modifiers_changed(cx.listener(Self::modifiers_changed))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::mouse_up))
            .on_scroll(cx.listener(Self::scroll))
            .child(TerminalElement::new(cx.entity(), self.layout.clone(), self.focus.clone(), focused))
            .children(problem.map(|(message, tone)| {
                div()
                    .absolute()
                    .bottom(crate::theme::size::TERMINAL_PADDING)
                    .left(crate::theme::size::TERMINAL_PADDING)
                    .text_xs()
                    .text_color(crate::theme::color(tone))
                    .child(message)
            }))
    }
}
