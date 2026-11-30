//! The "new session" form: a folder, Claude Code or a shell, and optionally a first prompt or a
//! command and a title. Agents run in Claude's sandbox unless the user turns it off here, which
//! is the confirmation the daemon asks for.

use devbench_proto::{CreateSession, NewSessionKind, Response, Runner};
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

/// What the form holds, as text.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Form {
    pub folder: String,
    pub claude: bool,
    pub command: String,
    pub prompt: String,
    pub title: String,
    pub unsandboxed: bool,
}

/// Splits a command line into words: spaces separate, double or single quotes keep spaces
/// inside a word.
pub fn split_command(line: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut quote: Option<char> = None;
    for c in line.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => word.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                in_word = true;
            }
            (None, c) if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            (None, c) => {
                word.push(c);
                in_word = true;
            }
        }
    }
    if quote.is_some() {
        return Err("A quote in the command is not closed.".into());
    }
    if in_word {
        words.push(word);
    }
    Ok(words)
}

/// The request the form asks for, or what is missing.
pub fn request(form: &Form, cols: u16, rows: u16) -> Result<CreateSession, String> {
    let folder = form.folder.trim();
    if folder.is_empty() {
        return Err("Choose the folder the session starts in.".into());
    }
    let title = form.title.trim();
    let title = if title.is_empty() { None } else { Some(devbench_proto::clean_title(title)?) };
    let (kind, runner) = if form.claude {
        let prompt = form.prompt.trim();
        let prompt = (!prompt.is_empty()).then(|| prompt.to_string());
        let runner = if form.unsandboxed { Runner::Direct } else { Runner::ClaudeSandbox };
        (NewSessionKind::Claude { prompt }, runner)
    } else {
        (NewSessionKind::Shell { argv: split_command(&form.command)? }, Runner::Direct)
    };
    let request = CreateSession {
        cwd: folder.to_string(),
        kind,
        runner,
        title,
        cols,
        rows,
        // Turning the sandbox off in this form is the confirmation.
        confirmed_direct: form.claude && form.unsandboxed,
    };
    request.validate()?;
    Ok(request)
}

pub struct NewSession {
    daemon: Entity<Daemon>,
    workspace: WeakEntity<Workspace>,
    pub folder: Entity<InputState>,
    command: Entity<InputState>,
    prompt: Entity<InputState>,
    title: Entity<InputState>,
    claude: bool,
    unsandboxed: bool,
    busy: bool,
    error: Option<String>,
    /// The terminal size to start with, the one the open terminal has.
    size: (u16, u16),
    _subscriptions: Vec<Subscription>,
}

