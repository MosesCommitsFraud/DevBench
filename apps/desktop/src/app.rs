//! The window: title bar on top, a narrow sidebar with the sessions on the left, the selected
//! session's terminal filling the rest.
//!
//! A session is started from the sidebar's "+" and handled from its row's menu: rename, end,
//! resume, remove. An ended session keeps its last screen with a bar below it. When a session
//! starts waiting for the user while they look elsewhere, the app says so: in the window, and
//! through the system's notifications while the window is in the background.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use devbench_proto::{Request, SessionId, SessionInfo, Status};
use gpui_kit::base::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, TitleBar, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::assets::LOGO;
use crate::daemon::{Daemon, State};
use crate::new_session::NewSession;
use crate::terminal::TerminalView;
use crate::theme::{Look, Palette, color, size};
use crate::update::{self, Updates};

/// The terminal size a new session starts with when no terminal is open to measure.
const DEFAULT_SIZE: (u16, u16) = (120, 32);

pub struct Workspace {
    daemon: Entity<Daemon>,
    updates: Entity<Updates>,
    selected: Option<SessionId>,
    /// The selected session's terminal, while it runs or after it ended in view. Switching
    /// sessions closes it, which only detaches: the program keeps running in devbenchd.
    terminal: Option<Entity<TerminalView>>,
    /// The folder of the last session started here, offered for the next one.
    last_folder: String,
    /// Each session's status as last seen, to notice when one starts waiting.
    statuses: HashMap<SessionId, Status>,
    /// A session to open as soon as the daemon lists it (`--session <id>`).
    open_when_listed: Option<SessionId>,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(daemon: Entity<Daemon>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let updates = cx.new(Updates::new);
        let subscriptions = vec![
            cx.observe_in(&daemon, window, |this, _, window, cx| this.sessions_changed(window, cx)),
            cx.observe(&updates, |_, _, cx| cx.notify()),
            // Follow the system between light and dark.
            cx.observe_window_appearance(window, |_, window, cx| {
                crate::theme::apply(window.appearance(), cx);
                cx.notify();
            }),
        ];
        // A click on a "waiting" notification brings the window up with that session.
        let handle = window.window_handle();
        let this = cx.entity().downgrade();
        cx.on_system_notification_response(move |response, cx| {
            let Some(id) = response.tag.strip_prefix("session-").and_then(|id| id.parse().ok()) else { return };
            let this = this.clone();
            handle
                .update(cx, |_, window, cx| {
                    window.activate_window();
                    this.update(cx, |w, cx| w.open(id, window, cx)).ok();
                })
                .ok();
        });
        Workspace {
            daemon,
            updates,
            selected: None,
            terminal: None,
            last_folder: String::new(),
            statuses: HashMap::new(),
            open_when_listed: session_from_args(std::env::args()),
            _subscriptions: subscriptions,
        }
    }

    pub fn remember_folder(&mut self, folder: String) {
        self.last_folder = folder;
    }

    fn session(&self, id: SessionId, cx: &App) -> Option<SessionInfo> {
        self.daemon.read(cx).session(id).cloned()
    }

    pub fn open(&mut self, session: SessionId, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = Some(session);
        if let Some(view) = self.terminal.as_ref().filter(|t| t.read(cx).session == session) {
            window.focus(&view.focus_handle(cx), cx);
            return;
        }
        self.terminal = None;
        // A session just created may not be in the list yet; it is running.
        let live = self.session(session, cx).is_none_or(|s| s.status.is_live());
        if live {
            self.show_terminal(session, window, cx);
        }
        cx.notify();
    }

    fn show_terminal(&mut self, session: SessionId, window: &mut Window, cx: &mut Context<Self>) {
        let daemon = self.daemon.clone();
        let view = cx.new(|cx| TerminalView::new(session, daemon, cx));
        window.focus(&view.focus_handle(cx), cx);
        self.terminal = Some(view);
    }

