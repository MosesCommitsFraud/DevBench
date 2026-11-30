//! The changes of a session's git folder: which files changed, and their diff, against the
//! last commit, against the branch's base, or since the last prompt (what the agent changed
//! for it). Sessions outside a lane can commit picked files from here, and push; in a lane the
//! agent commits and shipping pushes.

use std::collections::BTreeSet;

use devbench_proto::vcs::{ChangeKind, CommitRequest, Diff, DiffScope, FileDiff};
use devbench_proto::{Request, Response, SessionId};
use gpui_kit::base::{Disableable as _, Selectable as _};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{IconName, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::daemon::{Daemon, DaemonEvent};
use crate::theme::{Look, Palette, color};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Hunk,
    Added,
    Removed,
    Context,
    /// "\ No newline at end of file" and the like.
    Note,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub kind: LineKind,
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub text: String,
}

/// The lines of a file's unified diff (from its first `@@` on), with their numbers in the old
/// and the new file.
pub fn parse_patch(patch: &str) -> Vec<Line> {
    let mut out = Vec::new();
    let (mut old, mut new) = (0u32, 0u32);
    for raw in patch.lines() {
        if let Some(rest) = raw.strip_prefix("@@") {
            // @@ -a,b +c,d @@ context
            let mut parts = rest.split_whitespace();
            let start = |s: Option<&str>, sign: char| {
                s.and_then(|s| s.strip_prefix(sign)).and_then(|s| s.split(',').next()).and_then(|n| n.parse().ok())
            };
            old = start(parts.next(), '-').unwrap_or(0);
            new = start(parts.next(), '+').unwrap_or(0);
            out.push(Line { kind: LineKind::Hunk, old: None, new: None, text: raw.to_string() });
            continue;
        }
        let (kind, text) = match raw.chars().next() {
            Some('+') => (LineKind::Added, &raw[1..]),
            Some('-') => (LineKind::Removed, &raw[1..]),
            Some(' ') => (LineKind::Context, &raw[1..]),
            Some('\\') => (LineKind::Note, raw),
            None => (LineKind::Context, ""),
            _ => (LineKind::Context, raw),
        };
        let (o, n) = match kind {
            LineKind::Added => {
                new += 1;
                (None, Some(new - 1))
            }
            LineKind::Removed => {
                old += 1;
                (Some(old - 1), None)
            }
            LineKind::Context => {
                old += 1;
                new += 1;
                (Some(old - 1), Some(new - 1))
            }
            _ => (None, None),
        };
        out.push(Line { kind, old: o, new: n, text: text.to_string() });
    }
    out
}

/// One letter for a change, as git status shows it.
pub fn kind_letter(kind: ChangeKind) -> &'static str {
    match kind {
        ChangeKind::Modified | ChangeKind::TypeChanged => "M",
        ChangeKind::Added => "A",
        ChangeKind::Deleted => "D",
        ChangeKind::Renamed => "R",
        ChangeKind::Copied => "C",
        ChangeKind::Untracked => "U",
        ChangeKind::Conflicted => "!",
    }
}

/// Folder and name of a path, for showing the name first.
pub fn split_path(path: &str) -> (&str, &str) {
    match path.rfind('/') {
        Some(i) => (&path[..i], &path[i + 1..]),
        None => ("", path),
    }
}

pub struct ChangesView {
    daemon: Entity<Daemon>,
    pub session: SessionId,
    scope: DiffScope,
    ignore_whitespace: bool,
    diff: Option<Diff>,
    loading: bool,
    error: Option<String>,
    selected: Option<String>,
    /// Files picked for a commit; all, until the user changes that.
    picked: BTreeSet<String>,
    message: Entity<InputState>,
    committing: bool,
    _subscriptions: Vec<Subscription>,
}

