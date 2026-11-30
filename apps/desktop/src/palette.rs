//! The command palette (Ctrl+K, and Ctrl+Shift+K inside a terminal, where Ctrl+K belongs to the
//! program): everything the app can do, found by typing a few letters of it.

use std::rc::Rc;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::{Look, color, size};

actions!(devbench, [OpenPalette]);

/// Ctrl+K everywhere but in a terminal; Ctrl+Shift+K everywhere.
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-k", OpenPalette, Some("!Terminal")),
        KeyBinding::new("ctrl-shift-k", OpenPalette, None),
    ]);
}

/// What a command does when chosen.
type Run = Rc<dyn Fn(&mut Window, &mut App)>;

/// One thing the palette offers.
#[derive(Clone)]
pub struct Command {
    pub label: String,
    /// Where it belongs, shown faint on the right: "Page", "Server", "Session".
    pub group: &'static str,
    pub run: Run,
}

impl Command {
    pub fn new(label: impl Into<String>, group: &'static str, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Command { label: label.into(), group, run: Rc::new(run) }
    }
}

/// How well `label` matches what was typed: every word must be in it; earlier and word-start
/// matches come first. None when it does not match.
pub fn rank(label: &str, query: &str) -> Option<usize> {
    let label = label.to_lowercase();
    let mut score = 0;
    for word in query.to_lowercase().split_whitespace() {
        let at = label.find(word)?;
        let word_start = at == 0 || !label.as_bytes()[at - 1].is_ascii_alphanumeric();
        score += at + if word_start { 0 } else { 50 };
    }
    Some(score)
}

/// The commands for `query`, best first (ties keep their order).
pub fn filter<'a>(commands: &'a [Command], query: &str) -> Vec<&'a Command> {
    let mut found: Vec<(usize, usize, &Command)> =
        commands.iter().enumerate().filter_map(|(i, c)| rank(&c.label, query).map(|r| (r, i, c))).collect();
    found.sort_by_key(|(r, i, _)| (*r, *i));
    found.into_iter().map(|(_, _, c)| c).collect()
}

pub struct Palette {
    commands: Vec<Command>,
    query: Entity<InputState>,
    selected: usize,
    scroll: ScrollHandle,
    _subscription: Subscription,
}

impl Palette {
    pub fn new(commands: Vec<Command>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Type a command, a server or a session"));
        let subscription = cx.subscribe_in(&query, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::Change => {
                this.selected = 0;
                this.scroll.scroll_to_item(0);
                cx.notify();
            }
            InputEvent::PressEnter { .. } => this.run_selected(window, cx),
            _ => {}
        });
        Palette { commands, query, selected: 0, scroll: ScrollHandle::new(), _subscription: subscription }
    }

    fn shown(&self, cx: &App) -> Vec<Command> {
        filter(&self.commands, &self.query.read(cx).value()).into_iter().cloned().collect()
    }

    fn run_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(command) = self.shown(cx).get(self.selected).cloned() else { return };
        window.close_dialog(cx);
        (command.run)(window, cx);
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let count = self.shown(cx).len();
        if count == 0 {
            return;
        }
        match event.keystroke.key.as_str() {
            "down" => self.selected = (self.selected + 1) % count,
            "up" => self.selected = (self.selected + count - 1) % count,
            _ => return,
        }
        self.scroll.scroll_to_item(self.selected);
        cx.stop_propagation();
        cx.notify();
    }
}

impl Render for Palette {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Look::get(cx).palette.clone();
        if !self.query.read(cx).focus_handle(cx).is_focused(window) {
            self.query.update(cx, |q, cx| q.focus(window, cx));
        }
        let shown = self.shown(cx);
        let empty = shown.is_empty();
        v_flex()
            .gap_2()
            .text_sm()
            .capture_key_down(cx.listener(Self::key_down))
            .child(Input::new(&self.query).small())
            .child(
                v_flex()
                    .id("palette-list")
                    .max_h(px(360.))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .when(empty, |d| d.child(div().px_2().py_1().text_color(color(p.faint)).child("Nothing matches.")))
                    .children(shown.into_iter().enumerate().map(|(i, c)| {
                        let on = i == self.selected;
                        h_flex()
                            .id(("command", i))
                            .h(size::ROW)
                            .px_2()
                            .gap_2()
                            .rounded(size::RADIUS)
                            .cursor_pointer()
                            .when(on, |d| d.bg(color(p.active)))
                            .when(!on, |d| d.hover(|d| d.bg(color(p.hover))))
                            .child(div().flex_1().min_w_0().truncate().child(c.label.clone()))
                            .child(div().text_xs().text_color(color(p.faint)).child(c.group))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.selected = i;
                                this.run_selected(window, cx);
                            }))
                    })),
            )
    }
}

pub fn open(commands: Vec<Command>, window: &mut Window, cx: &mut App) {
    let palette = cx.new(|cx| Palette::new(commands, window, cx));
    window.open_dialog(cx, move |dialog, _, _| dialog.w(px(560.)).child(palette.clone()));
}

#[cfg(test)]
mod tests {
    use super::{Command, filter, rank};

    #[test]
    fn every_word_must_match_word_starts_first() {
        assert!(rank("Terminal on Devbench", "term dev").is_some());
        assert!(rank("Terminal on Devbench", "term xyz").is_none());
        assert!(rank("Wake Devbench", "dev") < rank("Undevelop", "dev"));
        assert_eq!(rank("Anything", ""), Some(0));
    }

    #[test]
    fn best_first_ties_in_order() {
        let c = |l: &str| Command::new(l, "Page", |_, _| {});
        let list = [c("Show files"), c("Files of Devbench"), c("Servers")];
        let order: Vec<String> = filter(&list, "files").iter().map(|c| c.label.clone()).collect();
        assert_eq!(order, ["Files of Devbench", "Show files"]);
        assert_eq!(filter(&list, "").len(), 3);
    }
}
