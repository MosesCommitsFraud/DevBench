//! The agent programs on this host (Claude Code, Codex, OpenCode), as devbenchd finds them:
//! installed, signed in, version and newest release, how they were installed. A program with a
//! newer release is updated with the tool that installed it, its output shown as it comes. What is
//! missing shows as a command to copy: DevBench never installs a program or signs in for you.
//! Checked when the page opens, on "check again" and every 10 minutes.

use std::collections::HashMap;
use std::time::Duration;

use devbench_proto::{ProviderId, ProviderInfo, Request, Response, SignInState, UpdateState, UpdateStatus};
use gpui_kit::base::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{IconName, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::daemon::{Daemon, DaemonEvent};
use crate::issues::now;
use crate::theme::{Look, Palette, color, size};

/// How often the page asks again while it is open.
const EVERY: Duration = Duration::from_secs(600);
/// The update output kept per program.
const LOG_LINES: usize = 300;

/// What the dot and the line under a program's name say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    NotInstalled,
    Updating,
    SignedOut,
    UpdateAvailable,
    UpdateFailed,
    Ready,
}

pub fn status(p: &ProviderInfo) -> Status {
    if !p.installed {
        return Status::NotInstalled;
    }
    match p.update.status {
        UpdateStatus::Queued | UpdateStatus::Running => return Status::Updating,
        UpdateStatus::Failed => return Status::UpdateFailed,
        _ => {}
    }
    if p.sign_in.state == SignInState::SignedOut {
        Status::SignedOut
    } else if p.update_available {
        Status::UpdateAvailable
    } else {
        Status::Ready
    }
}

/// The line under a program's name in the list.
pub fn status_text(p: &ProviderInfo) -> String {
    let version = p.version.clone().unwrap_or_default();
    match status(p) {
        Status::NotInstalled => "not installed".into(),
        Status::Updating => "updating…".into(),
        Status::SignedOut => format!("{version} · signed out"),
        Status::UpdateFailed => format!("{version} · update failed"),
        Status::UpdateAvailable => format!("{version} → {}", p.latest.clone().unwrap_or_default()),
        Status::Ready => version,
    }
}

fn status_color(s: Status, p: &Palette) -> u32 {
    match s {
        Status::NotInstalled => p.ended,
        Status::Updating => p.working,
        Status::SignedOut | Status::UpdateFailed => p.danger,
        Status::UpdateAvailable => p.waiting,
        Status::Ready => p.done,
    }
}

/// "checked just now", "checked 4m ago".
pub fn checked_text(checked_at: u64, now: u64) -> String {
    match now.saturating_sub(checked_at) {
        0..60 => "checked just now".into(),
        s @ 60..3600 => format!("checked {}m ago", s / 60),
        s => format!("checked {}h ago", s / 3600),
    }
}

/// What the last update did, for the detail; None when none ran.
pub fn update_text(u: &UpdateState) -> Option<String> {
    let what = match u.status {
        UpdateStatus::Idle => return None,
        UpdateStatus::Queued => "Waits for another update through the same tool.",
        UpdateStatus::Running => "Updating…",
        UpdateStatus::Succeeded => "Updated. Running sessions keep their version; new ones get the new one.",
        UpdateStatus::Unchanged => "The update ran, but the version stayed the same.",
        UpdateStatus::Failed => "The update failed.",
    };
    Some(what.to_string())
}

/// The programs a press on "Update all" updates.
pub fn updatable(list: &[ProviderInfo]) -> usize {
    list.iter().filter(|p| p.update_available && p.install.can_update && !matches!(status(p), Status::Updating)).count()
}

pub struct ProvidersView {
    daemon: Entity<Daemon>,
    list: Vec<ProviderInfo>,
    selected: ProviderId,
    loading: bool,
    error: Option<String>,
    /// The update output per program, as it came.
    logs: HashMap<ProviderId, Vec<String>>,
    /// Programs whose e-mail address is shown.
    revealed: Vec<ProviderId>,
    _subscription: Subscription,
    _tick: Task<()>,
}

