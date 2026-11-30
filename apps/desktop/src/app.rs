//! The window: title bar on top, a narrow sidebar with the sessions on the left, the selected
//! session's terminal filling the rest.
//!
//! A session is started from the sidebar's "+" and handled from its row's menu: rename, end,
//! resume, remove. An ended session keeps its last screen with a bar below it. When a session
//! starts waiting for the user while they look elsewhere, the app says so: in the window, and
//! through the system's notifications while the window is in the background.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use devbench_proto::lane::LaneInfo;
use devbench_proto::project::RepoInfo;
use devbench_proto::{Request, SessionId, SessionInfo, Status};
use gpui_kit::base::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _, TitleBar, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::assets::LOGO;
use crate::brief::{self, BriefReview};
use crate::changes::ChangesView;
use crate::daemon::{Daemon, State};
use crate::files::FilesView;
use crate::issues::IssuesView;
use crate::lanes::{AddRepo, NewLane};
use crate::machines::Machines;
use crate::new_session::NewSession;
use crate::palette::{Command, OpenPalette};
use crate::providers::ProvidersView;
use crate::pulls::PullsView;
use crate::screen::ScreenView;
use crate::servers::ServersView;
use crate::sidebar::{self, Row};
use crate::terminal::{RemoteTarget, TerminalView};
use crate::theme::{Look, Palette, color, size};
use crate::update::{self, Updates};
use crate::usage::UsageView;

/// The terminal size a new session starts with when no terminal is open to measure.
const DEFAULT_SIZE: (u16, u16) = (120, 32);

/// What the main area shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    /// The selected session's terminal.
    Session,
    Issues,
    Pulls,
    Servers,
    Files,
    Usage,
    /// The agent programs on this host.
    Providers,
    /// A terminal or a screen on a server or in a guest, by its id in `shells`.
    Shell(u64),
}

/// A terminal or a screen on a server or in a guest, listed under "Servers" until closed.
struct ShellTab {
    id: u64,
    title: String,
    target: RemoteTarget,
    view: RemoteView,
}

#[derive(Clone)]
enum RemoteView {
    Terminal(Entity<TerminalView>),
    Screen(Entity<ScreenView>),
}

impl RemoteView {
    fn ended(&self, cx: &App) -> bool {
        match self {
            RemoteView::Terminal(v) => v.read(cx).ended(),
            RemoteView::Screen(v) => v.read(cx).ended(),
        }
    }

    fn focus(&self, cx: &App) -> FocusHandle {
        match self {
            RemoteView::Terminal(v) => v.focus_handle(cx),
            RemoteView::Screen(v) => v.focus_handle(cx),
        }
    }

    fn element(&self) -> AnyElement {
        match self {
            RemoteView::Terminal(v) => v.clone().into_any_element(),
            RemoteView::Screen(v) => v.clone().into_any_element(),
        }
    }

    fn icon(&self) -> Icon {
        match self {
            RemoteView::Terminal(_) => Icon::new(IconName::SquareTerminal),
            RemoteView::Screen(_) => Icon::new(gpui_kit::assets::IconName::Monitor),
        }
    }
}

