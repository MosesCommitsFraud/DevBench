//! Dialogs for repositories and lanes: add a repository (a folder here or `owner/name` on
//! GitHub), and start a lane from an issue, from a description the agent turns into a ticket,
//! or with just a name.

use devbench_proto::lane::{CreateLane, LaneFrom};
use devbench_proto::project::RepoInfo;
use devbench_proto::{Request, Response, Runner};
use gpui_kit::base::{Disableable as _, Selectable as _};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::app::Workspace;
use crate::daemon::Daemon;
use crate::theme::{Look, color};

fn label(text: &'static str, muted: u32) -> impl IntoElement {
    div().text_xs().text_color(color(muted)).child(text)
}

fn buttons<V: 'static>(
    busy: bool,
    ok: &'static str,
    cx: &mut Context<V>,
    submit: fn(&mut V, &mut Window, &mut Context<V>),
) -> impl IntoElement {
    h_flex()
        .justify_end()
        .gap_2()
        .pt_1()
        .child(Button::new("cancel").small().ghost().label("Cancel").on_click(|_, window, cx| window.close_dialog(cx)))
        .child(
            Button::new("ok")
                .small()
                .primary()
                .label(ok)
                .disabled(busy)
                .on_click(cx.listener(move |this, _, window, cx| submit(this, window, cx))),
        )
}

/// Adds a repository.
pub struct AddRepo {
    daemon: Entity<Daemon>,
    pub source: Entity<InputState>,
    busy: bool,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl AddRepo {
    pub fn new(daemon: Entity<Daemon>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let source = cx.new(|cx| InputState::new(window, cx).placeholder("A folder in it, or owner/name on GitHub"));
        let sub = cx.subscribe_in(&source, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.submit(window, cx);
            }
        });
        AddRepo { daemon, source, busy: false, error: None, _subscriptions: vec![sub] }
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            this.update_in(cx, |this, window, cx| {
                let text = path.display().to_string();
                this.source.update(cx, |input, cx| input.set_value(text, window, cx));
            })
            .ok();
        })
        .detach();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let source = self.source.read(cx).value().trim().to_string();
        if source.is_empty() {
            self.error = Some("Name a folder, or a repository as owner/name.".into());
            cx.notify();
            return;
        }
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let task = self.daemon.read(cx).request(Request::RepoAdd { source }, cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(_) => window.close_dialog(cx),
                    Err(e) => this.error = Some(format!("{e:#}")),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Render for AddRepo {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Look::get(cx).palette.clone();
        v_flex()
            .gap_3()
            .text_sm()
            .child(
                v_flex().gap_1().child(label("Repository", p.muted)).child(
                    h_flex().gap_2().child(div().flex_1().child(Input::new(&self.source).small())).child(
                        Button::new("browse")
                            .small()
                            .ghost()
                            .label("Choose…")
                            .on_click(cx.listener(|this, _, window, cx| this.browse(window, cx))),
                    ),
                ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(color(p.faint))
                    .child("A repository from GitHub that is not on this machine yet is cloned first."),
            )
            .children(self.error.clone().map(|e| div().text_xs().text_color(color(p.danger)).child(e)))
            .child(buttons(self.busy, if self.busy { "Adding…" } else { "Add" }, cx, Self::submit))
    }
}

/// Where a new lane starts from, as the form holds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum From {
    Issue,
    Describe,
    Name,
}

/// The request the form asks for, or what is missing.
pub fn lane_request(
    repo: Option<u64>,
    from: From,
    text: &str,
    unsandboxed: bool,
    size: (u16, u16),
) -> Result<CreateLane, String> {
    let repo = repo.ok_or("Choose the repository.")?;
    let text = text.trim();
    let from = match from {
        From::Issue => {
            let number = text.trim_start_matches('#').parse::<u64>().map_err(|_| "Give the issue's number.")?;
            LaneFrom::Issue { number }
        }
        From::Describe if text.is_empty() => return Err("Say what the lane is for.".into()),
        From::Describe => LaneFrom::Describe { text: text.to_string() },
        From::Name if text.is_empty() => return Err("Give the lane a name for its branch.".into()),
        From::Name => LaneFrom::Free { name: text.to_string() },
    };
    Ok(CreateLane {
        repo,
        from,
        agent: Some(if unsandboxed { Runner::Direct } else { Runner::ClaudeSandbox }),
        // Turning the sandbox off in this form is the confirmation.
        confirmed_direct: unsandboxed,
        cols: size.0,
        rows: size.1,
    })
}