impl ProvidersView {
    pub fn new(daemon: Entity<Daemon>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.subscribe(&daemon, |this, _, event: &DaemonEvent, cx| match event {
            DaemonEvent::ProviderLog { provider, line } => {
                let log = this.logs.entry(*provider).or_default();
                log.push(line.clone());
                if log.len() > LOG_LINES {
                    log.drain(..log.len() - LOG_LINES);
                }
                cx.notify();
            }
            DaemonEvent::ProviderUpdated(info) => {
                match this.list.iter_mut().find(|p| p.id == info.id) {
                    Some(p) => *p = (**info).clone(),
                    None => this.list.push((**info).clone()),
                }
                cx.notify();
            }
            _ => {}
        });
        let tick = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(EVERY).await;
                if this.update(cx, |this, cx| this.load(false, cx)).is_err() {
                    return;
                }
            }
        });
        let mut view = ProvidersView {
            daemon,
            list: Vec::new(),
            selected: ProviderId::Claude,
            loading: false,
            error: None,
            logs: HashMap::new(),
            revealed: Vec::new(),
            _subscription: subscription,
            _tick: tick,
        };
        view.load(false, cx);
        view
    }

    /// Asks devbenchd how the programs are; `fresh` asks the npm registry again too.
    pub fn load(&mut self, fresh: bool, cx: &mut Context<Self>) {
        self.loading = true;
        cx.notify();
        let task = self.daemon.read(cx).request(Request::Providers { fresh }, cx);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(Response::Providers(list)) => {
                        this.list = list;
                        this.error = None;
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

    /// Updates one program, or every one with a newer release (`None`).
    fn update(&mut self, provider: Option<ProviderId>, window: &mut Window, cx: &mut Context<Self>) {
        match provider {
            Some(id) => {
                self.logs.remove(&id);
            }
            None => self.logs.clear(),
        }
        let task = self.daemon.read(cx).request(Request::ProviderUpdate { provider }, cx);
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(Response::Providers(list)) => this.list = list,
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

    fn header(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let checked = self.list.iter().map(|i| i.checked_at).max().map(|at| checked_text(at, now()));
        let many = updatable(&self.list);
        h_flex()
            .flex_shrink_0()
            .h(size::ROW + px(10.))
            .px_4()
            .gap_2()
            .border_b_1()
            .border_color(color(p.border))
            .text_sm()
            .child(div().font_weight(FontWeight::MEDIUM).child("Agent programs"))
            .child(div().flex_1())
            .children(checked.map(|c| div().text_xs().text_color(color(p.faint)).child(c)))
            .when(many > 1, |d| {
                d.child(
                    Button::new("update-all")
                        .small()
                        .label(format!("Update all ({many})"))
                        .on_click(cx.listener(|this, _, window, cx| this.update(None, window, cx))),
                )
            })
            .child(
                Button::new("providers-refresh")
                    .small()
                    .ghost()
                    .icon(IconName::RefreshCw)
                    .loading(self.loading)
                    .tooltip("Check again")
                    .on_click(cx.listener(|this, _, _, cx| this.load(true, cx))),
            )
    }

    fn list(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .w(px(240.))
            .flex_shrink_0()
            .h_full()
            .p_1p5()
            .gap_px()
            .border_r_1()
            .border_color(color(p.border))
            .children(self.list.iter().map(|info| {
                let (id, on, s) = (info.id, info.id == self.selected, status(info));
                h_flex()
                    .id(SharedString::from(format!("provider-{}", id.as_str())))
                    .h(px(44.))
                    .px_2()
                    .gap_2p5()
                    .rounded(size::RADIUS)
                    .cursor_pointer()
                    .when(on, |d| d.bg(color(p.active)))
                    .when(!on, |d| d.hover(|d| d.bg(color(p.hover))))
                    .child(div().size(size::DOT).flex_shrink_0().rounded_full().bg(color(status_color(s, p))))
                    .child(
                        v_flex()
                            .min_w_0()
                            .child(div().text_sm().truncate().child(info.name.clone()))
                            .child(div().text_xs().truncate().text_color(color(p.faint)).child(status_text(info))),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected = id;
                        cx.notify();
                    }))
            }))
    }

    fn detail(&self, info: &ProviderInfo, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let mono = Look::get(cx).fonts.mono.clone();
        let id = info.id;
        let row = |label: &'static str, value: AnyElement| {
            h_flex()
                .min_h(px(28.))
                .gap_3()
                .child(div().w(px(120.)).flex_shrink_0().text_color(color(p.muted)).child(label))
                .child(div().flex_1().min_w_0().child(value))
        };
        let text = |t: String| div().truncate().child(t).into_any_element();
        let section = |title: &'static str| {
            div().pt_4().pb_1().text_xs().font_weight(FontWeight::MEDIUM).text_color(color(p.muted)).child(title)
        };
        let sign_in = match info.sign_in.state {
            SignInState::SignedIn => match &info.sign_in.method {
                Some(m) => format!("Yes, with {m}"),
                None => "Yes".into(),
            },
            SignInState::SignedOut => "No".into(),
            SignInState::Unknown => "Unknown".into(),
        };
        let account = info.sign_in.email.clone().map(|email| {
            if self.revealed.contains(&id) {
                text(email)
            } else {
                div()
                    .id("reveal-email")
                    .cursor_pointer()
                    .text_color(color(p.muted))
                    .hover(|d| d.text_color(color(p.text)))
                    .child("Show e-mail")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.revealed.push(id);
                        cx.notify();
                    }))
                    .into_any_element()
            }
        });
        let version = match (&info.version, &info.latest) {
            (Some(v), Some(l)) if info.update_available => format!("{v}, {l} is out"),
            (Some(v), Some(_)) => format!("{v}, the newest"),
            (Some(v), None) => v.clone(),
            (None, _) => "—".into(),
        };
        let updating = matches!(status(info), Status::Updating);
        let update = info.update_available.then(|| {
            if info.install.can_update {
                Button::new("update-one")
                    .small()
                    .label(format!("Update to {}", info.latest.clone().unwrap_or_default()))
                    .disabled(updating)
                    .loading(updating)
                    .on_click(cx.listener(move |this, _, window, cx| this.update(Some(id), window, cx)))
                    .into_any_element()
            } else {
                div()
                    .text_xs()
                    .text_color(color(p.faint))
                    .child("DevBench cannot update this install; run the command below yourself.")
                    .into_any_element()
            }
        });
        let command = |key: String, cmd: String| {
            let copy = cmd.clone();
            h_flex()
                .h(px(30.))
                .pl_2()
                .gap_2()
                .rounded(size::RADIUS)
                .bg(color(p.raised))
                .child(div().flex_1().min_w_0().truncate().font_family(mono.clone()).text_xs().child(cmd))
                .child(
                    Button::new(SharedString::from(key))
                        .xsmall()
                        .ghost()
                        .icon(IconName::Copy)
                        .tooltip("Copy")
                        .on_click(move |_, window, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                            window.push_notification(Notification::success("Copied."), cx);
                        }),
                )
        };
        let log = self.logs.get(&id).filter(|l| !l.is_empty());
        let update_state = update_text(&info.update);
        v_flex()
            .id("provider-detail")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .px_6()
            .py_4()
            .text_sm()
            .child(
                h_flex()
                    .gap_3()
                    .pb_2()
                    .child(div().text_lg().font_weight(FontWeight::MEDIUM).child(info.name.clone()))
                    .child(div().flex_1())
                    .children(update),
            )
            .child(row("Installed", text(if info.installed { info.install.label.clone() } else { "No".into() })))
            .children(info.path.clone().map(|path| row("Program", text(path))))
            .child(row("Version", text(version)))
            .child(row("Signed in", text(sign_in)))
            .children(account.map(|a| row("Account", a)))
            .children(info.install.note.clone().map(|n| div().pt_1().text_xs().text_color(color(p.muted)).child(n)))
            .when(!info.setup.is_empty(), |d| {
                d.child(section("Set up")).children(info.setup.iter().enumerate().map(|(i, step)| {
                    v_flex()
                        .gap_1()
                        .pb_2()
                        .child(div().text_xs().text_color(color(p.muted)).child(step.label.clone()))
                        .child(command(format!("setup-{i}"), step.command.clone()))
                }))
            })
            .when(info.update_available || update_state.is_some(), |d| {
                d.child(section("Update"))
                    .children(info.install.update_command.clone().map(|c| command("update-cmd".into(), c)))
                    .children(update_state.map(|t| {
                        let failed = info.update.status == UpdateStatus::Failed;
                        div().pt_2().text_xs().text_color(color(if failed { p.danger } else { p.muted })).child(t)
                    }))
                    .children(
                        info.update.message.clone().filter(|_| log.is_none()).map(|m| {
                            div().pt_1().text_xs().font_family(mono.clone()).text_color(color(p.muted)).child(m)
                        }),
                    )
            })
            .children(log.map(|lines| {
                v_flex()
                    .mt_2()
                    .p_2()
                    .gap_0p5()
                    .rounded(size::RADIUS)
                    .bg(color(p.raised))
                    .font_family(mono.clone())
                    .text_xs()
                    .text_color(color(p.muted))
                    .children(lines.iter().map(|l| div().child(l.clone())))
            }))
    }
}

