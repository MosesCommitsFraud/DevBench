//! A server's desktop or a VM's screen over VNC, drawn by the app itself: `devbench-core`'s VNC
//! client keeps the picture, this view draws each new frame as an image and passes the mouse
//! and keyboard on. Typed text arrives through the text input handler (dead keys, AltGr and
//! input methods included); special keys and shortcuts through key presses.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use devbench_core::vncclient::{FrameCopy, Screen, char_keysym, key_keysym};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use tokio::sync::mpsc::UnboundedSender;

use crate::machines::Machines;
use crate::terminal::RemoteTarget;
use crate::theme::{Look, color, size};

/// How often the view looks for a new frame, and asks the server for changes.
const FRAME_EVERY: Duration = Duration::from_millis(16);

/// What the view sends to the VNC server, in order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScreenInput {
    /// The pointer in the screen's own pixels, with these buttons held (1 left, 2 middle,
    /// 4 right, 8 wheel up, 16 wheel down).
    Pointer {
        x: f64,
        y: f64,
        buttons: u8,
    },
    Key {
        sym: u32,
        down: bool,
    },
}

const SHIFT: u32 = 0xffe1;
const CONTROL: u32 = 0xffe3;
const ALT: u32 = 0xffe9;
const SUPER: u32 = 0xffeb;
const DELETE: u32 = 0xffff;
const ENTER: u32 = 0xff0d;
const TAB: u32 = 0xff09;

#[derive(Clone, Debug, PartialEq)]
enum Link {
    Connecting,
    Live,
    Failed(String),
    Ended,
}

/// Where a `w`×`h` picture goes inside `area`: as large as fits, centred, but never more than
/// one picture pixel per device pixel (`scale` device pixels per logical pixel).
pub fn fit(area: Bounds<Pixels>, w: usize, h: usize, scale: f32) -> Bounds<Pixels> {
    if w == 0 || h == 0 {
        return area;
    }
    let (aw, ah) = (f32::from(area.size.width), f32::from(area.size.height));
    let k = (aw / w as f32).min(ah / h as f32).min(1.0 / scale.max(0.1));
    let (dw, dh) = (w as f32 * k, h as f32 * k);
    Bounds::new(point(area.origin.x + px((aw - dw) / 2.0), area.origin.y + px((ah - dh) / 2.0)), size(px(dw), px(dh)))
}

/// The screen pixel under `position`, for a picture drawn at `drawn`.
pub fn to_screen(position: Point<Pixels>, drawn: Bounds<Pixels>, w: usize, h: usize) -> (f64, f64) {
    let (dw, dh) = (f32::from(drawn.size.width).max(1.0), f32::from(drawn.size.height).max(1.0));
    let x = f32::from(position.x - drawn.origin.x) / dw * w as f32;
    let y = f32::from(position.y - drawn.origin.y) / dh * h as f32;
    (x as f64, y as f64)
}

/// The keysym a key press sends, or None when the key is left to text input (plain typing)
/// or is a lone modifier (those go with `modifiers_changed`).
pub fn key_press_sym(k: &Keystroke) -> Option<u32> {
    let m = &k.modifiers;
    if matches!(k.key.as_str(), "shift" | "control" | "alt" | "platform" | "function" | "capslock") {
        return None;
    }
    if k.key.chars().count() > 1 {
        return key_keysym(&k.key);
    }
    // A shortcut (Ctrl+C, Alt+F4's letter, Win+R): the key itself, with the held modifiers.
    // On Windows, AltGr arrives as Ctrl+Alt: that is typing, not a shortcut.
    let alt_graph = cfg!(windows) && m.control && m.alt;
    if (m.control || m.alt || m.platform) && !alt_graph {
        return k.key.chars().next().map(|c| char_keysym(c.to_ascii_lowercase()));
    }
    None
}

pub struct ScreenView {
    target: RemoteTarget,
    machines: Entity<Machines>,
    input: Option<UnboundedSender<ScreenInput>>,
    link: Link,
    image: Option<Arc<RenderImage>>,
    /// The screen's size in its own pixels, and the frame version shown.
    frame: (usize, usize),
    version: u64,
    /// Where the picture was drawn last frame, to map the mouse onto it.
    drawn: Rc<Cell<Option<Bounds<Pixels>>>>,
    buttons: u8,
    scroll_rest: f32,
    /// Modifiers held on the server's side.
    held: Modifiers,
    focus: FocusHandle,
}