    /// The session list changed: follow the selected session, and tell the user about sessions
    /// that started waiting for them.
    fn sessions_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sessions = self.daemon.read(cx).sessions.clone();
        if let Some(id) = self.open_when_listed
            && sessions.iter().any(|s| s.id == id)
        {
            self.open_when_listed = None;
            self.open(id, window, cx);
        }
        let looking_at = if window.is_window_active() { self.selected } else { None };
        for id in newly_waiting(&self.statuses, &sessions) {
            if Some(id) != looking_at
                && let Some(s) = sessions.iter().find(|s| s.id == id)
            {
                self.tell_waiting(s, window, cx);
            }
        }
        self.statuses = sessions.iter().map(|s| (s.id, s.status)).collect();

        let connected = matches!(self.daemon.read(cx).state, State::Connected { .. });
        if let Some(id) = self.selected {
            match sessions.iter().find(|s| s.id == id) {
                // Removed (while not connected, the list is only out of date).
                None if connected => {
                    self.selected = None;
                    self.terminal = None;
                }
                Some(s) if s.status.is_live() && self.terminal.is_none() => self.show_terminal(id, window, cx),
                _ => {}
            }
        }
        cx.notify();
    }

    fn tell_waiting(&self, s: &SessionInfo, window: &mut Window, cx: &mut Context<Self>) {
        let title = format!("{} is waiting for you", s.title);
        if window.is_window_active() {
            let id = s.id;
            let this = cx.entity().downgrade();
            let note = Notification::new().title(title).message(folder_name(&s.cwd)).icon(IconName::Bell).on_click(
                move |_, window, cx| {
                    this.update(cx, |w, cx| w.open(id, window, cx)).ok();
                },
            );
            window.push_notification(note, cx);
        } else {
            cx.show_system_notification(SystemNotification {
                tag: format!("session-{}", s.id).into(),
                title: title.into(),
                body: folder_name(&s.cwd).into(),
                actions: Vec::new(),
            });
        }
    }

    fn report(&self, result: anyhow::Result<()>, window: &mut Window, cx: &mut App) {
        if let Err(e) = result {
            window.push_notification(Notification::error(format!("{e:#}")), cx);
        }
    }

    /// Runs a request and shows its error, if any.
    fn act(&self, request: Request, window: &mut Window, cx: &mut Context<Self>) {
        let task = self.daemon.read(cx).request(request, cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await.map(|_| ());
            this.update_in(cx, |this, window, cx| this.report(result, window, cx)).ok();
        })
        .detach();
    }

    fn new_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let size = self
            .terminal
            .as_ref()
            .and_then(|t| self.session(t.read(cx).session, cx))
            .map_or(DEFAULT_SIZE, |s| (s.cols, s.rows));
        let (daemon, workspace, folder) = (self.daemon.clone(), cx.entity().downgrade(), self.last_folder.clone());
        let form = cx.new(|cx| NewSession::new(daemon, workspace, folder, size, window, cx));
        let first = Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if first.replace(false) {
                let input = form.read(cx).folder.clone();
                input.update(cx, |input, cx| input.focus(window, cx));
            }
            dialog.title("New session").w(px(520.)).child(form.clone())
        });
    }

    fn rename(&mut self, id: SessionId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(info) = self.session(id, cx) else { return };
        let input = cx.new(|cx| InputState::new(window, cx).default_value(info.title.clone()));
        let error: Rc<Cell<Option<SharedString>>> = Rc::default();
        let submit = {
            let (input, error, daemon) = (input.clone(), error.clone(), self.daemon.clone());
            Rc::new(move |window: &mut Window, cx: &mut App| {
                let title = input.read(cx).value().to_string();
                if let Err(e) = devbench_proto::clean_title(&title) {
                    error.set(Some(e.into()));
                    window.refresh();
                    return;
                }
                let task = daemon.read(cx).request(Request::Rename { session: id, title }, cx);
                let error = error.clone();
                window
                    .spawn(cx, async move |cx| {
                        let result = task.await;
                        cx.update(|window, cx| match result {
                            Ok(_) => window.close_dialog(cx),
                            Err(e) => {
                                error.set(Some(format!("{e:#}").into()));
                                window.refresh();
                            }
                        })
                        .ok();
                    })
                    .detach();
            })
        };
        let enter = submit.clone();
        cx.subscribe_in(&input, window, move |_, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                enter(window, cx);
            }
        })
        .detach();
        let first = Cell::new(true);
        let p = Look::get(cx).palette.clone();
        window.open_dialog(cx, move |dialog, window, cx| {
            if first.replace(false) {
                input.update(cx, |input, cx| input.focus(window, cx));
            }
            let message = error.take();
            error.set(message.clone());
            let submit = submit.clone();
            dialog.title("Rename session").w(px(420.)).child(
                v_flex()
                    .gap_3()
                    .child(Input::new(&input).small())
                    .children(message.map(|m| div().text_xs().text_color(color(p.danger)).child(m)))
                    .child(
                        h_flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new("rename-cancel")
                                    .small()
                                    .ghost()
                                    .label("Cancel")
                                    .on_click(|_, window, cx| window.close_dialog(cx)),
                            )
                            .child(
                                Button::new("rename-ok")
                                    .small()
                                    .primary()
                                    .label("Rename")
                                    .on_click(move |_, window, cx| submit(window, cx)),
                            ),
                    ),
            )
        });
    }

    /// Asks before something that cannot be taken back, then sends `request`.
    fn confirm(
        &mut self,
        title: String,
        text: &'static str,
        ok: &'static str,
        request: Request,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let this = this.clone();
            let request = request.clone();
            alert.title(title.clone()).description(text).confirm().ok_text(ok).on_ok(move |_, window, cx| {
                this.update(cx, |w, cx| w.act(request.clone(), window, cx)).ok();
                true
            })
        });
    }

    fn resume(&mut self, id: SessionId, window: &mut Window, cx: &mut Context<Self>) {
        // The old terminal belongs to the ended program; a new one attaches once it runs.
        if self.terminal.as_ref().is_some_and(|t| t.read(cx).session == id) {
            self.terminal = None;
        }
        self.selected = Some(id);
        self.act(Request::Resume { session: id }, window, cx);
        cx.notify();
    }

    fn title_bar(&self, p: &Palette, cx: &App) -> impl IntoElement {
        let title = self.selected.and_then(|id| self.session(id, cx)).map(|s| s.title);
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
        let connected = matches!(daemon.state, State::Connected { .. });
        // Newest first.
        let mut sessions: Vec<SessionInfo> = daemon.sessions.clone();
        sessions.sort_by_key(|s| std::cmp::Reverse(s.id));
        let rows: Vec<AnyElement> = sessions
            .iter()
            .map(|s| self.session_row(s, self.selected == Some(s.id), p, cx).into_any_element())
            .collect();
        let empty = rows.is_empty() && connected;

        v_flex()
            .w(size::SIDEBAR)
            .h_full()
            .flex_shrink_0()
            .border_r_1()
            .border_color(color(p.border))
            .child(
                h_flex()
                    .h(size::ROW)
                    .pl_3()
                    .pr_1p5()
                    .mt_2()
                    .justify_between()
                    .text_xs()
                    .text_color(color(p.muted))
                    .child("This PC")
                    .child(
                        Button::new("new-session")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Plus)
                            .disabled(!connected)
                            .tooltip("New session")
                            .on_click(cx.listener(|this, _, window, cx| this.new_session(window, cx))),
                    ),
            )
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
            .children(self.update_row(p, cx))
            .child(self.connection(p, cx))
    }

    /// Above the connection: a new version, and how its installation goes.
    fn update_row(&self, p: &Palette, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let state = self.updates.read(cx).state.clone();
        let text = update::status_text(&state)?;
        let failed = matches!(state, update::State::Failed(_));
        let offer = matches!(state, update::State::Available(..));
        Some(
            h_flex()
                .px_3()
                .py_2()
                .gap_2()
                .border_t_1()
                .border_color(color(p.border))
                .text_xs()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .when(!failed, |d| d.truncate())
                        .text_color(color(if failed { p.danger } else { p.text }))
                        .child(text),
                )
                .when(offer, |d| {
                    d.child(
                        Button::new("install-update")
                            .xsmall()
                            .primary()
                            .label("Install")
                            .on_click(cx.listener(|this, _, _, cx| this.updates.update(cx, |u, cx| u.install(cx)))),
                    )
                }),
        )
    }

    fn session_row(&self, s: &SessionInfo, selected: bool, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let id = s.id;
        let status = s.status;
        let folder = folder_name(&s.cwd);
        let this = cx.entity().downgrade();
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
            .context_menu(move |menu, _, _| {
                let action =
                    |label: &'static str, f: fn(&mut Workspace, SessionId, &mut Window, &mut Context<Workspace>)| {
                        let this = this.clone();
                        PopupMenuItem::new(label).on_click(move |_, window, cx| {
                            this.update(cx, |w, cx| f(w, id, window, cx)).ok();
                        })
                    };
                let mut menu = menu.item(action("Rename…", Workspace::rename));
                for item in menu_items(status) {
                    menu = match item {
                        MenuItem::End => menu.item(action("End session…", |w, id, window, cx| {
                            let title = w.session(id, cx).map_or_else(String::new, |s| s.title);
                            w.confirm(
                                format!("End “{title}”?"),
                                "Its program stops. A Claude session can be resumed later.",
                                "End session",
                                Request::Kill { session: id },
                                window,
                                cx,
                            )
                        })),
                        MenuItem::Resume => menu.item(action("Resume", Workspace::resume)),
                        MenuItem::Remove => menu.separator().item(action("Remove…", |w, id, window, cx| {
                            let title = w.session(id, cx).map_or_else(String::new, |s| s.title);
                            w.confirm(
                                format!("Remove “{title}”?"),
                                "Its screen and scrollback are deleted. This cannot be undone.",
                                "Remove",
                                Request::Remove { session: id },
                                window,
                                cx,
                            )
                        })),
                    };
                }
                menu
            })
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

    fn main_area(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let info = self.selected.and_then(|id| self.session(id, cx));
        let ended = info.as_ref().and_then(|s| ended_text(s.status).map(|text| (s.id, s.status, text)));
        let body = match (&self.terminal, &info) {
            (Some(view), _) => view.clone().into_any_element(),
            (None, Some(s)) if !s.status.is_live() => v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_1()
                .text_sm()
                .child(div().text_color(color(p.muted)).child(s.title.clone()))
                .child(div().text_xs().text_color(color(p.faint)).child(s.cwd.clone()))
                .into_any_element(),
            _ => v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap_1()
                .text_sm()
                .child(div().text_color(color(p.muted)).child("No session open"))
                .child(div().text_xs().text_color(color(p.faint)).child("Pick one on the left, or start one with +."))
                .into_any_element(),
        };
        v_flex().flex_1().min_w_0().h_full().child(div().flex_1().min_h_0().child(body)).children(ended.map(
            |(id, status, text)| {
                h_flex()
                    .flex_shrink_0()
                    .h(px(44.))
                    .px_3()
                    .gap_3()
                    .border_t_1()
                    .border_color(color(p.border))
                    .text_sm()
                    .child(dot_of(p.ended))
                    .child(div().flex_1().min_w_0().truncate().text_color(color(p.muted)).child(text))
                    .when(status == Status::Resumable, |d| {
                        d.child(
                            Button::new("resume")
                                .small()
                                .primary()
                                .icon(IconName::Play)
                                .label("Resume")
                                .on_click(cx.listener(move |this, _, window, cx| this.resume(id, window, cx))),
                        )
                    })
                    .child(Button::new("remove").small().ghost().label("Remove…").on_click(cx.listener(
                        move |this, _, window, cx| {
                            let title = this.session(id, cx).map_or_else(String::new, |s| s.title);
                            this.confirm(
                                format!("Remove “{title}”?"),
                                "Its screen and scrollback are deleted. This cannot be undone.",
                                "Remove",
                                Request::Remove { session: id },
                                window,
                                cx,
                            )
                        },
                    )))
            },
        ))
    }
}