impl Render for ProvidersView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Look::get(cx).palette.clone();
        let header = self.header(&p, cx).into_any_element();
        let selected = self.list.iter().find(|i| i.id == self.selected).or(self.list.first()).cloned();
        let body = match (selected, &self.error) {
            (None, Some(e)) => div().p_4().text_sm().text_color(color(p.danger)).child(e.clone()).into_any_element(),
            (None, None) => {
                div().p_4().text_sm().text_color(color(p.faint)).child("Asking the agent programs …").into_any_element()
            }
            (Some(info), error) => v_flex()
                .flex_1()
                .min_h_0()
                .children(error.clone().map(|e| div().px_4().py_2().text_xs().text_color(color(p.danger)).child(e)))
                .child(
                    h_flex()
                        .flex_1()
                        .min_h_0()
                        .items_start()
                        .child(self.list(&p, cx))
                        .child(self.detail(&info, &p, cx)),
                )
                .into_any_element(),
        };
        v_flex().size_full().child(header).child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::{Status, checked_text, status, status_text, updatable, update_text};
    use devbench_proto::{
        Install, InstallKind, ProviderId, ProviderInfo, SignIn, SignInState, UpdateState, UpdateStatus,
    };

    fn info(installed: bool, signed: SignInState, update: bool, can: bool) -> ProviderInfo {
        ProviderInfo {
            id: ProviderId::Claude,
            name: "Claude Code".into(),
            installed,
            path: None,
            version: installed.then(|| "2.1.0".into()),
            latest: Some("2.2.0".into()),
            update_available: update,
            sign_in: SignIn { state: signed, method: None, email: None },
            install: Install {
                kind: InstallKind::Npm,
                label: "installed with npm".into(),
                update_command: None,
                can_update: can,
                note: None,
            },
            setup: Vec::new(),
            update: UpdateState::default(),
            checked_at: 0,
        }
    }

    #[test]
    fn the_status_names_the_most_pressing_thing() {
        assert_eq!(status(&info(false, SignInState::Unknown, false, false)), Status::NotInstalled);
        assert_eq!(status(&info(true, SignInState::SignedOut, true, true)), Status::SignedOut);
        assert_eq!(status(&info(true, SignInState::SignedIn, true, true)), Status::UpdateAvailable);
        assert_eq!(status_text(&info(true, SignInState::SignedIn, true, true)), "2.1.0 → 2.2.0");
        assert_eq!(status_text(&info(true, SignInState::SignedIn, false, true)), "2.1.0");
        let mut running = info(true, SignInState::SignedOut, true, true);
        running.update.status = UpdateStatus::Running;
        assert_eq!(status(&running), Status::Updating);
        assert_eq!(updatable(&[running, info(true, SignInState::SignedIn, true, true)]), 1);
        assert_eq!(updatable(&[info(true, SignInState::SignedIn, true, false)]), 0);
    }

    #[test]
    fn times_and_update_states_in_words() {
        assert_eq!(checked_text(1000, 1030), "checked just now");
        assert_eq!(checked_text(1000, 1000 + 240), "checked 4m ago");
        assert_eq!(checked_text(1000, 1000 + 7300), "checked 2h ago");
        assert_eq!(update_text(&UpdateState::default()), None);
        let failed = UpdateState { status: UpdateStatus::Failed, ..Default::default() };
        assert_eq!(update_text(&failed).as_deref(), Some("The update failed."));
    }
}
