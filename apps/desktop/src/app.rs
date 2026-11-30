//! The window: title bar on top, a narrow sidebar with the sessions on the left, the selected
//! session's terminal filling the rest.

use devbench_proto::{SessionId, SessionInfo, Status};
use gpui_kit::component::{ActiveTheme as _, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::assets::LOGO;
use crate::daemon::{Daemon, State};
use crate::terminal::TerminalView;
use crate::theme::{Look, Palette, color, size};

pub struct Workspace {
    daemon: Entity<Daemon>,
    /// The open session's terminal. Switching sessions closes it, which only detaches: the
    /// program keeps running in devbenchd.
    terminal: Option<Entity<TerminalView>>,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(daemon: Entity<Daemon>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&daemon, |_, _, cx| cx.notify()),
            // Follow the system between light and dark.
            cx.observe_window_appearance(window, |_, window, cx| {
                crate::theme::apply(window.appearance(), cx);
                cx.notify();
            }),
        ];
        Workspace { daemon, terminal: None, _subscriptions: subscriptions }
    }

    fn open(&mut self, session: SessionId, window: &mut Window, cx: &mut Context<Self>) {
        if self.terminal.as_ref().is_some_and(|t| t.read(cx).session == session) {
            return;
        }
        let daemon = self.daemon.clone();
        let view = cx.new(|cx| TerminalView::new(session, daemon, cx));
        window.focus(&view.focus_handle(cx), cx);
        self.terminal = Some(view);
        cx.notify();
    }

    fn selected(&self, cx: &App) -> Option<SessionId> {
        self.terminal.as_ref().map(|t| t.read(cx).session)
    }

    fn title_bar(&self, p: &Palette, cx: &App) -> impl IntoElement {
        let title = self.selected(cx).and_then(|id| self.daemon.read(cx).session(id)).map(|s| s.title.clone());
        TitleBar::new().h(size::TITLE_BAR).bg(color(p.background)).border_color(color(p.border)).child(
            h_flex()
                .h_full()
                .gap_2()
                .text_sm()
                .child(svg().path(LOGO).w(px(19.)).h(px(14.)).text_color(color(p.text)))
                .child(div().text_color(color(p.text)).font_weight(FontWeight::MEDIUM).child("DevBench"))
                .children(title.map(|t| {
                    h_flex()
                        .gap_2()
                        .child(div().text_color(color(p.faint)).child("/"))
                        .child(div().text_color(color(p.muted)).max_w(px(480.)).truncate().child(t))
                })),
        )
    }

    fn sidebar(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let daemon = self.daemon.read(cx);
        let selected = self.selected(cx);
        let connected = matches!(daemon.state, State::Connected { .. });
        // Newest first.
        let mut sessions: Vec<SessionInfo> = daemon.sessions.clone();
        sessions.sort_by_key(|s| std::cmp::Reverse(s.id));
        let rows: Vec<AnyElement> =
            sessions.iter().map(|s| self.session_row(s, selected == Some(s.id), p, cx).into_any_element()).collect();
        let empty = rows.is_empty() && connected;

        v_flex()
            .w(size::SIDEBAR)
            .h_full()
            .flex_shrink_0()
            .border_r_1()
            .border_color(color(p.border))
            .child(h_flex().h(size::ROW).px_3().mt_2().text_xs().text_color(color(p.muted)).child("This PC"))
            .child(
                v_flex()
                    .id("sessions")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px_1p5()
                    .gap_px()
                    .children(rows)
                    .when(empty, |d| {
                        d.child(div().px_1p5().py_1().text_xs().text_color(color(p.faint)).child("No sessions yet"))
                    }),
            )
            .child(self.connection(p, cx))
    }

    fn session_row(&self, s: &SessionInfo, selected: bool, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let id = s.id;
        let folder = folder_name(&s.cwd);
        h_flex()
            .id(("session", id))
            .h(size::ROW)
            .px_1p5()
            .gap_2()
            .rounded(size::RADIUS)
            .text_sm()
            .cursor_pointer()
            .when(selected, |d| d.bg(color(p.active)))
            .when(!selected, |d| d.hover(|d| d.bg(color(p.hover))))
            .child(status_dot(s.status, p))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(color(if s.status.is_live() { p.text } else { p.muted }))
                    .child(s.title.clone()),
            )
            .child(div().flex_shrink_0().max_w(px(90.)).truncate().text_xs().text_color(color(p.faint)).child(folder))
            .on_click(cx.listener(move |this, _, window, cx| this.open(id, window, cx)))
    }

    /// The bottom of the sidebar: whether devbenchd answers.
    fn connection(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.daemon.read(cx).state.clone();
        let (dot, text) = match &state {
            State::Connecting => (p.faint, "Connecting to devbenchd".to_string()),
            State::Connected { server } => (p.done, format!("devbenchd {server}")),
            State::Failed(_) => (p.danger, "devbenchd is not reachable".to_string()),
        };
        v_flex()
            .px_3()
            .py_2()
            .gap_1()
            .border_t_1()
            .border_color(color(p.border))
            .text_xs()
            .child(h_flex().gap_2().text_color(color(p.muted)).child(dot_of(dot)).child(text))
            .children(match state {
                State::Failed(message) => Some(
                    v_flex().gap_1().child(div().text_color(color(p.faint)).child(message)).child(
                        div()
                            .id("reconnect")
                            .text_color(color(p.text))
                            .cursor_pointer()
                            .hover(|d| d.underline())
                            .child("Try again")
                            .on_click(cx.listener(|this, _, _, cx| this.daemon.update(cx, |d, cx| d.connect(cx)))),
                    ),
                ),
                _ => None,
            })
    }

    fn main_area(&self, p: &Palette) -> impl IntoElement {
        div().flex_1().min_w_0().h_full().child(match &self.terminal {
            Some(view) => view.clone().into_any_element(),
            None => v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_1()
                .text_sm()
                .child(div().text_color(color(p.muted)).child("No session open"))
                .child(div().text_xs().text_color(color(p.faint)).child("Pick one on the left."))
                .into_any_element(),
        })
    }
}

