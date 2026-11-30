//! The issue tracker: the issues of every known repository with a GitHub remote, filtered here
//! by state, repository, label, "mine" and text without asking GitHub again; next to the list
//! the selected issue with its description, comments, pull requests and the lanes and sessions
//! working on it. Creating, commenting, closing and reopening go through devbenchd, under the
//! user's own GitHub account.

use std::time::{SystemTime, UNIX_EPOCH};

use devbench_proto::project::RepoInfo;
use devbench_proto::{IssueDetail, IssueInfo, IssueRef, IssueStates, NewIssue, RepoId, Request, Response, SessionId};
use gpui_kit::base::{Disableable as _, Selectable as _};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::text::TextView;
use gpui_kit::component::{IconName, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::app::Workspace;
use crate::daemon::{Daemon, DaemonEvent};
use crate::theme::{Look, Palette, color, size};

/// "Mine": everything, assigned to the signed-in user, or opened by them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mine {
    #[default]
    All,
    Assigned,
    Opened,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filter {
    pub repo: Option<RepoId>,
    pub label: Option<String>,
    pub mine: Mine,
    pub text: String,
}

/// Whether `issue` passes the filter. Text matches the title, a label or the number (with or
/// without `#`), ignoring case.
pub fn matches(issue: &IssueInfo, filter: &Filter, login: Option<&str>) -> bool {
    if filter.repo.is_some_and(|r| r != issue.repo) {
        return false;
    }
    if let Some(label) = &filter.label
        && !issue.labels.iter().any(|l| l == label)
    {
        return false;
    }
    match (filter.mine, login) {
        (Mine::All, _) => {}
        (_, None) => return false,
        (Mine::Assigned, Some(me)) if !issue.assignees.iter().any(|a| a.eq_ignore_ascii_case(me)) => return false,
        (Mine::Opened, Some(me)) if !issue.author.eq_ignore_ascii_case(me) => return false,
        _ => {}
    }
    let text = filter.text.trim().to_lowercase();
    if text.is_empty() {
        return true;
    }
    let number = text.trim_start_matches('#');
    issue.title.to_lowercase().contains(&text)
        || issue.labels.iter().any(|l| l.to_lowercase().contains(&text))
        || (!number.is_empty() && issue.number.to_string().starts_with(number))
}

/// Every label in the list, sorted, for the label filter.
pub fn labels(issues: &[IssueInfo]) -> Vec<String> {
    let mut all: Vec<String> = issues.iter().flat_map(|i| i.labels.iter().cloned()).collect();
    all.sort_by_key(|l| l.to_lowercase());
    all.dedup();
    all
}

/// Seconds since 1970 of an ISO 8601 time as GitHub writes it (`2026-11-30T12:34:56Z`).
pub fn parse_time(iso: &str) -> Option<u64> {
    let (date, time) = iso.trim_end_matches('Z').split_once('T')?;
    let mut d = date.split('-').map(|p| p.parse::<i64>());
    let (y, m, day) = (d.next()?.ok()?, d.next()?.ok()?, d.next()?.ok()?);
    let mut t = time.split(['.', '+']).next()?.split(':').map(|p| p.parse::<i64>());
    let (hh, mm, ss) = (t.next()?.ok()?, t.next()?.ok()?, t.next().and_then(Result::ok).unwrap_or(0));
    // Days from 1970-01-01 to the date (Howard Hinnant's days_from_civil).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days * 86_400 + hh * 3600 + mm * 60 + ss).ok()
}

/// How long ago, short: "now", "5m", "3h", "2d", "4w", "3mo", "2y".
pub fn age(iso: &str, now: u64) -> String {
    let Some(then) = parse_time(iso) else { return String::new() };
    let s = now.saturating_sub(then);
    match s {
        0..60 => "now".into(),
        60..3600 => format!("{}m", s / 60),
        3600..86_400 => format!("{}h", s / 3600),
        86_400..1_209_600 => format!("{}d", s / 86_400),
        1_209_600..5_184_000 => format!("{}w", s / 604_800),
        5_184_000..31_536_000 => format!("{}mo", s / 2_592_000),
        _ => format!("{}y", s / 31_536_000),
    }
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

pub struct IssuesView {
    daemon: Entity<Daemon>,
    workspace: WeakEntity<Workspace>,
    issues: Vec<IssueInfo>,
    login: Option<String>,
    failed: Vec<(RepoId, String)>,
    loading: bool,
    error: Option<String>,
    states: IssueStates,
    filter: Filter,
    search: Entity<InputState>,
    selected: Option<IssueRef>,
    detail: Option<IssueDetail>,
    detail_error: Option<String>,
    comment: Entity<TextareaState>,
    busy: bool,
    _subscriptions: Vec<Subscription>,
}

impl IssuesView {
    pub fn new(
        daemon: Entity<Daemon>,
        workspace: WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Filter by title, label or number"));
        let comment = cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 10).placeholder("Write a comment"));
        let subscriptions = vec![
            cx.subscribe(&search, |this, input, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    this.filter.text = input.read(cx).value().to_string();
                    cx.notify();
                }
            }),
            cx.subscribe(&daemon, |this, _, event: &DaemonEvent, cx| {
                if let DaemonEvent::IssueUpdated(info) = event {
                    this.updated((**info).clone(), cx);
                }
            }),
            cx.observe(&daemon, |_, _, cx| cx.notify()),
        ];
        let mut view = IssuesView {
            daemon,
            workspace,
            issues: Vec::new(),
            login: None,
            failed: Vec::new(),
            loading: false,
            error: None,
            states: IssueStates::Open,
            filter: Filter::default(),
            search,
            selected: None,
            detail: None,
            detail_error: None,
            comment,
            busy: false,
            _subscriptions: subscriptions,
        };
        view.load(false, cx);
        view
    }

    /// Asks devbenchd for the list; `refresh` makes it ask GitHub now.
    pub fn load(&mut self, refresh: bool, cx: &mut Context<Self>) {
        self.loading = true;
        self.error = None;
        cx.notify();
        let task = self.daemon.read(cx).request(Request::IssueList { repo: None, state: self.states, refresh }, cx);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(Response::IssueList(list)) => {
                        this.issues = list.issues;
                        this.login = list.login;
                        this.failed = list.failed;
                    }
                    Ok(other) => this.error = Some(format!("devbenchd answered {other:?}")),
                    Err(e) => this.error = Some(format!("{e:#}")),
                }
                cx.notify();
            })
        })
        .detach();
    }

    fn updated(&mut self, info: IssueInfo, cx: &mut Context<Self>) {
        let wanted = match self.states {
            IssueStates::Open => info.open,
            IssueStates::Closed => !info.open,
            IssueStates::All => true,
        };
        let key = (info.repo, info.number);
        self.issues.retain(|i| (i.repo, i.number) != key);
        if wanted {
            self.issues.insert(0, info.clone());
        }
        if let Some(detail) = &mut self.detail
            && (detail.issue.repo, detail.issue.number) == key
        {
            detail.issue = info;
        }
        cx.notify();
    }

    fn set_states(&mut self, states: IssueStates, cx: &mut Context<Self>) {
        if self.states != states {
            self.states = states;
            self.load(false, cx);
        }
    }

    pub fn select(&mut self, issue: IssueRef, cx: &mut Context<Self>) {
        self.selected = Some(issue);
        self.detail = None;
        self.load_detail(false, cx);
    }

    fn load_detail(&mut self, refresh: bool, cx: &mut Context<Self>) {
        let Some(issue) = self.selected else { return };
        self.detail_error = None;
        cx.notify();
        let task = self.daemon.read(cx).request(Request::IssueView { issue, refresh }, cx);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                if this.selected != Some(issue) {
                    return;
                }
                match result {
                    Ok(Response::Issue(detail)) => this.detail = Some(*detail),
                    Ok(other) => this.detail_error = Some(format!("devbenchd answered {other:?}")),
                    Err(e) => this.detail_error = Some(format!("{e:#}")),
                }
                cx.notify();
            })
        })
        .detach();
    }

    /// Sends a change of the selected issue; its answer is the issue as it is now.
    fn change(&mut self, request: Request, done: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        cx.notify();
        let task = self.daemon.read(cx).request(request, cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(Response::Issue(detail)) => {
                        this.updated(detail.issue.clone(), cx);
                        this.detail = Some(*detail);
                        if done == "comment" {
                            this.comment.update(cx, |c, cx| c.set_value("", window, cx));
                        }
                    }
                    Ok(_) => this.load_detail(true, cx),
                    Err(e) => window.push_notification(Notification::error(format!("{e:#}")), cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn set_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(issue) = self.selected else { return };
        self.change(Request::IssueSetOpen { issue, open }, "state", window, cx);
    }

    fn send_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(issue) = self.selected else { return };
        let body = self.comment.read(cx).value().trim().to_string();
        if body.is_empty() {
            return;
        }
        self.change(Request::IssueComment { issue, body }, "comment", window, cx);
    }

    fn attach(&mut self, session: SessionId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(issue) = self.selected else { return };
        let task = self.daemon.read(cx).request(Request::SessionIssue { session, issue: Some(issue) }, cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| match result {
                Ok(_) => this.load_detail(true, cx),
                Err(e) => window.push_notification(Notification::error(format!("{e:#}")), cx),
            })
            .ok();
        })
        .detach();
    }

    fn new_issue(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let repos: Vec<RepoInfo> = self.daemon.read(cx).repos.iter().filter(|r| r.github.is_some()).cloned().collect();
        if repos.is_empty() {
            window.push_notification(Notification::error("No repository with a GitHub remote is added yet."), cx);
            return;
        }
        let (daemon, issues) = (self.daemon.clone(), cx.entity().downgrade());
        let repo = self.filter.repo.or_else(|| repos.first().map(|r| r.id));
        let form = cx.new(|cx| NewIssueForm::new(daemon, issues, repos, repo, window, cx));
        let first = std::cell::Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if first.replace(false) {
                let input = form.read(cx).title.clone();
                input.update(cx, |input, cx| input.focus(window, cx));
            }
            dialog.title("New issue").w(px(600.)).child(form.clone())
        });
    }

    fn repo_name(&self, repo: RepoId, cx: &App) -> String {
        self.daemon.read(cx).repos.iter().find(|r| r.id == repo).map_or_else(String::new, |r| r.name.clone())
    }

    fn toolbar(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let state_button = |id: &'static str, text: &'static str, states: IssueStates, cx: &mut Context<Self>| {
            Button::new(id)
                .xsmall()
                .ghost()
                .selected(self.states == states)
                .label(text)
                .on_click(cx.listener(move |this, _, _, cx| this.set_states(states, cx)))
        };
        let mine_button = |id: &'static str, text: &'static str, mine: Mine, cx: &mut Context<Self>| {
            Button::new(id).xsmall().ghost().selected(self.filter.mine == mine).label(text).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.filter.mine = mine;
                    cx.notify();
                },
            ))
        };
        let all_labels = labels(&self.issues);
        let label_text = self.filter.label.clone().unwrap_or_else(|| "Any label".into());
        let this = cx.entity().downgrade();
        let label_menu = Button::new("label").xsmall().ghost().label(label_text).dropdown_menu(move |menu, _, _| {
            let pick = |label: Option<String>| {
                let this = this.clone();
                move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                    this.update(cx, |v, cx| {
                        v.filter.label = label.clone();
                        cx.notify();
                    })
                    .ok();
                }
            };
            let mut menu = menu.item(PopupMenuItem::new("Any label").on_click(pick(None)));
            for l in &all_labels {
                menu = menu.item(PopupMenuItem::new(l.clone()).on_click(pick(Some(l.clone()))));
            }
            menu
        });
        let repos: Vec<(RepoId, String)> =
            self.daemon.read(cx).repos.iter().filter(|r| r.github.is_some()).map(|r| (r.id, r.name.clone())).collect();
        let repo_text = self.filter.repo.map_or_else(|| "All repositories".to_string(), |r| self.repo_name(r, cx));
        let this = cx.entity().downgrade();
        let repo_menu = (repos.len() > 1).then(|| {
            Button::new("repo").xsmall().ghost().label(repo_text).dropdown_menu(move |menu, _, _| {
                let pick = |repo: Option<RepoId>| {
                    let this = this.clone();
                    move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                        this.update(cx, |v, cx| {
                            v.filter.repo = repo;
                            cx.notify();
                        })
                        .ok();
                    }
                };
                let mut menu = menu.item(PopupMenuItem::new("All repositories").on_click(pick(None)));
                for (id, name) in &repos {
                    menu = menu.item(PopupMenuItem::new(name.clone()).on_click(pick(Some(*id))));
                }
                menu
            })
        });
        v_flex()
            .gap_2()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(color(p.border))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.search).small().cleanable(true)))
                    .child(
                        Button::new("refresh")
                            .xsmall()
                            .ghost()
                            .icon(IconName::RefreshCw)
                            .tooltip("Ask GitHub again")
                            .disabled(self.loading)
                            .on_click(cx.listener(|this, _, _, cx| this.load(true, cx))),
                    )
                    .child(
                        Button::new("new-issue")
                            .xsmall()
                            .primary()
                            .label("New issue")
                            .on_click(cx.listener(|this, _, window, cx| this.new_issue(window, cx))),
                    ),
            )
            .child(
                h_flex()
                    .gap_1()
                    .flex_wrap()
                    .child(state_button("open", "Open", IssueStates::Open, cx))
                    .child(state_button("closed", "Closed", IssueStates::Closed, cx))
                    .child(state_button("all", "All", IssueStates::All, cx))
                    .child(div().w(px(8.)))
                    .child(mine_button("mine-all", "Everyone", Mine::All, cx))
                    .child(mine_button("mine-assigned", "Assigned to me", Mine::Assigned, cx))
                    .child(mine_button("mine-opened", "Opened by me", Mine::Opened, cx))
                    .child(div().w(px(8.)))
                    .child(label_menu)
                    .children(repo_menu),
            )
    }

    fn list(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let login = self.login.as_deref();
        let now = now();
        let many_repos = self.daemon.read(cx).repos.iter().filter(|r| r.github.is_some()).count() > 1;
        let shown: Vec<&IssueInfo> = self.issues.iter().filter(|i| matches(i, &self.filter, login)).collect();
        let empty = shown.is_empty();
        let rows: Vec<AnyElement> = shown
            .into_iter()
            .map(|issue| {
                let key = IssueRef { repo: issue.repo, number: issue.number };
                let selected = self.selected == Some(key);
                let worked_on = !issue.sessions.is_empty() || !issue.lanes.is_empty();
                let mut meta = Vec::new();
                if many_repos {
                    meta.push(self.repo_name(issue.repo, cx));
                }
                if !issue.labels.is_empty() {
                    meta.push(issue.labels.join(", "));
                }
                if !issue.assignees.is_empty() {
                    meta.push(issue.assignees.join(", "));
                }
                v_flex()
                    .id(("issue", issue.repo * 1_000_000 + issue.number))
                    .px_3()
                    .py_2()
                    .gap_0p5()
                    .border_b_1()
                    .border_color(color(p.border))
                    .cursor_pointer()
                    .when(selected, |d| d.bg(color(p.active)))
                    .when(!selected, |d| d.hover(|d| d.bg(color(p.hover))))
                    .child(
                        h_flex()
                            .gap_2()
                            .text_sm()
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font_family(Look::get(cx).fonts.mono.clone())
                                    .text_xs()
                                    .text_color(color(p.faint))
                                    .child(format!("#{}", issue.number)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(color(if issue.open { p.text } else { p.muted }))
                                    .child(issue.title.clone()),
                            )
                            .when(worked_on, |d| {
                                d.child(div().size(size::DOT).flex_shrink_0().rounded_full().bg(color(p.working)))
                            })
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_xs()
                                    .text_color(color(p.faint))
                                    .child(age(&issue.updated, now)),
                            ),
                    )
                    .when(!meta.is_empty(), |d| {
                        d.child(
                            div().pl(px(40.)).text_xs().truncate().text_color(color(p.faint)).child(meta.join(" · ")),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.select(key, cx)))
                    .into_any_element()
            })
            .collect();
        v_flex()
            .id("issue-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .children(rows)
            .children(self.error.clone().map(|e| div().p_3().text_xs().text_color(color(p.danger)).child(e)))
            .children(self.failed.iter().map(|(repo, why)| {
                div()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(color(p.danger))
                    .child(format!("{}: {why}", self.repo_name(*repo, cx)))
            }))
            .when(empty && self.error.is_none(), |d| {
                d.child(div().p_3().text_xs().text_color(color(p.faint)).child(if self.loading {
                    "Loading issues …"
                } else {
                    "No issues match."
                }))
            })
    }

    fn detail(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let Some(detail) = &self.detail else {
            let text = if let Some(e) = &self.detail_error {
                e.clone()
            } else if self.selected.is_some() {
                "Loading …".into()
            } else {
                "Pick an issue on the left.".into()
            };
            return v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .text_sm()
                .text_color(color(p.faint))
                .child(text)
                .into_any_element();
        };
        let issue = &detail.issue;
        let now = now();
        let key = IssueRef { repo: issue.repo, number: issue.number };
        let open = issue.open;
        let url = issue.url.clone();
        let workspace = self.workspace.clone();
        let sessions: Vec<(SessionId, String)> = self
            .daemon
            .read(cx)
            .sessions
            .iter()
            .filter(|s| s.status.is_live() && s.lane.is_none() && !issue.sessions.contains(&s.id))
            .map(|s| (s.id, s.title.clone()))
            .collect();
        let lanes: Vec<(u64, String, Option<SessionId>)> = issue
            .lanes
            .iter()
            .filter_map(|id| {
                self.daemon.read(cx).lanes.iter().find(|l| l.id == *id).map(|l| (l.id, l.title.clone(), l.session))
            })
            .collect();
        let working: Vec<(SessionId, String)> = issue
            .sessions
            .iter()
            .filter_map(|id| self.daemon.read(cx).session(*id).map(|s| (*id, s.title.clone())))
            .collect();
        let this = cx.entity().downgrade();
        let mut meta = vec![format!("{} opened {}", issue.author, age(&issue.created, now))];
        if !issue.labels.is_empty() {
            meta.push(format!("Labels: {}", issue.labels.join(", ")));
        }
        if !issue.assignees.is_empty() {
            meta.push(format!("Assigned: {}", issue.assignees.join(", ")));
        }
        v_flex()
            .id("issue-detail")
            .size_full()
            .overflow_y_scroll()
            .px_5()
            .py_4()
            .gap_4()
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_start()
                            .child(div().flex_1().text_lg().font_weight(FontWeight::MEDIUM).child(issue.title.clone()))
                            .child(
                                div()
                                    .pt_1()
                                    .font_family(Look::get(cx).fonts.mono.clone())
                                    .text_sm()
                                    .text_color(color(p.faint))
                                    .child(format!("#{}", issue.number)),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .text_xs()
                            .text_color(color(p.muted))
                            .child(div().size(size::DOT).rounded_full().bg(color(if open { p.done } else { p.ended })))
                            .child(if open { "Open" } else { "Closed" })
                            .child(div().text_color(color(p.faint)).child(meta.join(" · "))),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(Button::new("lane-from-issue").small().primary().label("New lane").on_click(cx.listener(
                        move |_, _, window, cx| {
                            workspace.update(cx, |w, cx| w.new_lane_for_issue(key.repo, key.number, window, cx)).ok();
                        },
                    )))
                    .when(!sessions.is_empty(), |d| {
                        d.child(Button::new("attach").small().ghost().label("Attach to session").dropdown_menu(
                            move |menu, _, _| {
                                let mut menu = menu;
                                for (id, title) in &sessions {
                                    let (this, id) = (this.clone(), *id);
                                    menu =
                                        menu.item(PopupMenuItem::new(title.clone()).on_click(move |_, window, cx| {
                                            this.update(cx, |v, cx| v.attach(id, window, cx)).ok();
                                        }));
                                }
                                menu
                            },
                        ))
                    })
                    .child(
                        Button::new("open-close")
                            .small()
                            .ghost()
                            .label(if open { "Close issue" } else { "Reopen" })
                            .disabled(self.busy)
                            .on_click(cx.listener(move |this, _, window, cx| this.set_open(!open, window, cx))),
                    )
                    .child(
                        Button::new("on-github")
                            .small()
                            .ghost()
                            .icon(IconName::ExternalLink)
                            .label("GitHub")
                            .on_click(move |_, _, cx| cx.open_url(&url)),
                    ),
            )
            .when(!working.is_empty() || !detail.prs.is_empty() || !lanes.is_empty(), |d| {
                let workspace = self.workspace.clone();
                let lane_workspace = self.workspace.clone();
                d.child(
                    v_flex()
                        .gap_1()
                        .text_sm()
                        .children(lanes.into_iter().map(move |(id, title, session)| {
                            let workspace = lane_workspace.clone();
                            h_flex()
                                .id(("issue-lane", id))
                                .gap_2()
                                .cursor_pointer()
                                .child(div().size(size::DOT).rounded_full().bg(color(p.working)))
                                .child(div().text_color(color(p.muted)).child(format!("Lane “{title}” works on it")))
                                .on_click(move |_, window, cx| {
                                    if let Some(session) = session {
                                        workspace.update(cx, |w, cx| w.open(session, window, cx)).ok();
                                    }
                                })
                        }))
                        .children(working.into_iter().map(|(id, title)| {
                            let workspace = workspace.clone();
                            h_flex()
                                .id(("working", id))
                                .gap_2()
                                .cursor_pointer()
                                .child(div().size(size::DOT).rounded_full().bg(color(p.working)))
                                .child(div().text_color(color(p.muted)).child(format!("Session “{title}” works on it")))
                                .on_click(move |_, window, cx| {
                                    workspace.update(cx, |w, cx| w.open(id, window, cx)).ok();
                                })
                        }))
                        .children(detail.prs.iter().map(|pr| {
                            let url = pr.url.clone();
                            div()
                                .id(("issue-pr", pr.number))
                                .text_color(color(p.muted))
                                .cursor_pointer()
                                .hover(|d| d.underline())
                                .child(format!("Pull request #{}", pr.number))
                                .on_click(move |_, _, cx| cx.open_url(&url))
                        })),
                )
            })
            .child(div().text_sm().child(if issue.body.trim().is_empty() {
                div().text_color(color(p.faint)).child("No description.").into_any_element()
            } else {
                TextView::markdown(("issue-body", issue.number), issue.body.clone()).into_any_element()
            }))
            .children(detail.comments.iter().enumerate().map(|(n, c)| {
                v_flex()
                    .gap_1()
                    .pt_3()
                    .border_t_1()
                    .border_color(color(p.border))
                    .child(div().text_xs().text_color(color(p.faint)).child(format!(
                        "{} · {}",
                        c.author,
                        age(&c.created, now)
                    )))
                    .child(div().text_sm().child(TextView::markdown(("comment", n), c.body.clone())))
            }))
            .child(
                v_flex()
                    .gap_2()
                    .pt_3()
                    .border_t_1()
                    .border_color(color(p.border))
                    .child(Textarea::new(&self.comment).small())
                    .child(
                        h_flex().justify_end().child(
                            Button::new("comment")
                                .small()
                                .primary()
                                .label("Comment")
                                .disabled(self.busy)
                                .on_click(cx.listener(|this, _, window, cx| this.send_comment(window, cx))),
                        ),
                    ),
            )
            .into_any_element()
    }
}