/// `--session <id>` on the command line: the session to open at start.
fn session_from_args(args: impl IntoIterator<Item = String>) -> Option<SessionId> {
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == "--session" {
            return args.next()?.parse().ok();
        }
        if let Some(id) = arg.strip_prefix("--session=") {
            return id.parse().ok();
        }
    }
    None
}

/// The row menu's entries besides Rename, by status.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuItem {
    End,
    Resume,
    Remove,
}

fn menu_items(status: Status) -> Vec<MenuItem> {
    match status {
        Status::Resumable => vec![MenuItem::Resume, MenuItem::Remove],
        Status::Exited { .. } => vec![MenuItem::Remove],
        _ => vec![MenuItem::End],
    }
}

/// What the bar under an ended session says; `None` while it runs.
fn ended_text(status: Status) -> Option<String> {
    match status {
        Status::Exited { code: Some(code) } => Some(format!("Ended with exit code {code}")),
        Status::Exited { code: None } => Some("Ended".into()),
        Status::Resumable => Some("Ended. Claude Code can continue where it left off.".into()),
        _ => None,
    }
}

/// Sessions that are waiting now and were not before. A session seen for the first time does
/// not count: the app was not there to see it start waiting.
fn newly_waiting(before: &HashMap<SessionId, Status>, now: &[SessionInfo]) -> Vec<SessionId> {
    now.iter()
        .filter(|s| s.status == Status::Waiting)
        .filter(|s| before.get(&s.id).is_some_and(|old| *old != Status::Waiting))
        .map(|s| s.id)
        .collect()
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
            .child(h_flex().flex_1().min_h_0().child(self.sidebar(p, cx)).child(self.main_area(p, cx)))
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's glob brings its own `test` macro.
    use super::{MenuItem, ended_text, folder_name, menu_items, newly_waiting, session_from_args, status_colour};
    use crate::theme::DARK;
    use devbench_proto::{Runner, SessionInfo, SessionKind, Status};
    use std::collections::HashMap;

    #[test]
    fn folder_names_on_both_systems() {
        assert_eq!(folder_name("/srv/project/"), "project");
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

    fn session(id: u64, status: Status) -> SessionInfo {
        SessionInfo {
            id,
            title: "t".into(),
            cwd: "/srv/x".into(),
            kind: SessionKind::Claude { claude_session: "c".into() },
            runner: Runner::ClaudeSandbox,
            status,
            cols: 80,
            rows: 24,
            created: 0,
            lane: None,
        }
    }

    #[test]
    fn a_session_counts_as_newly_waiting_once() {
        let before: HashMap<_, _> = [(1, Status::Working), (2, Status::Waiting)].into();
        let now = [session(1, Status::Waiting), session(2, Status::Waiting), session(3, Status::Waiting)];
        assert_eq!(newly_waiting(&before, &now), [1]);
    }

    #[test]
    fn a_session_to_open_can_be_named_at_start() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(session_from_args(args(&["devbench-app", "--session", "7"])), Some(7));
        assert_eq!(session_from_args(args(&["devbench-app", "--session=12"])), Some(12));
        assert_eq!(session_from_args(args(&["devbench-app"])), None);
        assert_eq!(session_from_args(args(&["devbench-app", "--session", "x"])), None);
    }

    #[test]
    fn the_menu_offers_what_fits_the_status() {
        assert_eq!(menu_items(Status::Working), [MenuItem::End]);
        assert_eq!(menu_items(Status::Running), [MenuItem::End]);
        assert_eq!(menu_items(Status::Resumable), [MenuItem::Resume, MenuItem::Remove]);
        assert_eq!(menu_items(Status::Exited { code: Some(1) }), [MenuItem::Remove]);
    }

    #[test]
    fn ended_sessions_say_how_they_ended() {
        assert_eq!(ended_text(Status::Running), None);
        assert_eq!(ended_text(Status::Exited { code: Some(2) }).as_deref(), Some("Ended with exit code 2"));
        assert!(ended_text(Status::Resumable).unwrap().contains("continue"));
    }
}