impl ChangesView {
    pub fn new(daemon: Entity<Daemon>, session: SessionId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let message = cx.new(|cx| InputState::new(window, cx).placeholder("Commit message"));
        let subscriptions = vec![
            cx.subscribe(&daemon, move |this, _, event: &DaemonEvent, cx| {
                if let DaemonEvent::VcsUpdated(id) = event
                    && *id == this.session
                    && this.scope != DiffScope::Branch
                {
                    this.load(cx);
                }
            }),
            cx.subscribe_in(&message, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.commit(false, window, cx);
                }
            }),
            cx.observe(&daemon, |_, _, cx| cx.notify()),
        ];
        let mut view = ChangesView {
            daemon,
            session,
            scope: DiffScope::Uncommitted,
            ignore_whitespace: false,
            diff: None,
            loading: false,
            error: None,
            selected: None,
            picked: BTreeSet::new(),
            message,
            committing: false,
            _subscriptions: subscriptions,
        };
        view.load(cx);
        view
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        cx.notify();
        let request = Request::VcsDiff {
            session: self.session,
            scope: self.scope.clone(),
            ignore_whitespace: self.ignore_whitespace,
        };
        let task = self.daemon.read(cx).request(request, cx);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(Response::Diff(diff)) => {
                        this.error = None;
                        let paths: BTreeSet<String> = diff.files.iter().map(|f| f.path.clone()).collect();
                        // Keep the user's picks for files still there; new files are picked.
                        let before: BTreeSet<String> = this
                            .diff
                            .as_ref()
                            .map(|d| d.files.iter().map(|f| f.path.clone()).collect())
                            .unwrap_or_default();
                        this.picked = paths
                            .iter()
                            .filter(|p| this.picked.contains(*p) || !before.contains(*p))
                            .cloned()
                            .collect();
                        if this.selected.as_ref().is_none_or(|s| !paths.contains(s)) {
                            this.selected = diff.files.first().map(|f| f.path.clone());
                        }
                        this.diff = Some(diff);
                    }
                    Ok(other) => this.error = Some(format!("devbenchd answered {other:?}")),
                    Err(e) => this.error = Some(format!("{e:#}")),
                }
                cx.notify();
            })
        })
        .detach();
    }

    fn set_scope(&mut self, scope: DiffScope, cx: &mut Context<Self>) {
        if self.scope != scope {
            self.scope = scope;
            self.diff = None;
            self.load(cx);
        }
    }

    /// Whether this session may commit from here: outside a lane, on the uncommitted changes.
    fn can_commit(&self, cx: &App) -> bool {
        self.scope == DiffScope::Uncommitted
            && self.daemon.read(cx).session(self.session).is_some_and(|s| s.lane.is_none())
    }

    fn commit(&mut self, push: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.committing || !self.can_commit(cx) {
            return;
        }
        let message = self.message.read(cx).value().trim().to_string();
        if message.is_empty() {
            window.push_notification(Notification::error("Write a commit message first."), cx);
            return;
        }
        if self.picked.is_empty() {
            window.push_notification(Notification::error("Pick at least one file."), cx);
            return;
        }
        self.committing = true;
        cx.notify();
        let request = Request::VcsCommit(CommitRequest {
            session: self.session,
            paths: self.picked.iter().cloned().collect(),
            message,
            push,
        });
        let task = self.daemon.read(cx).request(request, cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                this.committing = false;
                match result {
                    Ok(_) => {
                        this.message.update(cx, |m, cx| m.set_value("", window, cx));
                        let text = if push { "Committed and pushed." } else { "Committed." };
                        window.push_notification(Notification::success(text), cx);
                        this.load(cx);
                    }
                    Err(e) => window.push_notification(Notification::error(format!("{e:#}")), cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn header(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let vcs = self.daemon.read(cx).vcs.get(&self.session).cloned();
        let checkpoints = vcs.as_ref().map_or(0, |v| v.checkpoints);
        let scope_button = |id: &'static str, text: &'static str, scope: DiffScope, cx: &mut Context<Self>| {
            let selected = self.scope == scope;
            Button::new(id)
                .xsmall()
                .ghost()
                .selected(selected)
                .label(text)
                .on_click(cx.listener(move |this, _, _, cx| this.set_scope(scope.clone(), cx)))
        };
        let mut info = Vec::new();
        if let Some(v) = &vcs {
            info.push(v.branch.clone().unwrap_or_else(|| "detached".into()));
            if v.ahead > 0 || v.behind > 0 {
                info.push(format!("↑{} ↓{}", v.ahead, v.behind));
            }
            if let Some(base) = &v.base {
                info.push(format!("{} ahead of {base}", v.ahead_base));
            }
        }
        h_flex()
            .gap_1()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(color(p.border))
            .child(scope_button("scope-uncommitted", "Uncommitted", DiffScope::Uncommitted, cx))
            .child(scope_button("scope-branch", "Whole branch", DiffScope::Branch, cx))
            .when(checkpoints > 0, |d| d.child(scope_button("scope-prompt", "Last prompt", DiffScope::LastPrompt, cx)))
            .child(
                Button::new("whitespace")
                    .xsmall()
                    .ghost()
                    .selected(self.ignore_whitespace)
                    .label("Hide whitespace")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.ignore_whitespace = !this.ignore_whitespace;
                        this.load(cx);
                    })),
            )
            .child(div().flex_1())
            .child(div().text_xs().text_color(color(p.faint)).child(info.join(" · ")))
            .child(
                Button::new("reload")
                    .xsmall()
                    .ghost()
                    .icon(IconName::RefreshCw)
                    .disabled(self.loading)
                    .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
            )
    }

    fn file_list(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let can_commit = self.can_commit(cx);
        let mono = Look::get(cx).fonts.mono.clone();
        let files: Vec<FileDiff> = self.diff.as_ref().map(|d| d.files.clone()).unwrap_or_default();
        let empty = files.is_empty();
        let total_added: u32 = files.iter().map(|f| f.added).sum();
        let total_removed: u32 = files.iter().map(|f| f.removed).sum();
        let rows = files.into_iter().enumerate().map(|(n, f)| {
            let path = f.path.clone();
            let (dir, name) = split_path(&f.path);
            let selected = self.selected.as_deref() == Some(f.path.as_str());
            let picked = self.picked.contains(&f.path);
            let pick_path = f.path.clone();
            h_flex()
                .id(("file", n))
                .h(px(28.))
                .px_2()
                .gap_2()
                .text_sm()
                .cursor_pointer()
                .when(selected, |d| d.bg(color(p.active)))
                .when(!selected, |d| d.hover(|d| d.bg(color(p.hover))))
                .when(can_commit, |d| {
                    d.child(Checkbox::new(("pick", n)).checked(picked).on_click(cx.listener(
                        move |this, on: &bool, _, cx| {
                            if *on {
                                this.picked.insert(pick_path.clone());
                            } else {
                                this.picked.remove(&pick_path);
                            }
                            cx.notify();
                        },
                    )))
                })
                .child(
                    div()
                        .w(px(12.))
                        .flex_shrink_0()
                        .font_family(mono.clone())
                        .text_xs()
                        .text_color(color(p.faint))
                        .child(kind_letter(f.kind)),
                )
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1p5()
                        .child(div().flex_shrink_0().child(name.to_string()))
                        .child(div().min_w_0().truncate().text_xs().text_color(color(p.faint)).child(dir.to_string())),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .font_family(mono.clone())
                        .text_xs()
                        .text_color(color(p.faint))
                        .child(if f.binary { "bin".to_string() } else { format!("+{} −{}", f.added, f.removed) }),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.selected = Some(path.clone());
                    cx.notify();
                }))
        });
        v_flex()
            .w(px(320.))
            .flex_shrink_0()
            .h_full()
            .border_r_1()
            .border_color(color(p.border))
            .child(v_flex().id("changed-files").flex_1().min_h_0().overflow_y_scroll().py_1().children(rows).when(
                empty,
                |d| {
                    d.child(div().p_3().text_xs().text_color(color(p.faint)).child(if self.loading {
                        "Loading …".to_string()
                    } else if let Some(e) = &self.error {
                        e.clone()
                    } else {
                        "No changes.".to_string()
                    }))
                },
            ))
            .when(!empty, |d| {
                d.child(
                    div()
                        .px_3()
                        .py_1()
                        .text_xs()
                        .text_color(color(p.faint))
                        .child(format!("+{total_added} −{total_removed}")),
                )
            })
            .when(can_commit && !empty, |d| {
                d.child(
                    v_flex()
                        .gap_2()
                        .p_2()
                        .border_t_1()
                        .border_color(color(p.border))
                        .child(Input::new(&self.message).small())
                        .child(
                            h_flex()
                                .gap_2()
                                .justify_end()
                                .child(
                                    Button::new("commit-push")
                                        .small()
                                        .ghost()
                                        .label("Commit and push")
                                        .disabled(self.committing)
                                        .on_click(cx.listener(|this, _, window, cx| this.commit(true, window, cx))),
                                )
                                .child(
                                    Button::new("commit")
                                        .small()
                                        .primary()
                                        .label(format!("Commit {}", self.picked.len()))
                                        .disabled(self.committing)
                                        .on_click(cx.listener(|this, _, window, cx| this.commit(false, window, cx))),
                                ),
                        ),
                )
            })
    }

    fn patch(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let Some(file) =
            self.diff.as_ref().and_then(|d| d.files.iter().find(|f| Some(&f.path) == self.selected.as_ref()))
        else {
            return div().into_any_element();
        };
        let look = Look::get(cx).clone();
        let mono = look.fonts.mono.clone();
        let root = self.daemon.read(cx).vcs.get(&self.session).map(|v| v.root.clone());
        let full_path = root.map(|r| std::path::Path::new(&r).join(&file.path));
        let lines = parse_patch(&file.patch);
        let number = |n: Option<u32>| n.map_or_else(String::new, |n| n.to_string());
        let body: Vec<AnyElement> = if file.binary {
            vec![div().p_3().text_sm().text_color(color(p.faint)).child("A binary file.").into_any_element()]
        } else {
            lines
                .into_iter()
                .enumerate()
                .map(|(n, line)| {
                    let (bg, marker) = match line.kind {
                        LineKind::Added => (Some(p.diff_added), "+"),
                        LineKind::Removed => (Some(p.diff_removed), "−"),
                        _ => (None, " "),
                    };
                    let hunk = line.kind == LineKind::Hunk;
                    h_flex()
                        .id(("line", n))
                        .min_w_full()
                        .when_some(bg, |d, bg| d.bg(bg))
                        .when(hunk, |d| d.mt_2().text_color(color(p.faint)))
                        .child(
                            div()
                                .w(px(44.))
                                .flex_shrink_0()
                                .text_right()
                                .pr_2()
                                .text_color(color(p.faint))
                                .child(number(line.old)),
                        )
                        .child(
                            div()
                                .w(px(44.))
                                .flex_shrink_0()
                                .text_right()
                                .pr_2()
                                .text_color(color(p.faint))
                                .child(number(line.new)),
                        )
                        .child(div().w(px(14.)).flex_shrink_0().text_color(color(p.faint)).child(if hunk {
                            ""
                        } else {
                            marker
                        }))
                        .child(div().whitespace_nowrap().child(if line.text.is_empty() {
                            " ".to_string()
                        } else {
                            line.text
                        }))
                        .into_any_element()
                })
                .collect()
        };
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .px_3()
                    .py_1p5()
                    .gap_2()
                    .border_b_1()
                    .border_color(color(p.border))
                    .text_sm()
                    .child(div().flex_1().min_w_0().truncate().child(file.path.clone()))
                    .when(file.truncated, |d| d.child(div().text_xs().text_color(color(p.faint)).child("cut short")))
                    .when_some(full_path, |d, path| {
                        d.child(Button::new("open-file").xsmall().ghost().label("Open").on_click(move |_, _, cx| {
                            cx.open_with_system(&path);
                        }))
                    }),
            )
            .child(
                div()
                    .id("patch")
                    .flex_1()
                    .min_h_0()
                    .overflow_scroll()
                    .py_1()
                    .font_family(mono)
                    .text_xs()
                    .line_height(px(18.))
                    .children(body),
            )
            .into_any_element()
    }
}