impl Render for IssuesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Look::get(cx).palette.clone();
        h_flex()
            .size_full()
            .child(
                v_flex()
                    .w(relative(0.45))
                    .min_w(px(320.))
                    .h_full()
                    .border_r_1()
                    .border_color(color(p.border))
                    .child(self.toolbar(&p, cx))
                    .child(self.list(&p, cx)),
            )
            .child(div().flex_1().min_w_0().h_full().child(self.detail(&p, cx)))
    }
}

/// Writes a new issue.
pub struct NewIssueForm {
    daemon: Entity<Daemon>,
    issues: WeakEntity<IssuesView>,
    repos: Vec<RepoInfo>,
    repo: Option<RepoId>,
    pub title: Entity<InputState>,
    body: Entity<TextareaState>,
    busy: bool,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl NewIssueForm {
    fn new(
        daemon: Entity<Daemon>,
        issues: WeakEntity<IssuesView>,
        repos: Vec<RepoInfo>,
        repo: Option<RepoId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let title = cx.new(|cx| InputState::new(window, cx).placeholder("Title"));
        let body = cx.new(|cx| TextareaState::new(window, cx).auto_grow(6, 16).placeholder("Description (Markdown)"));
        let sub = cx.subscribe_in(&title, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.submit(window, cx);
            }
        });
        NewIssueForm { daemon, issues, repos, repo, title, body, busy: false, error: None, _subscriptions: vec![sub] }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let title = self.title.read(cx).value().trim().to_string();
        let Some(repo) = self.repo else {
            self.error = Some("Choose the repository.".into());
            cx.notify();
            return;
        };
        if title.is_empty() {
            self.error = Some("An issue needs a title.".into());
            cx.notify();
            return;
        }
        let body = self.body.read(cx).value().to_string();
        self.busy = true;
        self.error = None;
        cx.notify();
        let request = Request::IssueCreate(NewIssue { repo, title, body, labels: Vec::new(), assignees: Vec::new() });
        let task = self.daemon.read(cx).request(request, cx);
        let issues = self.issues.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(Response::Issue(detail)) => {
                        window.close_dialog(cx);
                        let key = IssueRef { repo: detail.issue.repo, number: detail.issue.number };
                        issues
                            .update(cx, |v, cx| {
                                v.updated(detail.issue.clone(), cx);
                                v.select(key, cx);
                            })
                            .ok();
                    }
                    Ok(other) => this.error = Some(format!("devbenchd answered {other:?}")),
                    Err(e) => this.error = Some(format!("{e:#}")),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Render for NewIssueForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Look::get(cx).palette.clone();
        let repo_buttons = self.repos.iter().map(|r| {
            let id = r.id;
            Button::new(("issue-repo", id))
                .small()
                .ghost()
                .selected(self.repo == Some(id))
                .label(r.name.clone())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.repo = Some(id);
                    cx.notify();
                }))
        });
        v_flex()
            .gap_3()
            .text_sm()
            .when(self.repos.len() > 1, |d| d.child(h_flex().flex_wrap().gap_1().children(repo_buttons)))
            .child(Input::new(&self.title).small())
            .child(Textarea::new(&self.body).small())
            .child(
                div()
                    .text_xs()
                    .text_color(color(p.faint))
                    .child("Created on GitHub under your account, through devbenchd."),
            )
            .children(self.error.clone().map(|e| div().text_xs().text_color(color(p.danger)).child(e)))
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("cancel")
                            .small()
                            .ghost()
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("create")
                            .small()
                            .primary()
                            .label(if self.busy { "Creating…" } else { "Create issue" })
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Filter, Mine, age, labels, matches, parse_time};
    use devbench_proto::IssueInfo;

    fn issue(number: u64, title: &str, labels: &[&str], assignees: &[&str], author: &str) -> IssueInfo {
        IssueInfo {
            repo: 1,
            number,
            title: title.into(),
            body: String::new(),
            url: String::new(),
            open: true,
            labels: labels.iter().map(|s| s.to_string()).collect(),
            assignees: assignees.iter().map(|s| s.to_string()).collect(),
            author: author.into(),
            created: String::new(),
            updated: String::new(),
            lanes: Vec::new(),
            sessions: Vec::new(),
        }
    }

    #[test]
    fn text_matches_title_label_and_number() {
        let i = issue(42, "Terminal looks chopped", &["ui", "bug"], &[], "alice");
        let f = |text: &str| Filter { text: text.into(), ..Filter::default() };
        assert!(matches(&i, &f(""), None));
        assert!(matches(&i, &f("chopped"), None));
        assert!(matches(&i, &f("BUG"), None));
        assert!(matches(&i, &f("#42"), None));
        assert!(matches(&i, &f("4"), None));
        assert!(!matches(&i, &f("sandbox"), None));
    }

    #[test]
    fn label_repo_and_mine_narrow_the_list() {
        let i = issue(1, "x", &["ui"], &["Bob"], "alice");
        assert!(matches(&i, &Filter { label: Some("ui".into()), ..Filter::default() }, None));
        assert!(!matches(&i, &Filter { label: Some("bug".into()), ..Filter::default() }, None));
        assert!(!matches(&i, &Filter { repo: Some(2), ..Filter::default() }, None));
        let assigned = Filter { mine: Mine::Assigned, ..Filter::default() };
        assert!(matches(&i, &assigned, Some("bob")));
        assert!(!matches(&i, &assigned, Some("alice")));
        assert!(!matches(&i, &assigned, None), "without a login nothing is mine");
        let opened = Filter { mine: Mine::Opened, ..Filter::default() };
        assert!(matches(&i, &opened, Some("Alice")));
    }

    #[test]
    fn labels_are_listed_once_in_order() {
        let list = [issue(1, "a", &["ui", "bug"], &[], ""), issue(2, "b", &["Bug", "ui"], &[], "")];
        assert_eq!(labels(&list), ["bug", "Bug", "ui"]);
    }

    #[test]
    fn github_times_and_ages() {
        assert_eq!(parse_time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_time("2026-11-30T12:00:00Z"), Some(1_796_040_000));
        assert_eq!(parse_time("2024-02-29T00:00:01.5Z"), Some(1_709_164_801));
        assert_eq!(parse_time("garbage"), None);
        let now = parse_time("2026-11-30T12:00:00Z").unwrap();
        assert_eq!(age("2026-11-30T11:59:30Z", now), "now");
        assert_eq!(age("2026-11-30T11:55:00Z", now), "5m");
        assert_eq!(age("2026-11-30T09:00:00Z", now), "3h");
        assert_eq!(age("2026-11-28T12:00:00Z", now), "2d");
        assert_eq!(age("2026-11-02T12:00:00Z", now), "4w");
        assert_eq!(age("2026-08-30T12:00:00Z", now), "3mo");
        assert_eq!(age("2024-11-30T12:00:00Z", now), "2y");
        assert_eq!(age("", now), "");
    }
}