fn folder_name(cwd: &str) -> String {
    cwd.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or(cwd).to_string()
}

fn dot_of(hex: u32) -> impl IntoElement {
    div().size(size::DOT).flex_shrink_0().rounded_full().bg(color(hex))
}

/// What a session's dot says: working, waiting for you, finished its turn, or ended.
fn status_colour(status: Status, p: &Palette) -> u32 {
    match status {
        Status::Starting | Status::Working => p.working,
        Status::Waiting => p.waiting,
        Status::Done => p.done,
        Status::Running => p.muted,
        Status::Exited { .. } | Status::Resumable => p.ended,
    }
}

fn status_dot(status: Status, p: &Palette) -> impl IntoElement {
    dot_of(status_colour(status, p))
}

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::get(cx).clone();
        let p = &look.palette;
        v_flex()
            .size_full()
            .bg(color(p.background))
            .text_color(color(p.text))
            .font_family(cx.theme().font_family.clone())
            .child(self.title_bar(p, cx))
            .child(h_flex().flex_1().min_h_0().child(self.sidebar(p, cx)).child(self.main_area(p)))
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's glob brings its own `test` macro.
    use super::{folder_name, status_colour};
    use crate::theme::DARK;
    use devbench_proto::Status;

    #[test]
    fn folder_names_on_both_systems() {
        assert_eq!(folder_name("/home/a/project/"), "project");
        assert_eq!(folder_name(r"C:\work\DevBench"), "DevBench");
        assert_eq!(folder_name("relative"), "relative");
    }

    #[test]
    fn only_a_waiting_session_shows_the_waiting_colour() {
        assert_eq!(status_colour(Status::Waiting, &DARK), DARK.waiting);
        for other in
            [Status::Working, Status::Done, Status::Running, Status::Resumable, Status::Exited { code: Some(0) }]
        {
            assert_ne!(status_colour(other, &DARK), DARK.waiting);
        }
    }
}