pub struct Workspace {
    /// Itself, for the palette's commands.
    weak: WeakEntity<Workspace>,
    daemon: Entity<Daemon>,
    /// The servers and VMs from DevBench's config, polled by the app itself.
    machines: Entity<Machines>,
    page: Page,
    /// The servers page, made the first time it is shown.
    servers: Option<Entity<ServersView>>,
    /// The file browser, made the first time it is shown and kept, with where it was.
    files: Option<Entity<FilesView>>,
    /// Terminals on servers and in guests, in the order they were opened.
    shells: Vec<ShellTab>,
    next_shell: u64,
    /// The issue tracker, made the first time it is shown and kept, with its filters.
    issues: Option<Entity<IssuesView>>,
    /// The pull requests, made the first time they are shown and kept.
    pulls: Option<Entity<PullsView>>,
    usage: Option<Entity<UsageView>>,
    providers: Option<Entity<ProvidersView>>,
    /// The selected session's changes, while that tab is shown instead of its terminal.
    changes: Option<Entity<ChangesView>>,
    updates: Entity<Updates>,
    selected: Option<SessionId>,
    /// The selected session's terminal, while it runs or after it ended in view. Switching
    /// sessions closes it, which only detaches: the program keeps running in devbenchd.
    terminal: Option<Entity<TerminalView>>,
    /// The folder of the last session started here, offered for the next one.
    last_folder: String,
    /// Each session's status as last seen, to notice when one starts waiting.
    statuses: HashMap<SessionId, Status>,
    /// Lanes whose ticket waits for review, as last seen.
    briefs: HashSet<u64>,
    /// A session to open as soon as the daemon lists it (`--session <id>`).
    open_when_listed: Option<SessionId>,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(
        daemon: Entity<Daemon>,
        machines: Entity<Machines>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let updates = cx.new(Updates::new);
        let subscriptions = vec![
            cx.observe_in(&daemon, window, |this, _, window, cx| this.sessions_changed(window, cx)),
            cx.observe(&updates, |_, _, cx| cx.notify()),
            cx.subscribe_in(&daemon, window, |this, _, event: &crate::daemon::DaemonEvent, window, cx| {
                if let crate::daemon::DaemonEvent::PrWoke { session, pr, reason } = event {
                    let title = this.session(*session, cx).map_or_else(|| format!("Session {session}"), |s| s.title);
                    let id = *session;
                    let this = cx.entity().downgrade();
                    let note = Notification::new()
                        .title(format!("{title} is working on pull request #{}", pr.number))
                        .message(reason.clone())
                        .on_click(move |_, window, cx| {
                            this.update(cx, |w, cx| w.open(id, window, cx)).ok();
                        });
                    window.push_notification(note, cx);
                }
            }),
            // An action on a server or VM that showed no effect in time.
            cx.subscribe_in(&machines, window, |_, _, event: &crate::machines::GaveUp, window, cx| {
                window.push_notification(Notification::warning(event.0.clone()), cx);
            }),
            cx.subscribe_in(&machines, window, |_, _, event: &crate::machines::UpdateFinished, window, cx| {
                let note = if event.ok {
                    Notification::success(event.text.clone())
                } else {
                    Notification::error(event.text.clone())
                };
                window.push_notification(note, cx);
            }),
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
            weak: cx.entity().downgrade(),
            daemon,
            machines,
            page: Page::Session,
            servers: None,
            files: None,
            shells: Vec::new(),
            next_shell: 1,
            issues: None,
            pulls: None,
            usage: None,
            providers: None,
            changes: None,
            updates,
            selected: None,
            terminal: None,
            last_folder: String::new(),
            statuses: HashMap::new(),
            briefs: HashSet::new(),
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

    fn show_issues(&mut self, cx: &mut Context<Self>, window: &mut Window) {
        if self.issues.is_none() {
            let (daemon, workspace) = (self.daemon.clone(), cx.entity().downgrade());
            self.issues = Some(cx.new(|cx| IssuesView::new(daemon, workspace, window, cx)));
        }
        self.set_page(Page::Issues, cx);
    }

    fn show_pulls(&mut self, cx: &mut Context<Self>, window: &mut Window) {
        if self.pulls.is_none() {
            let daemon = self.daemon.clone();
            let workspace = cx.entity().downgrade();
            self.pulls = Some(cx.new(|cx| PullsView::new(daemon, workspace, window, cx)));
        }
        self.set_page(Page::Pulls, cx);
    }

    /// The usage page; shown again, it reads the figures again.
    fn show_usage(&mut self, cx: &mut Context<Self>) {
        match &self.usage {
            Some(usage) => usage.update(cx, |u, cx| u.load(cx)),
            None => {
                let daemon = self.daemon.clone();
                self.usage = Some(cx.new(|cx| UsageView::new(daemon, cx)));
            }
        }
        self.set_page(Page::Usage, cx);
    }

    /// The agent programs; shown again, it asks them again.
    fn show_providers(&mut self, cx: &mut Context<Self>) {
        match &self.providers {
            Some(view) => view.update(cx, |v, cx| v.load(false, cx)),
            None => {
                let daemon = self.daemon.clone();
                self.providers = Some(cx.new(|cx| ProvidersView::new(daemon, cx)));
            }
        }
        self.set_page(Page::Providers, cx);
    }

    /// The settings dialog, which leads to the agent programs too.
    fn settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let weak = self.weak.clone();
        crate::settings::general(
            self.machines.clone(),
            move |_, cx| {
                weak.update(cx, |w, cx| w.show_providers(cx)).ok();
            },
            window,
            cx,
        );
    }

    fn show_servers(&mut self, cx: &mut Context<Self>) {
        if self.servers.is_none() {
            let (machines, workspace) = (self.machines.clone(), cx.entity().downgrade());
            self.servers = Some(cx.new(|cx| ServersView::new(machines, workspace, cx)));
        }
        self.set_page(Page::Servers, cx);
    }

    /// Shows the files of a system (this PC, a server, a guest).
    fn files_of(&mut self, loc: devbench_core::files::Location, window: &mut Window, cx: &mut Context<Self>) {
        self.show_files(window, cx);
        if let Some(files) = &self.files {
            files.update(cx, |f, cx| f.choose(loc, window, cx));
        }
    }

    /// Everything the command palette offers right now.
    fn commands(&self, cx: &App) -> Vec<Command> {
        let weak = self.weak.clone();
        let on = |f: fn(&mut Workspace, &mut Window, &mut Context<Workspace>)| {
            let weak = weak.clone();
            move |window: &mut Window, cx: &mut App| {
                weak.update(cx, |w, cx| f(w, window, cx)).ok();
            }
        };
        let daemon = self.daemon.read(cx);
        let mut list = vec![
            Command::new("Servers", "Page", on(|w, _, cx| w.show_servers(cx))),
            Command::new("Files", "Page", on(|w, window, cx| w.show_files(window, cx))),
            Command::new("Usage", "Page", on(|w, _, cx| w.show_usage(cx))),
        ];
        if daemon.repos.iter().any(|r| r.github.is_some()) {
            list.push(Command::new("Issues", "Page", on(|w, window, cx| w.show_issues(cx, window))));
            list.push(Command::new("Pull requests", "Page", on(|w, window, cx| w.show_pulls(cx, window))));
        }
        if matches!(daemon.state, State::Connected { .. }) {
            list.push(Command::new("New session…", "Session", on(Workspace::new_session)));
            if !daemon.repos.is_empty() {
                list.push(Command::new("New lane…", "Lane", on(|w, window, cx| w.new_lane(None, window, cx))));
            }
            list.push(Command::new("Add repository…", "Repository", on(Workspace::add_repo)));
        }
        let machines = self.machines.clone();
        {
            let m = machines.clone();
            list.push(Command::new("Add server…", "Server", move |window, cx| {
                crate::settings::edit_server(m.clone(), None, window, cx)
            }));
            let m = machines.clone();
            list.push(Command::new("Import servers from SSH config…", "Server", move |window, cx| {
                crate::settings::import_from_ssh(m.clone(), window, cx)
            }));
            list.push(Command::new("Agent activity", "Agents", crate::activity::open));
            list.push(Command::new("Settings", "App", on(Workspace::settings)));
            list.push(Command::new("Agent programs", "Agents", on(|w, _, cx| w.show_providers(cx))));
        }
        for s in &daemon.sessions {
            let (id, weak) = (s.id, weak.clone());
            list.push(Command::new(s.title.clone(), "Session", move |window, cx| {
                weak.update(cx, |w, cx| w.open(id, window, cx)).ok();
            }));
        }
        use crate::terminal::RemoteTarget;
        use devbench_core::files::Location;
        let config = machines.read(cx).config.clone();
        for m in &config.machines {
            let target =
                |vm: Option<&str>| RemoteTarget { machine: m.id.clone(), vm: vm.map(str::to_string), step: None };
            let name = m.name.clone();
            let (w, t) = (weak.clone(), target(None));
            let title = name.clone();
            list.push(Command::new(format!("Terminal on {name}"), "Server", move |window, cx| {
                w.update(cx, |w, cx| w.open_shell(t.clone(), title.clone(), window, cx)).ok();
            }));
            if m.desktop_vnc_port != 0 {
                let (w, t, title) = (weak.clone(), target(None), name.clone());
                list.push(Command::new(format!("Desktop of {name}"), "Server", move |window, cx| {
                    w.update(cx, |w, cx| w.open_screen(t.clone(), title.clone(), window, cx)).ok();
                }));
            }
            let (w, loc) = (weak.clone(), Location::Remote { machine: m.id.clone(), vm: None });
            list.push(Command::new(format!("Files on {name}"), "Server", move |window, cx| {
                w.update(cx, |w, cx| w.files_of(loc.clone(), window, cx)).ok();
            }));
            if !m.mac.trim().is_empty() {
                let (ms, id) = (machines.clone(), m.id.clone());
                list.push(Command::new(format!("Wake {name}"), "Server", move |window, cx| {
                    let task = ms.update(cx, |ms, cx| ms.wake(&id, cx));
                    window
                        .spawn(cx, async move |cx| {
                            if let Err(e) = task.await {
                                cx.update(|window, cx| {
                                    window.push_notification(Notification::error(format!("{e:#}")), cx)
                                })
                                .ok();
                            }
                        })
                        .detach();
                }));
            }
            let (ms, id) = (machines.clone(), m.id.clone());
            list.push(Command::new(format!("Forward ports on {name}"), "Server", move |window, cx| {
                crate::ports::open(ms.clone(), id.clone(), None, window, cx)
            }));
            let (ms, machine) = (machines.clone(), m.clone());
            list.push(Command::new(format!("Edit {name}"), "Server", move |window, cx| {
                crate::settings::edit_server(ms.clone(), Some(machine.clone()), window, cx)
            }));
            for vm in &m.vms {
                let vname = format!("{} on {name}", vm.name);
                if vm.vnc_mode != devbench_core::config::VncMode::None {
                    let (w, t, title) = (weak.clone(), target(Some(&vm.id)), format!("{} · {name}", vm.name));
                    list.push(Command::new(format!("Screen of {vname}"), "VM", move |window, cx| {
                        w.update(cx, |w, cx| w.open_screen(t.clone(), title.clone(), window, cx)).ok();
                    }));
                }
                if !vm.guest_ssh_user.trim().is_empty() {
                    let (w, t, title) = (weak.clone(), target(Some(&vm.id)), format!("{} · {name}", vm.name));
                    list.push(Command::new(format!("Terminal in {vname}"), "VM", move |window, cx| {
                        w.update(cx, |w, cx| w.open_shell(t.clone(), title.clone(), window, cx)).ok();
                    }));
                    let (w, loc) = (weak.clone(), Location::Remote { machine: m.id.clone(), vm: Some(vm.id.clone()) });
                    list.push(Command::new(format!("Files in {vname}"), "VM", move |window, cx| {
                        w.update(cx, |w, cx| w.files_of(loc.clone(), window, cx)).ok();
                    }));
                }
            }
        }
        list.push(Command::new("Files on this PC", "Page", {
            let w = weak.clone();
            move |window, cx| {
                w.update(cx, |w, cx| w.files_of(Location::Local, window, cx)).ok();
            }
        }));
        list
    }

    fn palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let commands = self.commands(cx);
        crate::palette::open(commands, window, cx);
    }

