//! Pull requests of every known repository with a GitHub remote, grouped into "mine", "review
//! requested from me" and "others", filtered in the app; next to the list the selected one with
//! its conversation, checks and changed files, and the user's actions on it. Everything goes
//! through devbenchd under the user's own account; merging is the user's alone.

use devbench_proto::{
    CheckState, HandOff, Mergeable, PrAction, PrDetail, PrInfo, PrRef, PrTask, RepoId, Request, Response,
    ReviewDecision, SessionId,
};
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
use crate::changes::render_file;
use crate::daemon::{Daemon, DaemonEvent};
use crate::issues::{age, now};
use crate::theme::{Look, Palette, color, size};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    Mine,
    ReviewRequested,
    Others,
}

impl Group {
    pub fn title(self) -> &'static str {
        match self {
            Group::Mine => "Mine",
            Group::ReviewRequested => "Review requested from me",
            Group::Others => "Others",
        }
    }
}

pub fn group(pr: &PrInfo, login: Option<&str>) -> Group {
    match login {
        Some(me) if pr.author.eq_ignore_ascii_case(me) => Group::Mine,
        Some(me) if pr.review_requests.iter().any(|r| r.eq_ignore_ascii_case(me)) => Group::ReviewRequested,
        _ => Group::Others,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DraftFilter {
    #[default]
    All,
    Ready,
    Draft,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CheckFilter {
    #[default]
    All,
    Failing,
    Running,
    Passing,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filter {
    pub repo: Option<RepoId>,
    pub draft: DraftFilter,
    pub checks: CheckFilter,
    pub text: String,
}

pub fn matches(pr: &PrInfo, f: &Filter) -> bool {
    if f.repo.is_some_and(|r| r != pr.repo) {
        return false;
    }
    match f.draft {
        DraftFilter::Ready if pr.draft => return false,
        DraftFilter::Draft if !pr.draft => return false,
        _ => {}
    }
    let c = &pr.checks;
    match f.checks {
        CheckFilter::Failing if c.failed == 0 => return false,
        CheckFilter::Running if c.pending == 0 => return false,
        CheckFilter::Passing if c.failed > 0 || c.pending > 0 || c.passed == 0 => return false,
        _ => {}
    }
    let text = f.text.trim().to_lowercase();
    if text.is_empty() {
        return true;
    }
    let number = text.trim_start_matches('#');
    pr.title.to_lowercase().contains(&text)
        || pr.head.to_lowercase().contains(&text)
        || pr.author.to_lowercase().contains(&text)
        || (!number.is_empty() && pr.number.to_string().starts_with(number))
}

/// What can be handed to an agent for this pull request, in the order the menu shows it.
pub fn hand_tasks(pr: &PrInfo, has_comments: bool) -> Vec<(PrTask, &'static str)> {
    let mut tasks = vec![(PrTask::Checkout, "Check out in a lane")];
    if pr.checks.failed > 0 {
        tasks.push((PrTask::FixCi, "Fix the failing checks"));
    }
    if has_comments || pr.review == Some(ReviewDecision::ChangesRequested) {
        tasks.push((PrTask::AddressComments, "Work through the review comments"));
    }
    if pr.mergeable == Mergeable::Conflicting || pr.behind {
        tasks.push((PrTask::ResolveConflicts, "Resolve conflicts with the base"));
    }
    tasks.push((PrTask::Question, "Ask about it"));
    tasks
}

/// Whether squash-merge is offered: ready, every check passed, no conflict.
pub fn can_merge(pr: &PrInfo) -> bool {
    !pr.draft && pr.checks.failed == 0 && pr.checks.pending == 0 && pr.mergeable == Mergeable::Mergeable
}

/// The review state in words, if there is one.
pub fn review_text(review: Option<ReviewDecision>) -> Option<&'static str> {
    review.map(|r| match r {
        ReviewDecision::Approved => "approved",
        ReviewDecision::ChangesRequested => "changes requested",
        ReviewDecision::ReviewRequired => "review required",
    })
}

/// The checks in words: "3 passed", "1 failed · 2 running".
pub fn checks_text(pr: &PrInfo) -> Option<String> {
    let c = &pr.checks;
    let mut parts = Vec::new();
    if c.failed > 0 {
        parts.push(format!("{} failed", c.failed));
    }
    if c.pending > 0 {
        parts.push(format!("{} running", c.pending));
    }
    if c.failed == 0 && c.pending == 0 && c.passed > 0 {
        parts.push(format!("{} passed", c.passed));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Conversation,
    Checks,
    Files,
}

pub struct PullsView {
    daemon: Entity<Daemon>,
    workspace: WeakEntity<Workspace>,
    prs: Vec<PrInfo>,
    login: Option<String>,
    failed: Vec<(RepoId, String)>,
    loading: bool,
    error: Option<String>,
    filter: Filter,
    search: Entity<InputState>,
    selected: Option<PrRef>,
    detail: Option<PrDetail>,
    detail_error: Option<String>,
    tab: Tab,
    file: Option<String>,
    comment: Entity<TextareaState>,
    /// The line comment the next comment answers, with what to show for it.
    reply_to: Option<(u64, String)>,
    busy: bool,
    _subscriptions: Vec<Subscription>,
}

impl PullsView {
    pub fn new(
        daemon: Entity<Daemon>,
        workspace: WeakEntity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Filter by title, branch, author or number"));
        let comment = cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 10).placeholder("Write a comment"));
        let subscriptions = vec![
            cx.subscribe(&search, |this, input, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    this.filter.text = input.read(cx).value().to_string();
                    cx.notify();
                }
            }),
            cx.subscribe(&daemon, |this, _, event: &DaemonEvent, cx| match event {
                DaemonEvent::PrUpdated(info) => this.updated((**info).clone(), cx),
                DaemonEvent::PrClosed(pr) => {
                    this.prs.retain(|p| (p.repo, p.number) != (pr.repo, pr.number));
                    cx.notify();
                }
                _ => {}
            }),
            cx.observe(&daemon, |_, _, cx| cx.notify()),
        ];
        let mut view = PullsView {
            daemon,
            workspace,
            prs: Vec::new(),
            login: None,
            failed: Vec::new(),
            loading: false,
            error: None,
            filter: Filter::default(),
            search,
            selected: None,
            detail: None,
            detail_error: None,
            tab: Tab::Conversation,
            file: None,
            comment,
            reply_to: None,
            busy: false,
            _subscriptions: subscriptions,
        };
        view.load(false, cx);
        view
    }

    pub fn load(&mut self, refresh: bool, cx: &mut Context<Self>) {
        self.loading = true;
        self.error = None;
        cx.notify();
        let task = self.daemon.read(cx).request(Request::PrList { repo: None, refresh }, cx);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(Response::Prs(list)) => {
                        this.prs = list.prs;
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

    fn updated(&mut self, info: PrInfo, cx: &mut Context<Self>) {
        let key = (info.repo, info.number);
        match self.prs.iter_mut().find(|p| (p.repo, p.number) == key) {
            Some(p) => *p = info.clone(),
            None => self.prs.insert(0, info.clone()),
        }
        if let Some(d) = &mut self.detail
            && (d.pr.repo, d.pr.number) == key
        {
            d.pr = info;
        }
        cx.notify();
    }

    fn select(&mut self, pr: PrRef, cx: &mut Context<Self>) {
        self.selected = Some(pr);
        self.detail = None;
        self.file = None;
        self.reply_to = None;
        self.load_detail(cx);
    }

    fn load_detail(&mut self, cx: &mut Context<Self>) {
        let Some(pr) = self.selected else { return };
        self.detail_error = None;
        cx.notify();
        let task = self.daemon.read(cx).request(Request::PrView { pr }, cx);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                if this.selected != Some(pr) {
                    return;
                }
                match result {
                    Ok(Response::Pr(detail)) => {
                        if this.file.is_none() {
                            this.file = detail.files.first().map(|f| f.path.clone());
                        }
                        this.detail = Some(*detail);
                    }
                    Ok(other) => this.detail_error = Some(format!("devbenchd answered {other:?}")),
                    Err(e) => this.detail_error = Some(format!("{e:#}")),
                }
                cx.notify();
            })
        })
        .detach();
    }

    /// Sends a request whose answer is the pull request as it is now.
    fn change(
        &mut self,
        request: Request,
        after: fn(&mut Self, &mut Window, &mut Context<Self>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
                    Ok(Response::Pr(detail)) => {
                        this.updated(detail.pr.clone(), cx);
                        this.detail = Some(*detail);
                        after(this, window, cx);
                    }
                    Ok(Response::Message(text)) => window.push_notification(Notification::success(text), cx),
                    Ok(_) => this.load_detail(cx),
                    Err(e) => window.push_notification(Notification::error(format!("{e:#}")), cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn act(&mut self, action: PrAction, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pr) = self.selected else { return };
        let after: fn(&mut Self, &mut Window, &mut Context<Self>) =
            if action == PrAction::SquashMerge { Self::offer_lane_cleanup } else { |_, _, _| {} };
        self.change(Request::PrAction { pr, action }, after, window, cx);
    }

    /// After a merge the lane's work is on the base branch: offer to remove its worktree.
    fn offer_lane_cleanup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(lane) = self.detail.as_ref().and_then(|d| d.pr.lane) else { return };
        let title =
            self.daemon.read(cx).lanes.iter().find(|l| l.id == lane).map_or_else(String::new, |l| l.title.clone());
        let daemon = self.daemon.clone();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let daemon = daemon.clone();
            alert
                .title(format!("Merged. Remove the lane “{title}”?"))
                .description("Its worktree and branch are deleted; the merged commits are on the base branch.")
                .confirm()
                .ok_text("Remove lane")
                .on_ok(move |_, window, cx| {
                    let task = daemon.read(cx).request(Request::LaneRemove { lane, force: false }, cx);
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
                    true
                })
        });
    }

    /// Merging and closing cannot be taken back: ask first.
    fn confirm_act(&mut self, action: PrAction, window: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = &self.detail else { return };
        let (title, text, ok) = match action {
            PrAction::SquashMerge => (
                format!("Squash-merge #{} into {}?", detail.pr.number, detail.pr.base),
                "Its commits become one commit on the base branch.",
                "Squash and merge",
            ),
            _ => (format!("Close #{}?", detail.pr.number), "It can be reopened on GitHub.", "Close pull request"),
        };
        let this = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let this = this.clone();
            alert.title(title.clone()).description(text).confirm().ok_text(ok).on_ok(move |_, window, cx| {
                this.update(cx, |v, cx| v.act(action, window, cx)).ok();
                true
            })
        });
    }

    fn send_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pr) = self.selected else { return };
        let body = self.comment.read(cx).value().trim().to_string();
        if body.is_empty() {
            return;
        }
        let reply_to = self.reply_to.as_ref().map(|(id, _)| *id);
        self.change(
            Request::PrComment { pr, body, reply_to },
            |this, window, cx| {
                this.reply_to = None;
                this.comment.update(cx, |c, cx| c.set_value("", window, cx));
            },
            window,
            cx,
        );
    }

    /// Hands work on the pull request to an agent: devbenchd opens a lane or session and writes
    /// a prepared task into its input. The user reads it there and sends it.
    fn hand(&mut self, task: PrTask, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pr) = self.selected else { return };
        if self.busy {
            return;
        }
        self.busy = true;
        cx.notify();
        let task = self.daemon.read(cx).request(Request::PrHand { pr, task, runner: None }, cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(Response::HandOff(hand)) => this.handed(*hand, window, cx),
                    Ok(other) => {
                        window.push_notification(Notification::error(format!("devbenchd answered {other:?}")), cx)
                    }
                    Err(e) => window.push_notification(Notification::error(format!("{e:#}")), cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Opens the session the task went to, and shows the task: the agent's input folds a long
    /// paste into one line, so the user reads it here before sending it there.
    fn handed(&mut self, hand: HandOff, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(session) = hand.session {
            self.workspace.update(cx, |w, cx| w.open(session, window, cx)).ok();
        }
        let Some(text) = hand.text else {
            window.push_notification(Notification::success(hand.message), cx);
            return;
        };
        let message = hand.message.clone();
        window.open_dialog(cx, move |dialog, _, cx| {
            let p = Look::get(cx).palette.clone();
            dialog.title("Task for the agent").w(px(640.)).child(
                v_flex()
                    .gap_3()
                    .text_sm()
                    .child(div().text_xs().text_color(color(p.muted)).child(message.clone()))
                    .child(
                        div()
                            .id("handoff-text")
                            .max_h(px(360.))
                            .overflow_y_scroll()
                            .p_3()
                            .rounded(size::RADIUS)
                            .bg(color(p.raised))
                            .child(TextView::markdown("handoff", text.clone())),
                    )
                    .child(
                        div().text_xs().text_color(color(p.faint)).child(
                            "It is in the session's input, not sent. Check it there and press Enter to send it.",
                        ),
                    )
                    .child(
                        h_flex().justify_end().child(
                            Button::new("handoff-ok")
                                .small()
                                .primary()
                                .label("Go to the session")
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        ),
                    ),
            )
        });
    }

    fn watch(&mut self, session: SessionId, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pr) = self.selected else { return };
        self.change(Request::PrWatch { session, on, pr: Some(pr) }, |this, _, cx| this.load_detail(cx), window, cx);
    }

    fn repo_name(&self, repo: RepoId, cx: &App) -> String {
        self.daemon.read(cx).repos.iter().find(|r| r.id == repo).map_or_else(String::new, |r| r.name.clone())
    }

    fn toolbar(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let draft_button = |id: &'static str, text: &'static str, v: DraftFilter, cx: &mut Context<Self>| {
            Button::new(id).xsmall().ghost().selected(self.filter.draft == v).label(text).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.filter.draft = v;
                    cx.notify();
                },
            ))
        };
        let check_button = |id: &'static str, text: &'static str, v: CheckFilter, cx: &mut Context<Self>| {
            Button::new(id).xsmall().ghost().selected(self.filter.checks == v).label(text).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.filter.checks = v;
                    cx.notify();
                },
            ))
        };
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
                h_flex().gap_2().child(div().flex_1().child(Input::new(&self.search).small().cleanable(true))).child(
                    Button::new("refresh")
                        .xsmall()
                        .ghost()
                        .icon(IconName::RefreshCw)
                        .tooltip("Ask GitHub again")
                        .disabled(self.loading)
                        .on_click(cx.listener(|this, _, _, cx| this.load(true, cx))),
                ),
            )
            .child(
                h_flex()
                    .gap_1()
                    .flex_wrap()
                    .child(draft_button("draft-all", "All", DraftFilter::All, cx))
                    .child(draft_button("draft-ready", "Ready", DraftFilter::Ready, cx))
                    .child(draft_button("draft-draft", "Draft", DraftFilter::Draft, cx))
                    .child(div().w(px(8.)))
                    .child(check_button("checks-all", "Any checks", CheckFilter::All, cx))
                    .child(check_button("checks-failing", "Failing", CheckFilter::Failing, cx))
                    .child(check_button("checks-running", "Running", CheckFilter::Running, cx))
                    .child(check_button("checks-passing", "Passing", CheckFilter::Passing, cx))
                    .children(repo_menu),
            )
    }

    fn checks_dot(pr: &PrInfo, p: &Palette) -> Option<u32> {
        let c = &pr.checks;
        if c.failed > 0 {
            Some(p.danger)
        } else if c.pending > 0 {
            Some(p.working)
        } else if c.passed > 0 {
            Some(p.done)
        } else {
            None
        }
    }

    fn list(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let login = self.login.as_deref();
        let now = now();
        let many_repos = self.daemon.read(cx).repos.iter().filter(|r| r.github.is_some()).count() > 1;
        let mono = Look::get(cx).fonts.mono.clone();
        let mut shown: Vec<&PrInfo> = self.prs.iter().filter(|pr| matches(pr, &self.filter)).collect();
        shown.sort_by_key(|pr| group(pr, login));
        let empty = shown.is_empty();
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut last_group = None;
        for pr in shown {
            let g = group(pr, login);
            if last_group != Some(g) {
                last_group = Some(g);
                rows.push(
                    div().px_3().pt_3().pb_1().text_xs().text_color(color(p.muted)).child(g.title()).into_any_element(),
                );
            }
            let key = PrRef { repo: pr.repo, number: pr.number };
            let selected = self.selected == Some(key);
            let mut meta = Vec::new();
            if many_repos {
                meta.push(self.repo_name(pr.repo, cx));
            }
            meta.push(if pr.draft { "draft".to_string() } else { "ready".to_string() });
            if let Some(r) = review_text(pr.review) {
                meta.push(r.to_string());
            }
            if let Some(c) = checks_text(pr) {
                meta.push(c);
            }
            if pr.mergeable == Mergeable::Conflicting {
                meta.push("conflict".into());
            } else if pr.behind {
                meta.push("behind base".into());
            }
            meta.push(format!("+{} −{}", pr.additions, pr.deletions));
            if pr.lane.is_some() {
                meta.push("lane".into());
            }
            rows.push(
                v_flex()
                    .id(("pr", pr.repo * 1_000_000 + pr.number))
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
                                    .font_family(mono.clone())
                                    .text_xs()
                                    .text_color(color(p.faint))
                                    .child(format!("#{}", pr.number)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(color(if pr.draft { p.muted } else { p.text }))
                                    .child(pr.title.clone()),
                            )
                            .children(
                                Self::checks_dot(pr, p)
                                    .map(|c| div().size(size::DOT).flex_shrink_0().rounded_full().bg(color(c))),
                            )
                            .child(
                                div().flex_shrink_0().text_xs().text_color(color(p.faint)).child(age(&pr.updated, now)),
                            ),
                    )
                    .child(div().pl(px(40.)).text_xs().truncate().text_color(color(p.faint)).child(meta.join(" · ")))
                    .on_click(cx.listener(move |this, _, _, cx| this.select(key, cx)))
                    .into_any_element(),
            );
        }
        v_flex()
            .id("pr-list")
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
                    "Loading pull requests …"
                } else {
                    "No open pull requests match."
                }))
            })
    }

    fn actions(&self, detail: &PrDetail, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let pr = &detail.pr;
        let url = pr.url.clone();
        let draft = pr.draft;
        let mergeable = can_merge(pr);
        let lane_session =
            pr.lane.and_then(|id| self.daemon.read(cx).lanes.iter().find(|l| l.id == id).and_then(|l| l.session));
        let watching = lane_session.is_some_and(|s| pr.watchers.contains(&s));
        h_flex()
            .gap_2()
            .flex_wrap()
            .child(
                Button::new("ready-draft")
                    .small()
                    .ghost()
                    .label(if draft { "Ready for review" } else { "Back to draft" })
                    .disabled(self.busy)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.act(if draft { PrAction::Ready } else { PrAction::Draft }, window, cx)
                    })),
            )
            .child(
                Button::new("merge")
                    .small()
                    .primary()
                    .label("Squash and merge…")
                    .disabled(self.busy || !mergeable)
                    .tooltip(if mergeable {
                        "Every check passed"
                    } else {
                        "Needs to be ready, with every check passed and no conflict"
                    })
                    .on_click(cx.listener(|this, _, window, cx| this.confirm_act(PrAction::SquashMerge, window, cx))),
            )
            .when(pr.behind, |d| {
                d.child(
                    Button::new("update-branch")
                        .small()
                        .ghost()
                        .label("Update branch")
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, _, window, cx| this.act(PrAction::UpdateBranch, window, cx))),
                )
            })
            .when_some(lane_session, |d, session| {
                d.child(
                    Button::new("watch")
                        .small()
                        .ghost()
                        .selected(watching)
                        .label(if watching { "Watched by its lane" } else { "Watch for its lane" })
                        .tooltip("devbenchd wakes the lane's agent when checks fail, it conflicts or comments come in")
                        .on_click(cx.listener(move |this, _, window, cx| this.watch(session, !watching, window, cx))),
                )
            })
            .child({
                let this = cx.entity().downgrade();
                let tasks = hand_tasks(pr, !detail.review_comments.is_empty() || !detail.comments.is_empty());
                Button::new("hand").small().ghost().label("Hand to agent").disabled(self.busy).dropdown_menu(
                    move |menu, _, _| {
                        let mut menu = menu;
                        for (task, label) in &tasks {
                            let (this, task) = (this.clone(), *task);
                            menu = menu.item(PopupMenuItem::new(*label).on_click(move |_, window, cx| {
                                this.update(cx, |v, cx| v.hand(task, window, cx)).ok();
                            }));
                        }
                        menu
                    },
                )
            })
            .child(
                Button::new("close")
                    .small()
                    .ghost()
                    .label("Close…")
                    .disabled(self.busy)
                    .on_click(cx.listener(|this, _, window, cx| this.confirm_act(PrAction::Close, window, cx))),
            )
            .child(
                Button::new("on-github")
                    .small()
                    .ghost()
                    .icon(IconName::ExternalLink)
                    .label("GitHub")
                    .on_click(move |_, _, cx| cx.open_url(&url)),
            )
            .child(div().text_xs().text_color(color(p.faint)))
    }

    fn conversation(&self, detail: &PrDetail, p: &Palette, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let now = now();
        let mut out = Vec::new();
        out.push(
            div()
                .text_sm()
                .child(if detail.body.trim().is_empty() {
                    div().text_color(color(p.faint)).child("No description.").into_any_element()
                } else {
                    TextView::markdown(("pr-body", detail.pr.number), detail.body.clone()).into_any_element()
                })
                .into_any_element(),
        );
        for (n, r) in
            detail.reviews.iter().enumerate().filter(|(_, r)| !r.body.trim().is_empty() || r.state != "COMMENTED")
        {
            out.push(
                v_flex()
                    .gap_1()
                    .pt_3()
                    .border_t_1()
                    .border_color(color(p.border))
                    .child(div().text_xs().text_color(color(p.faint)).child(format!(
                        "{} · {} · {}",
                        r.author,
                        r.state.to_lowercase().replace('_', " "),
                        age(&r.submitted, now)
                    )))
                    .when(!r.body.trim().is_empty(), |d| {
                        d.child(div().text_sm().child(TextView::markdown(("review", n), r.body.clone())))
                    })
                    .into_any_element(),
            );
        }
        for (n, c) in detail.comments.iter().enumerate() {
            out.push(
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
                    .child(div().text_sm().child(TextView::markdown(("pr-comment", n), c.body.clone())))
                    .into_any_element(),
            );
        }
        // Comments on lines: each thread under its first comment, with a button to answer.
        let roots = detail.review_comments.iter().filter(|c| c.reply_to.is_none());
        for root in roots {
            let place = match root.line {
                Some(line) => format!("{}:{line}", root.path),
                None => format!("{} (outdated)", root.path),
            };
            let answers: Vec<_> = detail.review_comments.iter().filter(|c| c.reply_to == Some(root.id)).collect();
            let (id, label) = (root.id, format!("{} on {place}", root.author));
            out.push(
                v_flex()
                    .gap_1()
                    .pt_3()
                    .border_t_1()
                    .border_color(color(p.border))
                    .child(
                        div()
                            .text_xs()
                            .font_family(Look::get(cx).fonts.mono.clone())
                            .text_color(color(p.muted))
                            .child(place),
                    )
                    .child(div().text_xs().text_color(color(p.faint)).child(format!(
                        "{} · {}",
                        root.author,
                        age(&root.created, now)
                    )))
                    .child(div().text_sm().child(TextView::markdown(("line-comment", root.id), root.body.clone())))
                    .children(answers.into_iter().map(|a| {
                        v_flex()
                            .pl_4()
                            .gap_1()
                            .child(div().text_xs().text_color(color(p.faint)).child(format!(
                                "{} · {}",
                                a.author,
                                age(&a.created, now)
                            )))
                            .child(div().text_sm().child(TextView::markdown(("line-answer", a.id), a.body.clone())))
                    }))
                    .child(h_flex().child(Button::new(("answer", root.id)).xsmall().ghost().label("Answer").on_click(
                        cx.listener(move |this, _, window, cx| {
                            this.reply_to = Some((id, label.clone()));
                            this.comment.update(cx, |c, cx| c.focus(window, cx));
                            cx.notify();
                        }),
                    )))
                    .into_any_element(),
            );
        }
        let replying = self.reply_to.as_ref().map(|(_, label)| label.clone());
        out.push(
            v_flex()
                .gap_2()
                .pt_3()
                .border_t_1()
                .border_color(color(p.border))
                .when_some(replying, |d, label| {
                    d.child(
                        h_flex()
                            .gap_2()
                            .text_xs()
                            .text_color(color(p.muted))
                            .child(format!("Answering {label}"))
                            .child(Button::new("no-reply").xsmall().ghost().label("Cancel").on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.reply_to = None;
                                    cx.notify();
                                },
                            ))),
                    )
                })
                .child(Textarea::new(&self.comment).small())
                .child(
                    h_flex().justify_end().child(
                        Button::new("comment")
                            .small()
                            .primary()
                            .label(if self.reply_to.is_some() { "Answer" } else { "Comment" })
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| this.send_comment(window, cx))),
                    ),
                )
                .into_any_element(),
        );
        out
    }

    fn checks(&self, detail: &PrDetail, p: &Palette) -> Vec<AnyElement> {
        if detail.checks.is_empty() {
            return vec![div().text_sm().text_color(color(p.faint)).child("No checks.").into_any_element()];
        }
        detail
            .checks
            .iter()
            .enumerate()
            .map(|(n, c)| {
                let (dot, word) = match c.result {
                    CheckState::Passed => (p.done, "passed"),
                    CheckState::Failed => (p.danger, "failed"),
                    CheckState::Running => (p.working, "running"),
                    CheckState::Skipped => (p.ended, "skipped"),
                };
                let url = c.url.clone();
                h_flex()
                    .id(("check", n))
                    .h(size::ROW)
                    .gap_2()
                    .text_sm()
                    .child(div().size(size::DOT).rounded_full().bg(color(dot)))
                    .child(div().flex_1().min_w_0().truncate().child(c.name.clone()))
                    .child(div().text_xs().text_color(color(p.faint)).child(word))
                    .when(!url.is_empty(), |d| {
                        d.child(
                            Button::new(("log", n))
                                .xsmall()
                                .ghost()
                                .label("Log")
                                .on_click(move |_, _, cx| cx.open_url(&url)),
                        )
                    })
                    .into_any_element()
            })
            .collect()
    }

    fn files(&self, detail: &PrDetail, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let mono = Look::get(cx).fonts.mono.clone();
        let selected = self.file.clone();
        let list = detail.files.iter().enumerate().map(|(n, f)| {
            let path = f.path.clone();
            let on = selected.as_deref() == Some(f.path.as_str());
            h_flex()
                .id(("pr-file", n))
                .px_2()
                .h(px(26.))
                .gap_2()
                .text_xs()
                .cursor_pointer()
                .when(on, |d| d.bg(color(p.active)))
                .when(!on, |d| d.hover(|d| d.bg(color(p.hover))))
                .child(div().flex_1().min_w_0().truncate().child(f.path.clone()))
                .child(
                    div()
                        .font_family(mono.clone())
                        .text_color(color(p.faint))
                        .child(format!("+{} −{}", f.added, f.removed)),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.file = Some(path.clone());
                    cx.notify();
                }))
        });
        let file = detail.files.iter().find(|f| Some(&f.path) == selected.as_ref());
        h_flex()
            .size_full()
            .child(
                v_flex()
                    .id("pr-files")
                    .w(px(260.))
                    .flex_shrink_0()
                    .h_full()
                    .overflow_y_scroll()
                    .border_r_1()
                    .border_color(color(p.border))
                    .py_1()
                    .children(list),
            )
            .child(div().flex_1().min_w_0().h_full().children(file.map(|f| render_file(f, None, p, mono.clone()))))
            .into_any_element()
    }

    fn detail(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let Some(detail) = self.detail.clone() else {
            let text = if let Some(e) = &self.detail_error {
                e.clone()
            } else if self.selected.is_some() {
                "Loading …".into()
            } else {
                "Pick a pull request on the left.".into()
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
        let pr = &detail.pr;
        let now = now();
        let mut meta = vec![format!("{} → {}", pr.head, pr.base), format!("{} · {}", pr.author, age(&pr.updated, now))];
        if let Some(r) = review_text(pr.review) {
            meta.push(r.to_string());
        }
        match pr.mergeable {
            Mergeable::Conflicting => meta.push("conflicts with its base".into()),
            Mergeable::Unknown => meta.push("mergeability unknown".into()),
            Mergeable::Mergeable if pr.behind => meta.push("behind its base".into()),
            Mergeable::Mergeable => {}
        }
        let tab_button = |id: &'static str, text: String, tab: Tab, cx: &mut Context<Self>| {
            Button::new(id).xsmall().ghost().selected(self.tab == tab).label(text).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.tab = tab;
                    cx.notify();
                },
            ))
        };
        let body: AnyElement = match self.tab {
            Tab::Files => self.files(&detail, p, cx),
            Tab::Checks => v_flex()
                .id("pr-checks")
                .size_full()
                .overflow_y_scroll()
                .px_5()
                .py_3()
                .children(self.checks(&detail, p))
                .into_any_element(),
            Tab::Conversation => v_flex()
                .id("pr-conversation")
                .size_full()
                .overflow_y_scroll()
                .px_5()
                .py_3()
                .gap_3()
                .children(self.conversation(&detail, p, cx))
                .into_any_element(),
        };
        v_flex()
            .size_full()
            .child(
                v_flex()
                    .px_5()
                    .pt_4()
                    .pb_3()
                    .gap_2()
                    .border_b_1()
                    .border_color(color(p.border))
                    .child(
                        h_flex()
                            .gap_2()
                            .items_start()
                            .child(div().flex_1().text_lg().font_weight(FontWeight::MEDIUM).child(pr.title.clone()))
                            .child(
                                div()
                                    .pt_1()
                                    .font_family(Look::get(cx).fonts.mono.clone())
                                    .text_sm()
                                    .text_color(color(p.faint))
                                    .child(format!("#{}", pr.number)),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .text_xs()
                            .text_color(color(p.muted))
                            .children(
                                Self::checks_dot(pr, p).map(|c| div().size(size::DOT).rounded_full().bg(color(c))),
                            )
                            .child(if pr.draft { "Draft" } else { "Ready" })
                            .child(div().text_color(color(p.faint)).child(meta.join(" · "))),
                    )
                    .child(self.actions(&detail, p, cx))
                    .child(
                        h_flex()
                            .gap_1()
                            .child(tab_button("tab-conversation", "Conversation".into(), Tab::Conversation, cx))
                            .child(tab_button("tab-checks", format!("Checks {}", detail.checks.len()), Tab::Checks, cx))
                            .child(tab_button("tab-files", format!("Files {}", detail.files.len()), Tab::Files, cx)),
                    ),
            )
            .child(div().flex_1().min_h_0().child(body))
            .into_any_element()
    }
}