impl ScreenView {
    pub fn new(target: RemoteTarget, machines: Entity<Machines>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        // Keys held when the view loses focus would stay down on the server.
        cx.on_blur(&focus, window, |this, _, cx| this.release_all(cx)).detach();
        let mut view = ScreenView {
            target,
            machines,
            input: None,
            link: Link::Connecting,
            image: None,
            frame: (0, 0),
            version: 0,
            drawn: Rc::default(),
            buttons: 0,
            scroll_rest: 0.,
            held: Modifiers::default(),
            focus,
        };
        view.connect(window, cx);
        view
    }

    pub fn ended(&self) -> bool {
        matches!(self.link, Link::Failed(_) | Link::Ended)
    }

    fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.link = Link::Connecting;
        self.input = None;
        let task = self.machines.update(cx, |m, cx| m.open_screen(&self.target, cx));
        cx.spawn_in(window, async move |this, cx| {
            let (screen, input) = match task.await {
                Ok(opened) => opened,
                Err(e) => {
                    this.update(cx, |this, cx| {
                        this.link = Link::Failed(format!("{e:#}"));
                        cx.notify();
                    })
                    .ok();
                    return;
                }
            };
            let ok = this.update(cx, |this, cx| {
                this.input = Some(input);
                this.link = Link::Live;
                cx.notify();
            });
            if ok.is_err() {
                return;
            }
            Self::show_frames(this, screen, cx).await;
        })
        .detach();
    }

    /// Draws each new frame until the connection ends or the view is closed.
    async fn show_frames(this: WeakEntity<Self>, screen: Arc<Screen>, cx: &mut AsyncWindowContext) {
        let mut seen = 0;
        loop {
            cx.background_executor().timer(FRAME_EVERY).await;
            if !screen.is_alive() {
                this.update(cx, |this, cx| {
                    this.link = Link::Ended;
                    this.input = None;
                    cx.notify();
                })
                .ok();
                return;
            }
            let s = screen.clone();
            let frame = cx.background_spawn(async move { s.frame_if_newer(seen).await.map(to_image) }).await;
            let Some((version, w, h, image)) = frame else {
                if this.upgrade().is_none() {
                    return;
                }
                continue;
            };
            seen = version;
            let shown = this.update_in(cx, |this, window, cx| {
                // The old picture's texture is freed, or every frame would stay in the atlas.
                if let Some(old) = this.image.replace(image) {
                    window.drop_image(old).ok();
                }
                this.frame = (w, h);
                this.version = version;
                cx.notify();
            });
            if shown.is_err() {
                return;
            }
        }
    }

    fn send(&self, input: ScreenInput) {
        if let Some(tx) = &self.input {
            tx.send(input).ok();
        }
    }

    fn key(&self, sym: u32, down: bool) {
        self.send(ScreenInput::Key { sym, down });
    }

    fn tap(&self, sym: u32) {
        self.key(sym, true);
        self.key(sym, false);
    }

    /// Lets go of every modifier and button held on the server.
    fn release_all(&mut self, _: &mut Context<Self>) {
        self.sync_modifiers(Modifiers::default());
        if self.buttons != 0 {
            self.buttons = 0;
            self.send(ScreenInput::Pointer { x: -1.0, y: -1.0, buttons: 0 });
        }
    }

    /// Presses and releases modifiers on the server to match `now`.
    fn sync_modifiers(&mut self, now: Modifiers) {
        for (was, is, sym) in [
            (self.held.shift, now.shift, SHIFT),
            (self.held.control, now.control, CONTROL),
            (self.held.alt, now.alt, ALT),
            (self.held.platform, now.platform, SUPER),
        ] {
            if was != is {
                self.key(sym, is);
            }
        }
        self.held = now;
    }

    fn ctrl_alt_del(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        for sym in [CONTROL, ALT, DELETE] {
            self.key(sym, true);
        }
        for sym in [DELETE, ALT, CONTROL] {
            self.key(sym, false);
        }
        window.focus(&self.focus, cx);
    }

    fn pointer_at(&self, position: Point<Pixels>) -> Option<(f64, f64)> {
        let drawn = self.drawn.get()?;
        let (w, h) = self.frame;
        (w > 0).then(|| to_screen(position, drawn, w, h))
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let Some((x, y)) = self.pointer_at(event.position) else { return };
        self.buttons |= button_bit(event.button);
        self.send(ScreenInput::Pointer { x, y, buttons: self.buttons });
    }

    fn mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        let Some((x, y)) = self.pointer_at(event.position) else { return };
        self.buttons &= !button_bit(event.button);
        self.send(ScreenInput::Pointer { x, y, buttons: self.buttons });
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, _: &mut Context<Self>) {
        let Some((x, y)) = self.pointer_at(event.position) else { return };
        self.send(ScreenInput::Pointer { x, y, buttons: self.buttons });
    }

    fn scroll(&mut self, event: &ScrollEvent, _: &mut Window, _: &mut Context<Self>) {
        let Some((x, y)) = self.pointer_at(event.position) else { return };
        const STEP: f32 = 40.;
        self.scroll_rest += f32::from(event.delta.pixel_delta(px(STEP)).y);
        let steps = (self.scroll_rest / STEP) as i32;
        if steps == 0 {
            return;
        }
        self.scroll_rest -= steps as f32 * STEP;
        let wheel = if steps > 0 { 8 } else { 16 };
        for _ in 0..steps.unsigned_abs().min(20) {
            self.send(ScreenInput::Pointer { x, y, buttons: self.buttons | wheel });
            self.send(ScreenInput::Pointer { x, y, buttons: self.buttons });
        }
    }

    fn modifiers_changed(&mut self, event: &ModifiersChangedEvent, _: &mut Window, _: &mut Context<Self>) {
        self.sync_modifiers(event.modifiers);
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.sync_modifiers(event.keystroke.modifiers);
        if let Some(sym) = key_press_sym(&event.keystroke) {
            self.tap(sym);
            cx.stop_propagation();
        }
    }
}