impl Render for ChangesView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Look::get(cx).palette.clone();
        v_flex().size_full().child(self.header(&p, cx)).child(
            h_flex()
                .flex_1()
                .min_h_0()
                .child(self.file_list(&p, cx))
                .child(div().flex_1().min_w_0().h_full().child(self.patch(&p, cx))),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{LineKind, kind_letter, parse_patch, split_path};
    use devbench_proto::vcs::ChangeKind;

    #[test]
    fn a_patch_becomes_numbered_lines() {
        let patch = "@@ -3,3 +3,4 @@ fn main() {\n a\n-b\n+c\n+d\n e\n\\ No newline at end of file";
        let lines = parse_patch(patch);
        let shape: Vec<(LineKind, Option<u32>, Option<u32>, &str)> =
            lines.iter().map(|l| (l.kind, l.old, l.new, l.text.as_str())).collect();
        assert_eq!(
            shape,
            [
                (LineKind::Hunk, None, None, "@@ -3,3 +3,4 @@ fn main() {"),
                (LineKind::Context, Some(3), Some(3), "a"),
                (LineKind::Removed, Some(4), None, "b"),
                (LineKind::Added, None, Some(4), "c"),
                (LineKind::Added, None, Some(5), "d"),
                (LineKind::Context, Some(5), Some(6), "e"),
                (LineKind::Note, None, None, "\\ No newline at end of file"),
            ]
        );
    }

    #[test]
    fn a_new_file_counts_from_one() {
        let lines = parse_patch("@@ -0,0 +1,2 @@\n+x\n+y");
        assert_eq!(lines[1].new, Some(1));
        assert_eq!(lines[2].new, Some(2));
    }

    #[test]
    fn names_and_letters() {
        assert_eq!(split_path("apps/desktop/src/app.rs"), ("apps/desktop/src", "app.rs"));
        assert_eq!(split_path("README.md"), ("", "README.md"));
        assert_eq!(kind_letter(ChangeKind::Untracked), "U");
        assert_eq!(kind_letter(ChangeKind::Modified), "M");
    }
}