/// Starts a lane: a worktree on its own branch with its own agent.
pub struct NewLane {
    daemon: Entity<Daemon>,
    workspace: WeakEntity<Workspace>,
    repos: Vec<RepoInfo>,
    repo: Option<u64>,
    from: From,
    pub text: Entity<InputState>,
    unsandboxed: bool,
    size: (u16, u16),
    busy: bool,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl NewLane {
    pub fn new(
        daemon: Entity<Daemon>,
        workspace: WeakEntity<Workspace>,
        repo: Option<u64>,
        size: (u16, u16),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let repos = daemon.read(cx).repos.clone();
        let repo = repo.or_else(|| (repos.len() == 1).then(|| repos[0].id));
        let text = cx.new(|cx| InputState::new(window, cx));
        let sub = cx.subscribe_in(&text, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.submit(window, cx);
            }
        });
        let mut form = NewLane {
            daemon,
            workspace,
            repos,
            repo,
            from: From::Describe,
            text,
            unsandboxed: false,
            size,
            busy: false,
            error: None,
            _subscriptions: vec![sub],
        };
        form.set_from(From::Describe, window, cx);
        form
    }

    /// Starts from issue `number` of the chosen repository.
    pub fn preset_issue(&mut self, number: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.set_from(From::Issue, window, cx);
        self.text.update(cx, |input, cx| input.set_value(number.to_string(), window, cx));
    }

    fn set_from(&mut self, from: From, window: &mut Window, cx: &mut Context<Self>) {
        self.from = from;
        let placeholder = match from {
            From::Issue => "Issue number, e.g. 42",
            From::Describe => "What should be done, in your words",
            From::Name => "A name for the branch, e.g. faster-startup",
        };
        self.text.update(cx, |input, cx| input.set_placeholder(placeholder, window, cx));
        cx.notify();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let text = self.text.read(cx).value().to_string();
        let request = match lane_request(self.repo, self.from, &text, self.unsandboxed, self.size) {
            Ok(r) => r,
            Err(e) => {
                self.error = Some(e);
                cx.notify();
                return;
            }
        };
        self.busy = true;
        self.error = None;
        cx.notify();
        let task = self.daemon.read(cx).request(Request::LaneCreate(request), cx);
        let workspace = self.workspace.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(Response::Lane(lane)) => {
                        // Closing first: the dialog hands focus back, and the lane's terminal
                        // should have it.
                        window.close_dialog(cx);
                        if let Some(session) = lane.session {
                            workspace.update(cx, |w, cx| w.open(session, window, cx)).ok();
                        }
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

impl Render for NewLane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Look::get(cx).palette.clone();
        let repo_buttons = self.repos.iter().map(|r| {
            let id = r.id;
            Button::new(("repo", id)).small().ghost().selected(self.repo == Some(id)).label(r.name.clone()).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.repo = Some(id);
                    cx.notify();
                }),
            )
        });
        let from_button = |id: &'static str, text: &'static str, from: From, cx: &mut Context<Self>| {
            Button::new(id)
                .small()
                .ghost()
                .selected(self.from == from)
                .label(text)
                .on_click(cx.listener(move |this, _, window, cx| this.set_from(from, window, cx)))
        };
        v_flex()
            .gap_3()
            .text_sm()
            .child(
                v_flex()
                    .gap_1()
                    .child(label("Repository", p.muted))
                    .child(h_flex().flex_wrap().gap_1().children(repo_buttons)),
            )
            .child(
                v_flex().gap_1().child(label("Starts from", p.muted)).child(
                    h_flex()
                        .gap_1()
                        .child(from_button("from-describe", "A description", From::Describe, cx))
                        .child(from_button("from-issue", "An issue", From::Issue, cx))
                        .child(from_button("from-name", "Just a name", From::Name, cx)),
                ),
            )
            .child(Input::new(&self.text).small())
            .child(div().text_xs().text_color(color(p.faint)).child(match self.from {
                From::Describe => {
                    "The agent writes the ticket from this; the project's rule says when it becomes an issue."
                }
                From::Issue => "The branch carries the issue's number, and the agent gets the issue as its task.",
                From::Name => "No ticket: the agent starts without a task.",
            }))
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        Checkbox::new("unsandboxed")
                            .label("Run the agent without the sandbox")
                            .checked(self.unsandboxed)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.unsandboxed = *checked;
                                cx.notify();
                            })),
                    )
                    .when(self.unsandboxed, |d| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(color(p.danger))
                                .child("The agent can then read and change anything your user can."),
                        )
                    }),
            )
            .children(self.error.clone().map(|e| div().text_xs().text_color(color(p.danger)).child(e)))
            .child(buttons(self.busy, if self.busy { "Starting…" } else { "Start lane" }, cx, Self::submit))
    }
}

#[cfg(test)]
mod tests {
    use super::{From, lane_request};
    use devbench_proto::Runner;
    use devbench_proto::lane::LaneFrom;

    #[test]
    fn a_lane_needs_a_repository_and_what_it_starts_from() {
        assert!(lane_request(None, From::Describe, "x", false, (80, 24)).is_err());
        assert!(lane_request(Some(1), From::Describe, "  ", false, (80, 24)).is_err());
        assert!(lane_request(Some(1), From::Issue, "abc", false, (80, 24)).is_err());
        assert!(lane_request(Some(1), From::Name, "", false, (80, 24)).is_err());
    }

    #[test]
    fn the_form_becomes_the_request() {
        let r = lane_request(Some(3), From::Issue, " #42 ", false, (100, 30)).unwrap();
        assert_eq!(r.repo, 3);
        assert_eq!(r.from, LaneFrom::Issue { number: 42 });
        assert_eq!(r.agent, Some(Runner::ClaudeSandbox));
        assert!(!r.confirmed_direct);
        assert_eq!((r.cols, r.rows), (100, 30));

        let r = lane_request(Some(3), From::Describe, "faster start", true, (80, 24)).unwrap();
        assert_eq!(r.from, LaneFrom::Describe { text: "faster start".into() });
        assert_eq!(r.agent, Some(Runner::Direct));
        assert!(r.confirmed_direct, "turning the sandbox off in the form confirms it");

        let r = lane_request(Some(3), From::Name, "fix-ci", false, (80, 24)).unwrap();
        assert_eq!(r.from, LaneFrom::Free { name: "fix-ci".into() });
    }
}