fn button_bit(button: MouseButton) -> u8 {
    match button {
        MouseButton::Left => 1,
        MouseButton::Middle => 2,
        MouseButton::Right => 4,
        _ => 0,
    }
}

/// A frame as GPUI draws it.
fn to_image(f: FrameCopy) -> (u64, usize, usize, Arc<RenderImage>) {
    let buffer =
        image::ImageBuffer::from_raw(f.width as u32, f.height as u32, f.bgra).expect("BGRA of the frame's size");
    let image = RenderImage::new(vec![image::Frame::new(buffer)]);
    (f.version, f.width, f.height, Arc::new(image))
}

/// Typed text goes to the server as key presses, one per character. AltGr arrives as Ctrl+Alt
/// on Windows; the server would read Ctrl+Alt+@, so both are let go around the character.
impl EntityInputHandler for ScreenView {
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

    fn replace_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: &mut Window, _: &mut Context<Self>) {
        let held = self.held;
        let altgr = held.control && held.alt;
        if altgr {
            self.sync_modifiers(Modifiers { control: false, alt: false, ..held });
        }
        for c in text.chars() {
            self.tap(match c {
                '\n' | '\r' => ENTER,
                '\t' => TAB,
                c => char_keysym(c),
            });
        }
        if altgr {
            self.sync_modifiers(held);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        _: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        self.drawn.get()
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

impl Focusable for ScreenView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for ScreenView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Look::get(cx).palette.clone();
        let (w, h) = self.frame;
        let status = match &self.link {
            Link::Connecting => "Connecting…".to_string(),
            Link::Live if w == 0 => "Waiting for the picture…".to_string(),
            Link::Live => format!("{w} × {h}"),
            Link::Failed(e) => e.clone(),
            Link::Ended => "The connection ended.".to_string(),
        };
        let failed = matches!(self.link, Link::Failed(_));
        let live = self.link == Link::Live;
        let (image, drawn, focus, entity) = (self.image.clone(), self.drawn.clone(), self.focus.clone(), cx.entity());
        let scale = window.scale_factor();
        let picture = canvas(
            |bounds, _, _| bounds,
            move |bounds, _, window, cx| {
                window.handle_input(&focus, ElementInputHandler::new(bounds, entity.clone()), cx);
                let Some(image) = image else {
                    drawn.set(None);
                    return;
                };
                let s = image.size(0);
                let rect = fit(bounds, s.width.0 as usize, s.height.0 as usize, scale);
                drawn.set(Some(rect));
                window.paint_image(rect, rect, Corners::default(), image, 0, false).ok();
            },
        )
        .size_full();
        div()
            .id("screen")
            .size_full()
            .flex()
            .flex_col()
            .child(
                h_flex()
                    .flex_shrink_0()
                    .h(size::ROW + px(6.))
                    .px_3()
                    .gap_2()
                    .border_b_1()
                    .border_color(color(p.border))
                    .text_xs()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(color(if failed { p.danger } else { p.faint }))
                            .child(status),
                    )
                    .when(live, |d| {
                        d.child(
                            Button::new("ctrl-alt-del")
                                .xsmall()
                                .ghost()
                                .label("Ctrl+Alt+Del")
                                .on_click(cx.listener(Self::ctrl_alt_del)),
                        )
                    })
                    .when(self.ended(), |d| {
                        d.child(
                            Button::new("reconnect")
                                .xsmall()
                                .label("Connect again")
                                .on_click(cx.listener(|this, _, window, cx| this.connect(window, cx))),
                        )
                    }),
            )
            .child(
                div()
                    .id("screen-picture")
                    .flex_1()
                    .min_h_0()
                    .bg(gpui_kit::black())
                    .track_focus(&self.focus)
                    .key_context("Screen")
                    .cursor(CursorStyle::Arrow)
                    .on_key_down(cx.listener(Self::key_down))
                    .on_modifiers_changed(cx.listener(Self::modifiers_changed))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
                    .on_mouse_down(MouseButton::Middle, cx.listener(Self::mouse_down))
                    .on_mouse_down(MouseButton::Right, cx.listener(Self::mouse_down))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
                    .on_mouse_up(MouseButton::Middle, cx.listener(Self::mouse_up))
                    .on_mouse_up(MouseButton::Right, cx.listener(Self::mouse_up))
                    .on_mouse_move(cx.listener(Self::mouse_move))
                    .on_scroll(cx.listener(Self::scroll))
                    .child(picture),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{fit, key_press_sym, to_screen};
    use gpui_kit::{Bounds, Keystroke, Modifiers, point, px, size};

    #[test]
    fn the_picture_fits_and_stays_sharp() {
        let area = Bounds::new(point(px(0.), px(0.)), size(px(1000.), px(1000.)));
        // Wider than tall: full width, centred vertically.
        let r = fit(area, 2000, 1000, 1.0);
        assert_eq!((f32::from(r.size.width), f32::from(r.size.height)), (1000., 500.));
        assert_eq!(f32::from(r.origin.y), 250.);
        // Small: never larger than one picture pixel per device pixel (here 2 per logical).
        let r = fit(area, 800, 600, 2.0);
        assert_eq!((f32::from(r.size.width), f32::from(r.size.height)), (400., 300.));
        // The mouse maps back onto the screen's pixels.
        assert_eq!(to_screen(point(px(300.), px(350.)), r, 800, 600), (0.0, 0.0));
        assert_eq!(to_screen(point(px(500.), px(500.)), r, 800, 600), (400.0, 300.0));
    }

    #[test]
    fn special_keys_and_shortcuts_go_as_presses_typing_does_not() {
        let k = |s: &'static str| Keystroke::parse(s).unwrap();
        assert_eq!(key_press_sym(&k("enter")), Some(0xff0d));
        assert_eq!(key_press_sym(&k("f5")), Some(0xffc2));
        assert_eq!(key_press_sym(&k("ctrl-c")), Some('c' as u32));
        assert_eq!(key_press_sym(&k("a")), None);
        assert_eq!(key_press_sym(&k("shift-a")), None);
        let mut altgr = k("q");
        altgr.modifiers = Modifiers { control: true, alt: true, ..Default::default() };
        if cfg!(windows) {
            assert_eq!(key_press_sym(&altgr), None);
        }
    }
}