impl NewSession {
    pub fn new(
        daemon: Entity<Daemon>,
        workspace: WeakEntity<Workspace>,
        folder: String,
        size: (u16, u16),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = |placeholder: &'static str, value: String, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).default_value(value))
        };
        let folder = input("C:\\path\\to\\project or /path/to/project", folder, window, cx);
        let command = input("Empty: your default shell", String::new(), window, cx);
        let prompt = input("Optional", String::new(), window, cx);
        let title = input("Optional", String::new(), window, cx);
        let subscriptions = [&folder, &command, &prompt, &title]
            .into_iter()
            .map(|input| {
                cx.subscribe_in(input, window, |this, _, event: &InputEvent, window, cx| {
                    if let InputEvent::PressEnter { .. } = event {
                        this.submit(window, cx);
                    }
                })
            })
            .collect();
        NewSession {
            daemon,
            workspace,
            folder,
            command,
            prompt,
            title,
            claude: true,
            unsandboxed: false,
            busy: false,
            error: None,
            size,
            _subscriptions: subscriptions,
        }
    }

    fn form(&self, cx: &App) -> Form {
        Form {
            folder: self.folder.read(cx).value().to_string(),
            claude: self.claude,
            command: self.command.read(cx).value().to_string(),
            prompt: self.prompt.read(cx).value().to_string(),
            title: self.title.read(cx).value().to_string(),
            unsandboxed: self.unsandboxed,
        }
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
                this.folder.update(cx, |input, cx| input.set_value(text, window, cx));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let form = self.form(cx);
        let request = match request(&form, self.size.0, self.size.1) {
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
        let task = self.daemon.read(cx).request(devbench_proto::Request::Create(request), cx);
        let workspace = self.workspace.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(Response::Session(info)) => {
                        // Closing first: the dialog hands focus back to what had it before,
                        // and the new session's terminal should have it.
                        window.close_dialog(cx);
                        workspace
                            .update(cx, |w, cx| {
                                w.remember_folder(form.folder.trim().to_string());
                                w.open(info.id, window, cx);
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

fn label(text: &'static str, muted: u32) -> impl IntoElement {
    div().text_xs().text_color(color(muted)).child(text)
}

impl Render for NewSession {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Look::get(cx).palette.clone();
        let claude = self.claude;
        let kind = h_flex()
            .gap_1()
            .child(Button::new("kind-claude").small().ghost().selected(claude).label("Claude Code").on_click(
                cx.listener(|this, _, _, cx| {
                    this.claude = true;
                    cx.notify();
                }),
            ))
            .child(Button::new("kind-shell").small().ghost().selected(!claude).label("Shell").on_click(cx.listener(
                |this, _, _, cx| {
                    this.claude = false;
                    cx.notify();
                },
            )));
        v_flex()
            .gap_3()
            .text_sm()
            .child(
                v_flex().gap_1().child(label("Folder", p.muted)).child(
                    h_flex().gap_2().child(div().flex_1().child(Input::new(&self.folder).small())).child(
                        Button::new("browse")
                            .small()
                            .ghost()
                            .label("Choose…")
                            .on_click(cx.listener(|this, _, window, cx| this.browse(window, cx))),
                    ),
                ),
            )
            .child(v_flex().gap_1().child(label("Runs", p.muted)).child(kind))
            .when(claude, |d| {
                d.child(v_flex().gap_1().child(label("First prompt", p.muted)).child(Input::new(&self.prompt).small()))
            })
            .when(!claude, |d| {
                d.child(v_flex().gap_1().child(label("Command", p.muted)).child(Input::new(&self.command).small()))
            })
            .child(v_flex().gap_1().child(label("Title", p.muted)).child(Input::new(&self.title).small()))
            .when(claude, |d| {
                d.child(
                    v_flex()
                        .gap_1()
                        .child(
                            Checkbox::new("unsandboxed")
                                .label("Run without the sandbox")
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
            })
            .children(self.error.clone().map(|e| div().text_xs().text_color(color(p.danger)).child(e)))
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .pt_1()
                    .child(
                        Button::new("cancel")
                            .small()
                            .ghost()
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("start")
                            .small()
                            .primary()
                            .label(if self.busy { "Starting…" } else { "Start" })
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{Form, request, split_command};
    use devbench_proto::{NewSessionKind, Runner};

    #[test]
    fn commands_split_on_spaces_and_keep_quoted_ones() {
        assert_eq!(split_command("").unwrap(), Vec::<String>::new());
        assert_eq!(split_command("  cargo   test ").unwrap(), ["cargo", "test"]);
        assert_eq!(split_command(r#"git commit -m "two words""#).unwrap(), ["git", "commit", "-m", "two words"]);
        assert_eq!(split_command("echo ''").unwrap(), ["echo", ""]);
        assert!(split_command("echo \"open").is_err());
    }

    fn form() -> Form {
        Form { folder: "/srv/project".into(), claude: true, ..Form::default() }
    }

    #[test]
    fn claude_runs_in_the_sandbox_unless_turned_off() {
        let r = request(&form(), 100, 30).unwrap();
        assert_eq!(r.runner, Runner::ClaudeSandbox);
        assert!(!r.confirmed_direct);
        assert_eq!(r.kind, NewSessionKind::Claude { prompt: None });

        let r = request(&Form { unsandboxed: true, prompt: " fix it ".into(), ..form() }, 100, 30).unwrap();
        assert_eq!(r.runner, Runner::Direct);
        assert!(r.confirmed_direct, "turning the sandbox off in the form confirms it");
        assert_eq!(r.kind, NewSessionKind::Claude { prompt: Some("fix it".into()) });
    }

    #[test]
    fn a_shell_takes_the_command_and_titles_are_cleaned() {
        let r = request(&Form { claude: false, command: "bash -l".into(), title: "  logs ".into(), ..form() }, 80, 24)
            .unwrap();
        assert_eq!(r.kind, NewSessionKind::Shell { argv: vec!["bash".into(), "-l".into()] });
        assert_eq!(r.runner, Runner::Direct);
        assert!(!r.confirmed_direct);
        assert_eq!(r.title.as_deref(), Some("logs"));
        assert_eq!((r.cols, r.rows), (80, 24));
    }

    #[test]
    fn a_folder_is_needed() {
        assert!(request(&Form { folder: "  ".into(), ..form() }, 80, 24).is_err());
    }
}