impl Render for PullsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Look::get(cx).palette.clone();
        h_flex()
            .size_full()
            .child(
                v_flex()
                    .w(relative(0.4))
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

#[cfg(test)]
mod tests {
    use super::{CheckFilter, DraftFilter, Filter, Group, can_merge, checks_text, group, hand_tasks, matches};
    use devbench_proto::{Checks, Mergeable, PrInfo, PrTask, ReviewDecision};

    fn pr(number: u64, author: &str, draft: bool, checks: (u32, u32, u32)) -> PrInfo {
        PrInfo {
            repo: 1,
            number,
            title: format!("Change {number}"),
            url: String::new(),
            author: author.into(),
            draft,
            review: None,
            checks: Checks { passed: checks.0, failed: checks.1, pending: checks.2 },
            mergeable: Mergeable::Mergeable,
            behind: false,
            additions: 1,
            deletions: 0,
            head: format!("{number}-work"),
            base: "master".into(),
            labels: Vec::new(),
            review_requests: vec!["reviewer".into()],
            updated: String::new(),
            lane: None,
            watchers: Vec::new(),
        }
    }

    #[test]
    fn groups_follow_the_signed_in_user() {
        let p = pr(1, "Me", false, (0, 0, 0));
        assert_eq!(group(&p, Some("me")), Group::Mine);
        assert_eq!(group(&p, Some("reviewer")), Group::ReviewRequested);
        assert_eq!(group(&p, Some("someone")), Group::Others);
        assert_eq!(group(&p, None), Group::Others);
    }

    #[test]
    fn filters_for_draft_checks_and_text() {
        let ready_green = pr(7, "a", false, (3, 0, 0));
        let draft_red = pr(8, "b", true, (1, 1, 0));
        let f = |draft, checks, text: &str| Filter { draft, checks, text: text.into(), ..Filter::default() };
        assert!(matches(&ready_green, &f(DraftFilter::Ready, CheckFilter::Passing, "")));
        assert!(!matches(&draft_red, &f(DraftFilter::Ready, CheckFilter::All, "")));
        assert!(matches(&draft_red, &f(DraftFilter::Draft, CheckFilter::Failing, "")));
        assert!(!matches(&draft_red, &f(DraftFilter::All, CheckFilter::Passing, "")));
        assert!(matches(&ready_green, &f(DraftFilter::All, CheckFilter::All, "#7")));
        assert!(matches(&ready_green, &f(DraftFilter::All, CheckFilter::All, "7-work")));
        assert!(!matches(&ready_green, &f(DraftFilter::All, CheckFilter::All, "nothing")));
    }

    #[test]
    fn merge_needs_ready_green_and_no_conflict() {
        assert!(can_merge(&pr(1, "a", false, (2, 0, 0))));
        assert!(!can_merge(&pr(1, "a", true, (2, 0, 0))));
        assert!(!can_merge(&pr(1, "a", false, (2, 1, 0))));
        assert!(!can_merge(&pr(1, "a", false, (2, 0, 1))));
        let mut conflicting = pr(1, "a", false, (2, 0, 0));
        conflicting.mergeable = Mergeable::Conflicting;
        assert!(!can_merge(&conflicting));
    }

    #[test]
    fn the_hand_off_menu_offers_what_fits() {
        let tasks = |p: &PrInfo, comments| hand_tasks(p, comments).into_iter().map(|(t, _)| t).collect::<Vec<_>>();
        let green = pr(1, "a", false, (2, 0, 0));
        assert_eq!(tasks(&green, false), [PrTask::Checkout, PrTask::Question]);
        let mut red = pr(2, "a", false, (1, 1, 0));
        red.mergeable = Mergeable::Conflicting;
        red.review = Some(ReviewDecision::ChangesRequested);
        assert_eq!(
            tasks(&red, false),
            [PrTask::Checkout, PrTask::FixCi, PrTask::AddressComments, PrTask::ResolveConflicts, PrTask::Question]
        );
        assert!(tasks(&green, true).contains(&PrTask::AddressComments));
    }

    #[test]
    fn checks_in_words() {
        assert_eq!(checks_text(&pr(1, "a", false, (3, 0, 0))).as_deref(), Some("3 passed"));
        assert_eq!(checks_text(&pr(1, "a", false, (3, 1, 2))).as_deref(), Some("1 failed · 2 running"));
        assert_eq!(checks_text(&pr(1, "a", false, (0, 0, 0))), None);
    }
}