    fn show_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.files.is_none() {
            let machines = self.machines.clone();
            self.files = Some(cx.new(|cx| FilesView::new(machines, window, cx)));
        }
        if let Some(files) = &self.files {
            window.focus(&files.focus_handle(cx), cx);
        }
        self.set_page(Page::Files, cx);
    }

    /// Opens a terminal on a server or in a guest; a shell already open there is shown instead.
    pub fn open_shell(&mut self, target: RemoteTarget, title: String, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.shells.iter().find(|s| {
            matches!(s.view, RemoteView::Terminal(_))
                && s.target == target
                && target.step.is_none()
                && !s.view.ended(cx)
        });
        if let Some(id) = open.map(|s| s.id) {
            self.show_shell(id, window, cx);
            return;
        }
        let id = self.next_shell;
        self.next_shell += 1;
        let machines = self.machines.clone();
        let view = RemoteView::Terminal(cx.new(|cx| TerminalView::remote(target.clone(), machines, cx)));
        self.shells.push(ShellTab { id, title, target, view });
        self.show_shell(id, window, cx);
    }

    /// Opens a server's desktop or a VM's screen; one already open there is shown instead.
    pub fn open_screen(&mut self, target: RemoteTarget, title: String, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.shells.iter().find(|s| matches!(s.view, RemoteView::Screen(_)) && s.target == target);
        if let Some(id) = open.map(|s| s.id) {
            self.show_shell(id, window, cx);
            return;
        }
        let id = self.next_shell;
        self.next_shell += 1;
        let machines = self.machines.clone();
        let view = RemoteView::Screen(cx.new(|cx| ScreenView::new(target.clone(), machines, window, cx)));
        self.shells.push(ShellTab { id, title, target, view });
        self.show_shell(id, window, cx);
    }

    fn show_shell(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.shells.iter().find(|s| s.id == id) else { return };
        window.focus(&tab.view.focus(cx), cx);
        self.set_page(Page::Shell(id), cx);
    }

    /// Closes a server's terminal, which ends its shell.
    fn close_shell(&mut self, id: u64, cx: &mut Context<Self>) {
        self.shells.retain(|s| s.id != id);
        if self.page == Page::Shell(id) {
            self.set_page(if self.servers.is_some() { Page::Servers } else { Page::Session }, cx);
        }
        cx.notify();
    }

    /// Switches the main area; the servers are polled often only while their page shows.
    fn set_page(&mut self, page: Page, cx: &mut Context<Self>) {
        self.page = page;
        self.machines.update(cx, |m, cx| m.set_watching(page == Page::Servers, cx));
        cx.notify();
    }

    /// The new lane dialog, set to start from an issue.
    pub fn new_lane_for_issue(&mut self, repo: u64, number: u64, window: &mut Window, cx: &mut Context<Self>) {
        let (daemon, workspace, size) = (self.daemon.clone(), cx.entity().downgrade(), self.terminal_size(cx));
        let form = cx.new(|cx| {
            let mut form = NewLane::new(daemon, workspace, Some(repo), size, window, cx);
            form.preset_issue(number, window, cx);
            form
        });
        window.open_dialog(cx, move |dialog, _, _| dialog.title("New lane").w(px(560.)).child(form.clone()));
    }

    fn show_changes(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        match (on, self.selected) {
            (true, Some(session)) => {
                let daemon = self.daemon.clone();
                self.changes = Some(cx.new(|cx| ChangesView::new(daemon, session, window, cx)));
            }
            _ => {
                self.changes = None;
                if let Some(view) = &self.terminal {
                    window.focus(&view.focus_handle(cx), cx);
                }
            }
        }
        cx.notify();
    }

    pub fn open(&mut self, session: SessionId, window: &mut Window, cx: &mut Context<Self>) {
        self.set_page(Page::Session, cx);
        if self.selected != Some(session) {
            self.changes = None;
        }
        self.selected = Some(session);
        if let Some(view) = self.terminal.as_ref().filter(|t| t.read(cx).session() == Some(session)) {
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

        // A ticket the agent just wrote and the user is to review.
        let lanes = self.daemon.read(cx).lanes.clone();
        let waiting: HashSet<u64> =
            lanes.iter().filter(|l| brief::waiting(l.brief.as_ref(), l.brief_approved)).map(|l| l.id).collect();
        for lane in lanes.iter().filter(|l| waiting.contains(&l.id) && !self.briefs.contains(&l.id)) {
            let (id, this) = (lane.id, cx.entity().downgrade());
            let note = Notification::new()
                .title("A ticket to review")
                .message(lane.brief.as_ref().map_or_else(String::new, |b| b.title.clone()))
                .on_click(move |_, window, cx| {
                    this.update(cx, |w, cx| w.review_brief(id, window, cx)).ok();
                });
            window.push_notification(note, cx);
        }
        self.briefs = waiting;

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
        let size = self.terminal_size(cx);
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

    /// The size a new terminal starts with: the open one's, else a default.
    fn terminal_size(&self, cx: &App) -> (u16, u16) {
        self.terminal
            .as_ref()
            .and_then(|t| t.read(cx).session())
            .and_then(|id| self.session(id, cx))
            .map_or(DEFAULT_SIZE, |s| (s.cols, s.rows))
    }

    fn add_repo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let daemon = self.daemon.clone();
        let form = cx.new(|cx| AddRepo::new(daemon, window, cx));
        let first = Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if first.replace(false) {
                let input = form.read(cx).source.clone();
                input.update(cx, |input, cx| input.focus(window, cx));
            }
            dialog.title("Add a repository").w(px(520.)).child(form.clone())
        });
    }

    fn new_lane(&mut self, repo: Option<u64>, window: &mut Window, cx: &mut Context<Self>) {
        let (daemon, workspace, size) = (self.daemon.clone(), cx.entity().downgrade(), self.terminal_size(cx));
        let form = cx.new(|cx| NewLane::new(daemon, workspace, repo, size, window, cx));
        let first = Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if first.replace(false) {
                let input = form.read(cx).text.clone();
                input.update(cx, |input, cx| input.focus(window, cx));
            }
            dialog.title("New lane").w(px(560.)).child(form.clone())
        });
    }

    fn lane(&self, id: u64, cx: &App) -> Option<LaneInfo> {
        self.daemon.read(cx).lanes.iter().find(|l| l.id == id).cloned()
    }

    /// Shows the ticket the lane's agent wrote, to accept (perhaps changed) or drop.
    fn review_brief(&mut self, lane: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(info) = self.lane(lane, cx) else { return };
        let Some(b) = info.brief.clone() else {
            window.push_notification(Notification::new().message("This lane has no ticket to review."), cx);
            return;
        };
        let daemon = self.daemon.clone();
        let form = cx.new(|cx| BriefReview::new(daemon, lane, &b, window, cx));
        window.open_dialog(cx, move |dialog, _, _| dialog.title("The lane's ticket").w(px(600.)).child(form.clone()));
    }

    /// Runs the project's checks in the lane and says how they went.
    fn check_lane(&mut self, lane: u64, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.lane(lane, cx).map_or_else(String::new, |l| l.title);
        window.push_notification(Notification::new().message(format!("Running the checks of “{title}” …")), cx);
        let task = self.daemon.read(cx).request(Request::LaneCheck { lane }, cx);
        cx.spawn_in(window, async move |_, cx| {
            let result = task.await;
            cx.update(|window, cx| {
                let note = match result {
                    Ok(devbench_proto::Response::Checks(report)) => match report.failed() {
                        None => Notification::success(format!("The checks of “{title}” pass.")),
                        Some(run) => Notification::error(format!("“{}” failed in “{title}”.", run.command)),
                    },
                    Ok(other) => Notification::error(format!("devbenchd answered {other:?}")),
                    Err(e) => Notification::error(format!("{e:#}")),
                };
                window.push_notification(note, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Pushes the lane and opens its draft pull request, or says what is missing.
    fn ship_lane(&mut self, lane: u64, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.lane(lane, cx).map_or_else(String::new, |l| l.title);
        window.push_notification(Notification::new().message(format!("Shipping “{title}” …")), cx);
        let task = self.daemon.read(cx).request(Request::LaneShip { lane }, cx);
        cx.spawn_in(window, async move |_, cx| {
            let result = task.await;
            cx.update(|window, cx| {
                let note = match result {
                    Ok(devbench_proto::Response::Ship(report)) => Notification::success(report.message.clone()),
                    Ok(other) => Notification::error(format!("devbenchd answered {other:?}")),
                    Err(e) => Notification::error(format!("{e:#}")),
                };
                window.push_notification(note, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Removes a lane after asking; when it holds work that would be lost, asks again before
    /// removing it anyway.
    fn remove_lane(&mut self, lane: u64, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.lane(lane, cx).map_or_else(String::new, |l| l.title);
        let this = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let this = this.clone();
            let title = title.clone();
            alert
                .title(format!("Remove the lane “{title}”?"))
                .description("Its worktree and branch are deleted. Its pull request stays on GitHub.")
                .confirm()
                .ok_text("Remove lane")
                .on_ok(move |_, window, cx| {
                    let title = title.clone();
                    this.update(cx, |w, cx| {
                        let task = w.daemon.read(cx).request(Request::LaneRemove { lane, force: false }, cx);
                        cx.spawn_in(window, async move |this, cx| {
                            let Err(e) = task.await else { return };
                            this.update_in(cx, |w, window, cx| {
                                w.offer_force_remove(lane, title, format!("{e:#}"), window, cx)
                            })
                            .ok();
                        })
                        .detach();
                    })
                    .ok();
                    true
                })
        });
    }

    fn offer_force_remove(
        &mut self,
        lane: u64,
        title: String,
        why: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let this = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let this = this.clone();
            alert
                .title(format!("“{title}” was not removed"))
                .description(format!("{why} Remove it anyway? What it holds is lost."))
                .confirm()
                .ok_text("Remove anyway")
                .on_ok(move |_, window, cx| {
                    this.update(cx, |w, cx| w.act(Request::LaneRemove { lane, force: true }, window, cx)).ok();
                    true
                })
        });
    }

    fn remove_repo(&mut self, repo: u64, window: &mut Window, cx: &mut Context<Self>) {
        let name =
            self.daemon.read(cx).repos.iter().find(|r| r.id == repo).map_or_else(String::new, |r| r.name.clone());
        self.confirm(
            format!("Remove the repository “{name}”?"),
            "DevBench forgets it. Its folder and its lanes' worktrees stay on disk.",
            "Remove",
            Request::RepoRemove { repo },
            window,
            cx,
        );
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
        if self.terminal.as_ref().is_some_and(|t| t.read(cx).session() == Some(id)) {
            self.terminal = None;
        }
        self.selected = Some(id);
        self.act(Request::Resume { session: id }, window, cx);
        cx.notify();
    }

    fn title_bar(&self, p: &Palette, cx: &App) -> impl IntoElement {
        let title = match self.page {
            Page::Issues => Some("Issues".to_string()),
            Page::Servers => Some("Servers".to_string()),
            Page::Files => Some("Files".to_string()),
            Page::Pulls => Some("Pull requests".to_string()),
            Page::Usage => Some("Usage".to_string()),
            Page::Providers => Some("Agent programs".to_string()),
            Page::Session => self.selected.and_then(|id| self.session(id, cx)).map(|s| s.title),
            Page::Shell(id) => self.shells.iter().find(|s| s.id == id).map(|s| s.title.clone()),
        };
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
        let tree = sidebar::rows(&daemon.repos, &daemon.lanes, &daemon.sessions);
        let vcs = daemon.vcs.clone();
        let has_repos = !daemon.repos.is_empty();
        let has_github = daemon.repos.iter().any(|r| r.github.is_some());
        let rows: Vec<AnyElement> = tree
            .into_iter()
            .map(|row| match row {
                Row::Repo(repo) => self.repo_row(&repo, p, cx).into_any_element(),
                Row::Lane { lane, session } => {
                    let note = lane_note(&lane, lane.session.and_then(|id| vcs.get(&id)));
                    let selected = lane.session.is_some_and(|id| self.selected == Some(id));
                    self.lane_row(&lane, session.as_ref(), selected, note, p, cx).into_any_element()
                }
                Row::LaneSession(s) => {
                    let note = sidebar::git_note(vcs.get(&s.id));
                    self.session_row(&s, self.selected == Some(s.id), true, note, p, cx).into_any_element()
                }
                Row::FreeHeader => div()
                    .h(size::ROW)
                    .mt_2()
                    .px_1p5()
                    .flex()
                    .items_center()
                    .text_xs()
                    .text_color(color(p.muted))
                    .child("Sessions")
                    .into_any_element(),
                Row::Session(s) => {
                    let note = sidebar::git_note(vcs.get(&s.id)).or_else(|| Some(folder_name(&s.cwd)));
                    self.session_row(&s, self.selected == Some(s.id), false, note, p, cx).into_any_element()
                }
            })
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
                    .child(div().flex_1().child("This PC"))
                    .child(
                        Button::new("palette")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Search)
                            .tooltip("Commands (Ctrl+K)")
                            .on_click(cx.listener(|this, _, window, cx| this.palette(window, cx))),
                    )
                    .child({
                        let this = cx.entity().downgrade();
                        Button::new("new").ghost().xsmall().icon(IconName::Plus).disabled(!connected).dropdown_menu(
                            move |menu, _, _| {
                                let item = |label: &'static str, f: fn(&mut Workspace, &mut Window, &mut Context<Workspace>)| {
                                    let this = this.clone();
                                    PopupMenuItem::new(label).on_click(move |_, window, cx| {
                                        this.update(cx, |w, cx| f(w, window, cx)).ok();
                                    })
                                };
                                let menu = menu.item(item("New session…", Workspace::new_session));
                                let menu = if has_repos {
                                    menu.item(item("New lane…", |w, window, cx| w.new_lane(None, window, cx)))
                                } else {
                                    menu
                                };
                                menu.separator().item(item("Add repository…", Workspace::add_repo))
                            },
                        )
                    }),
            )
            .child(self.nav("nav-servers", Icon::new(gpui_kit::assets::IconName::Server), "Servers", Page::Servers, p, cx, |this, _, cx| {
                this.show_servers(cx)
            }))
            .children(self.shells.iter().map(|tab| self.shell_row(tab, p, cx).into_any_element()).collect::<Vec<_>>())
            .child(self.nav("nav-files", Icon::new(IconName::Folder), "Files", Page::Files, p, cx, |this, window, cx| {
                this.show_files(window, cx)
            }))
            .child(self.nav(
                "nav-usage",
                Icon::new(gpui_kit::assets::IconName::ChartSpline),
                "Usage",
                Page::Usage,
                p,
                cx,
                |this, _, cx| this.show_usage(cx),
            ))
            .children(has_github.then(|| {
                self.nav("nav-issues", Icon::new(IconName::Inbox), "Issues", Page::Issues, p, cx, |this, window, cx| {
                    this.show_issues(cx, window)
                })
            }))
            .children(has_github.then(|| {
                self.nav("nav-pulls", Icon::new(IconName::Github), "Pull requests", Page::Pulls, p, cx, |this, window, cx| {
                    this.show_pulls(cx, window)
                })
            }))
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

    fn session_row(
        &self,
        s: &SessionInfo,
        selected: bool,
        indent: bool,
        note: Option<String>,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let id = s.id;
        let status = s.status;
        let this = cx.entity().downgrade();
        h_flex()
            .id(("session", id))
            .h(size::ROW)
            .px_1p5()
            .when(indent, |d| d.pl(px(26.)))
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
            .children(
                note.map(|n| {
                    div().flex_shrink_0().max_w(px(96.)).truncate().text_xs().text_color(color(p.faint)).child(n)
                }),
            )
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

    fn repo_row(&self, repo: &RepoInfo, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let id = repo.id;
        let this = cx.entity().downgrade();
        h_flex()
            .id(("repo", id))
            .h(size::ROW)
            .mt_2()
            .pl_1p5()
            .gap_2()
            .text_xs()
            .child(div().flex_1().min_w_0().truncate().text_color(color(p.muted)).child(repo.name.clone()))
            .child(
                Button::new(("new-lane", id))
                    .ghost()
                    .xsmall()
                    .icon(IconName::Plus)
                    .tooltip("New lane")
                    .on_click(cx.listener(move |this, _, window, cx| this.new_lane(Some(id), window, cx))),
            )
            .context_menu(move |menu, _, _| {
                let item = |label: &'static str, f: fn(&mut Workspace, u64, &mut Window, &mut Context<Workspace>)| {
                    let this = this.clone();
                    PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        this.update(cx, |w, cx| f(w, id, window, cx)).ok();
                    })
                };
                menu.item(item("New lane…", |w, id, window, cx| w.new_lane(Some(id), window, cx)))
                    .separator()
                    .item(item("Remove repository…", Workspace::remove_repo))
            })
    }

    fn lane_row(
        &self,
        lane: &LaneInfo,
        session: Option<&SessionInfo>,
        selected: bool,
        note: Option<String>,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let id = lane.id;
        let open = lane.session;
        let live = session.is_some_and(|s| s.status.is_live());
        let this = cx.entity().downgrade();
        h_flex()
            .id(("lane", id))
            .h(size::ROW)
            .px_1p5()
            .gap_2()
            .rounded(size::RADIUS)
            .text_sm()
            .cursor_pointer()
            .when(selected, |d| d.bg(color(p.active)))
            .when(!selected, |d| d.hover(|d| d.bg(color(p.hover))))
            .child(match session {
                // A ticket to review needs the user, like a waiting agent.
                _ if brief::waiting(lane.brief.as_ref(), lane.brief_approved) => dot_of(p.waiting).into_any_element(),
                Some(s) => status_dot(s.status, p).into_any_element(),
                None => dot_of(p.ended).into_any_element(),
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(color(if live { p.text } else { p.muted }))
                    .child(lane.title.clone()),
            )
            .children(
                note.map(|n| {
                    div().flex_shrink_0().max_w(px(96.)).truncate().text_xs().text_color(color(p.faint)).child(n)
                }),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(session) = open {
                    this.open(session, window, cx);
                }
            }))
            .context_menu(move |menu, _, _| {
                let item = |label: &'static str, f: fn(&mut Workspace, u64, &mut Window, &mut Context<Workspace>)| {
                    let this = this.clone();
                    PopupMenuItem::new(label).on_click(move |_, window, cx| {
                        this.update(cx, |w, cx| f(w, id, window, cx)).ok();
                    })
                };
                menu.item(item("Review the ticket…", Workspace::review_brief))
                    .item(item("Run checks", Workspace::check_lane))
                    .item(item("Ship…", Workspace::ship_lane))
                    .separator()
                    .item(item("Remove lane…", Workspace::remove_lane))
            })
    }

    /// The bottom of the sidebar: whether devbenchd answers.
    fn connection(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.daemon.read(cx).state.clone();
        let (dot, text) = match &state {
            State::Connecting => (p.faint, "Connecting to devbenchd".to_string()),
            State::Connected { server } => (p.done, format!("devbenchd {server}")),
            State::Failed(_) => (p.danger, "devbenchd is not reachable".to_string()),
            State::Outdated { daemon_is_older: true, .. } => (p.danger, "devbenchd is outdated".to_string()),
            State::Outdated { daemon_is_older: false, .. } => (p.danger, "This app is outdated".to_string()),
        };
        let now = crate::issues::now();
        let limit = crate::limits::session_window(&self.daemon.read(cx).limits, now).cloned().map(|w| {
            let left = w.resets_at.map(|r| format!(" · {}", crate::limits::left_text(r, now))).unwrap_or_default();
            h_flex()
                .id("limit-5h")
                .gap_2()
                .cursor_pointer()
                .text_color(color(p.muted))
                .hover(|d| d.text_color(color(p.text)))
                .child(div().w(px(18.)).flex_shrink_0().text_color(color(p.faint)).child("5h"))
                .child(crate::limits::bar(w.used_percent, crate::limits::elapsed_share(&w, now), None, p))
                .child(div().flex_shrink_0().child(format!("{:.0}%{left}", w.used_percent)))
                .on_click(cx.listener(|this, _, _, cx| this.show_usage(cx)))
        });
        v_flex()
            .px_3()
            .py_2()
            .gap_1p5()
            .border_t_1()
            .border_color(color(p.border))
            .text_xs()
            .children(limit)
            .child(
                h_flex()
                    .gap_2()
                    .text_color(color(p.muted))
                    .child(dot_of(dot))
                    .child(div().flex_1().min_w_0().truncate().child(text))
                    .child(
                        Button::new("settings")
                            .xsmall()
                            .ghost()
                            .icon(IconName::Settings)
                            .tooltip("Settings")
                            .on_click(cx.listener(|this, _, window, cx| this.settings(window, cx))),
                    ),
            )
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
                State::Outdated { message, daemon_is_older } => Some(
                    v_flex().gap_1().child(div().text_color(color(p.faint)).child(message)).child(
                        div()
                            .id("restart-daemon")
                            .text_color(color(p.text))
                            .cursor_pointer()
                            .hover(|d| d.underline())
                            .child(if daemon_is_older { "Restart devbenchd…" } else { "Try again" })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if daemon_is_older {
                                    this.restart_daemon(window, cx)
                                } else {
                                    this.daemon.update(cx, |d, cx| d.connect(cx))
                                }
                            })),
                    ),
                ),
                _ => None,
            })
    }

    /// Asks, then ends the outdated devbenchd and starts this version's.
    fn restart_daemon(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let daemon = self.daemon.downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let daemon = daemon.clone();
            alert
                .title("Restart devbenchd?")
                .description(
                    "The running devbenchd ends, and with it the programs in its sessions. Claude sessions can be resumed afterwards.",
                )
                .confirm()
                .ok_text("Restart")
                .on_ok(move |_, _, cx| {
                    daemon.update(cx, |d, cx| d.restart(cx)).ok();
                    true
                })
        });
    }

    /// A terminal on a server under "Servers": shows it, or closes it with the cross.
    fn shell_row(&self, tab: &ShellTab, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let (id, on, ended) = (tab.id, self.page == Page::Shell(tab.id), tab.view.ended(cx));
        div().px_1p5().child(
            h_flex()
                .id(("shell", id))
                .group("shell-row")
                .h(size::ROW)
                .pl(px(26.))
                .pr_1()
                .gap_2()
                .rounded(size::RADIUS)
                .text_sm()
                .cursor_pointer()
                .when(on, |d| d.bg(color(p.active)))
                .when(!on, |d| d.hover(|d| d.bg(color(p.hover))))
                .child(tab.view.icon().size_3p5().text_color(color(if ended { p.faint } else { p.muted })))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .when(ended, |d| d.text_color(color(p.muted)))
                        .child(tab.title.clone()),
                )
                .child(Button::new(("close-shell", id)).xsmall().ghost().icon(IconName::Close).on_click(cx.listener(
                    move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.close_shell(id, cx);
                    },
                )))
                .on_click(cx.listener(move |this, _, window, cx| this.show_shell(id, window, cx))),
        )
    }

    /// An entry at the top of the sidebar that switches the main area to a page.
    #[allow(clippy::too_many_arguments)]
    fn nav(
        &self,
        id: &'static str,
        icon: Icon,
        label: &'static str,
        page: Page,
        p: &Palette,
        cx: &mut Context<Self>,
        show: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        let on = self.page == page;
        div().px_1p5().child(
            h_flex()
                .id(id)
                .h(size::ROW)
                .px_1p5()
                .gap_2()
                .rounded(size::RADIUS)
                .text_sm()
                .cursor_pointer()
                .when(on, |d| d.bg(color(p.active)))
                .when(!on, |d| d.hover(|d| d.bg(color(p.hover))))
                .child(icon.size_4().text_color(color(p.muted)))
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| show(this, window, cx))),
        )
    }

    fn main_area(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        if let Page::Shell(id) = self.page
            && let Some(tab) = self.shells.iter().find(|s| s.id == id)
        {
            return div().flex_1().min_w_0().h_full().child(tab.view.element()).into_any_element();
        }
        if self.page == Page::Files
            && let Some(files) = &self.files
        {
            return div().flex_1().min_w_0().h_full().child(files.clone()).into_any_element();
        }
        if self.page == Page::Servers
            && let Some(servers) = &self.servers
        {
            return div().flex_1().min_w_0().h_full().child(servers.clone()).into_any_element();
        }
        if self.page == Page::Issues
            && let Some(issues) = &self.issues
        {
            return div().flex_1().min_w_0().h_full().child(issues.clone()).into_any_element();
        }
        if self.page == Page::Pulls
            && let Some(pulls) = &self.pulls
        {
            return div().flex_1().min_w_0().h_full().child(pulls.clone()).into_any_element();
        }
        if self.page == Page::Usage
            && let Some(usage) = &self.usage
        {
            return div().flex_1().min_w_0().h_full().child(usage.clone()).into_any_element();
        }
        if self.page == Page::Providers
            && let Some(providers) = &self.providers
        {
            return div().flex_1().min_w_0().h_full().child(providers.clone()).into_any_element();
        }
        self.session_area(p, cx).into_any_element()
    }

    fn session_area(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let info = self.selected.and_then(|id| self.session(id, cx));
        let ended = info.as_ref().and_then(|s| ended_text(s.status).map(|text| (s.id, s.status, text)));
        let body = match (&self.changes, &self.terminal, &info) {
            (Some(changes), _, _) => changes.clone().into_any_element(),
            (None, Some(view), _) => view.clone().into_any_element(),
            (None, None, Some(s)) if !s.status.is_live() => v_flex()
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
        let tabs = info.as_ref().and_then(|s| {
            let vcs = self.daemon.read(cx).vcs.get(&s.id)?;
            let changed = vcs.files.len();
            let on = self.changes.is_some();
            let tab = |id: &'static str, text: String, selected: bool| {
                div()
                    .id(id)
                    .px_2()
                    .py_1()
                    .rounded(size::RADIUS)
                    .text_xs()
                    .cursor_pointer()
                    .text_color(color(if selected { p.text } else { p.muted }))
                    .when(selected, |d| d.bg(color(p.active)))
                    .when(!selected, |d| d.hover(|d| d.bg(color(p.hover))))
                    .child(text)
            };
            Some(
                h_flex()
                    .flex_shrink_0()
                    .gap_1()
                    .px_2()
                    .py_1()
                    .border_b_1()
                    .border_color(color(p.border))
                    .child(
                        tab("tab-terminal", "Terminal".into(), !on)
                            .on_click(cx.listener(|this, _, window, cx| this.show_changes(false, window, cx))),
                    )
                    .child(
                        tab(
                            "tab-changes",
                            if changed == 0 { "Changes".into() } else { format!("Changes {changed}") },
                            on,
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.show_changes(true, window, cx))),
                    ),
            )
        });
        let ticket = info.as_ref().and_then(|s| {
            let lane = self.daemon.read(cx).lanes.iter().find(|l| l.session == Some(s.id))?.clone();
            let b = lane.brief.as_ref().filter(|_| brief::waiting(lane.brief.as_ref(), lane.brief_approved))?;
            let id = lane.id;
            Some(
                h_flex()
                    .flex_shrink_0()
                    .px_3()
                    .py_1p5()
                    .gap_3()
                    .border_b_1()
                    .border_color(color(p.border))
                    .text_sm()
                    .child(dot_of(p.waiting))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(color(p.muted))
                            .child(format!("The agent wrote the ticket “{}”.", b.title)),
                    )
                    .child(
                        Button::new("review-ticket")
                            .small()
                            .primary()
                            .label("Review…")
                            .on_click(cx.listener(move |this, _, window, cx| this.review_brief(id, window, cx))),
                    ),
            )
        });
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .children(ticket)
            .children(tabs)
            .child(div().flex_1().min_h_0().child(body))
            .children(ended.map(|(id, status, text)| {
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
            }))
    }
}

/// What a lane's row shows on its right: its pull request or issue, and how many files changed.
fn lane_note(lane: &LaneInfo, vcs: Option<&devbench_proto::vcs::VcsState>) -> Option<String> {
    if brief::waiting(lane.brief.as_ref(), lane.brief_approved) {
        return Some("ticket to review".into());
    }
    let reference = match (&lane.pr, lane.issue) {
        (Some(pr), _) if pr.checks.failed > 0 => Some(format!("PR #{} · {} failed", pr.number, pr.checks.failed)),
        (Some(pr), _) if pr.checks.pending > 0 => Some(format!("PR #{} · running", pr.number)),
        (Some(pr), _) => Some(format!("PR #{}", pr.number)),
        (None, Some(issue)) => Some(format!("#{issue}")),
        (None, None) => None,
    };
    let changed = vcs.map_or(0, |v| v.files.len());
    match (reference, changed) {
        (Some(r), 0) => Some(r),
        (Some(r), n) => Some(format!("{r} · {n}")),
        (None, 0) => None,
        (None, n) => Some(n.to_string()),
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
            .on_action(cx.listener(|this, _: &OpenPalette, window, cx| this.palette(window, cx)))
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
