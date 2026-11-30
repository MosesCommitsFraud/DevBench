//! The servers page: every server from the config with its state and figures, its VMs below
//! it, and what the user can do with them: wake a server, restart or shut it down, start and
//! stop VMs, choose which start with the server.

use std::collections::HashSet;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use devbench_core::config::{Machine, Vm};
use devbench_core::error::HostKeyProblem;
use devbench_core::server::{self, ServerCheck};
use devbench_core::status::{MachineStatus, VmStatus};
use devbench_core::{PowerAction, VmAction};
use gpui_kit::base::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{IconName, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::app::Workspace;
use crate::machines::{Check, Live, Machines, State, bytes, duration, preview_key, rate};
use crate::terminal::RemoteTarget;
use crate::theme::{Look, Palette, color, size};
use devbench_core::guest::GuestStats;

pub struct ServersView {
    machines: Entity<Machines>,
    workspace: WeakEntity<Workspace>,
    /// Actions under way, by "<machine>" or "<machine>/<vm>": their buttons are disabled.
    busy: HashSet<String>,
    _subscription: Subscription,
}

/// The line under a server's name.
pub fn summary(m: &Machine, live: &Live, now: Instant) -> String {
    if let Some(p) = &live.pending {
        return p.label.to_string();
    }
    let facts = |s: &MachineStatus| {
        [s.os.clone(), s.ip.clone(), format!("up {}", duration(s.uptime_secs))]
            .into_iter()
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join(" · ")
    };
    match (live.state(now), &live.status) {
        (State::Checking, _) => "Checking…".into(),
        (State::Online, Some(s)) => facts(s),
        (State::NotResponding(for_), Some(_)) => {
            format!("Not responding for {}, figures from before", duration(for_.as_secs().max(1)))
        }
        _ if live.host_key.is_some() => "Its host key needs your decision".into(),
        _ if m.mac.trim().is_empty() => "Off or out of reach".into(),
        _ => "Off or out of reach. Wake-on-LAN can start it.".into(),
    }
}

/// What a setup step is called on the page.
pub fn part_label(id: &str) -> &str {
    match id {
        "libvirt" => "VMs (KVM and libvirt)",
        "power" => "Shut down and restart from DevBench",
        "desktop" => "Virtual desktop over VNC",
        other => other,
    }
}

/// The line about a server's updates: how many wait, whether a restart is needed, how the last
/// update DevBench ran went. `now` is Unix seconds.
pub fn updates_text(c: &ServerCheck, updating: bool, now: u64) -> String {
    let mut parts = Vec::new();
    match (c.updates, c.snap_updates) {
        (0, 0) => parts.push("Up to date".to_string()),
        (n, snaps) => {
            let mut text = String::new();
            if n > 0 {
                text = format!("{n} update{}", if n == 1 { "" } else { "s" });
                if c.security_updates > 0 {
                    text.push_str(&format!(", {} for security", c.security_updates));
                }
            }
            if snaps > 0 {
                if !text.is_empty() {
                    text.push_str(", ");
                }
                text.push_str(&format!("{snaps} snap{}", if snaps == 1 { "" } else { "s" }));
            }
            parts.push(text);
        }
    }
    if c.reboot_required {
        parts.push("restart needed".into());
    }
    if let Some(last) = c.last_update.as_ref().filter(|_| !updating) {
        parts.push(match (last.code, last.finished) {
            (Some(0), Some(at)) => format!("last update {} ago", duration(now.saturating_sub(at))),
            (Some(0), None) => "last update went through".into(),
            (Some(code), _) => format!("last update stopped at an error ({code})"),
            (None, _) => "last update did not finish".into(),
        });
    }
    parts.join(" · ")
}

/// The line about a VM: its state (or what it is about to do) and figures.
pub fn vm_line(vs: Option<&VmStatus>, pending: Option<&str>, server_up: bool) -> String {
    let Some(vs) = vs.filter(|_| server_up) else {
        return if server_up { "Not found by libvirt".into() } else { "Unknown while the server is off".into() };
    };
    let state = pending
        .map_or_else(|| if vs.state.is_empty() { "unknown".to_string() } else { vs.state.clone() }, str::to_string);
    let mut parts = vec![state];
    if let Some(e) = &vs.error {
        parts.push(e.clone());
        return parts.join(" · ");
    }
    if vs.vcpus > 0 {
        parts.push(format!("{} vCPU{}", vs.vcpus, if vs.vcpus == 1 { "" } else { "s" }));
    }
    if vs.memory > 0 {
        parts.push(bytes(vs.memory));
    }
    if vs.running {
        if let Some(cpu) = vs.cpu_percent {
            parts.push(format!("CPU {cpu:.0}%"));
        }
        if !vs.ip.is_empty() {
            parts.push(vs.ip.clone());
        }
    }
    parts.join(" · ")
}

impl ServersView {
    pub fn new(machines: Entity<Machines>, workspace: WeakEntity<Workspace>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&machines, |_, _, cx| cx.notify());
        ServersView { machines, workspace, busy: HashSet::new(), _subscription: subscription }
    }

    /// Runs a setup step or the update in a terminal on the server, after showing its script.
    /// The update log needs no question: it only reads.
    fn run_step(&mut self, m: &Machine, step: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let target = RemoteTarget { machine: m.id.clone(), vm: None, step: Some(step.to_string()) };
        let name = m.name.clone();
        let tab = match step {
            "updates" => format!("Updates · {name}"),
            "update-log" => format!("Update log · {name}"),
            _ => format!("Setup · {name}"),
        };
        if step == "update-log" {
            self.workspace.update(cx, |w, cx| w.open_shell(target, tab, window, cx)).ok();
            return;
        }
        let Some(script) = server::script(step) else { return };
        let (title, text) = match step {
            "updates" => (
                format!("Update {name}?"),
                "Installs all package and snap updates. It runs on the server as a service of its own, so it \
                 goes on if the terminal closes.",
            ),
            _ => (format!("Set up {} on {name}?", part_label(step)), "Installs and sets up what this needs."),
        };
        let workspace = self.workspace.clone();
        let mono = Look::get(cx).fonts.mono.clone();
        window.open_dialog(cx, move |dialog, _, cx| {
            let p = Look::get(cx).palette.clone();
            let (workspace, target, tab) = (workspace.clone(), target.clone(), tab.clone());
            dialog.title(title.clone()).w(px(640.)).child(
                v_flex()
                    .gap_3()
                    .text_sm()
                    .child(div().text_color(color(p.muted)).child(text))
                    .child(
                        div()
                            .text_xs()
                            .text_color(color(p.faint))
                            .child("It runs in a terminal on the server, where sudo asks for your password. DevBench does not see it."),
                    )
                    .child(
                        div()
                            .id("step-script")
                            .max_h(px(300.))
                            .overflow_y_scroll()
                            .p_3()
                            .rounded(size::RADIUS)
                            .bg(color(p.raised))
                            .font_family(mono.clone())
                            .text_xs()
                            .child(script.clone()),
                    )
                    .child(
                        h_flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new("step-cancel")
                                    .small()
                                    .ghost()
                                    .label("Cancel")
                                    .on_click(|_, window, cx| window.close_dialog(cx)),
                            )
                            .child(Button::new("step-run").small().primary().label("Run in terminal").on_click(
                                move |_, window, cx| {
                                    window.close_dialog(cx);
                                    let (target, tab) = (target.clone(), tab.clone());
                                    workspace.update(cx, |w, cx| w.open_shell(target, tab, window, cx)).ok();
                                },
                            )),
                    ),
            )
        });
    }

    /// What the server lacks and which updates wait, with the steps that change it.
    fn setup(
        &self,
        m: &Machine,
        check: Option<&Check>,
        updating: bool,
        p: &Palette,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let check = check?;
        let id = m.id.clone();
        let recheck = Button::new(SharedString::from(format!("recheck-{}", m.id)))
            .xsmall()
            .ghost()
            .icon(IconName::RefreshCw)
            .tooltip("Check again")
            .disabled(check.running)
            .on_click(cx.listener(move |this, _, _, cx| {
                let id = id.clone();
                this.machines.update(cx, |ms, cx| ms.check(&id, cx));
            }));
        let line = |text: String, tone: u32| div().flex_1().min_w_0().truncate().text_color(color(tone)).child(text);
        let row = || h_flex().h(px(24.)).pl(size::DOT + px(8.)).gap_2().text_xs();
        let Some(r) = &check.result else {
            let text = match &check.error {
                Some(e) => format!("Could not check the server: {e}"),
                None => "Checking for updates…".to_string(),
            };
            return Some(row().child(line(text, p.faint)).child(recheck).into_any_element());
        };
        if !r.apt {
            return Some(
                row().child(line("Setup and updates need apt (Debian, Ubuntu).".into(), p.faint)).into_any_element(),
            );
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let waiting = r.updates > 0 || r.snap_updates > 0;
        let (m1, m2, m3) = (m.clone(), m.clone(), m.clone());
        let updates = row()
            .child(line(updates_text(r, updating, now), if waiting { p.text } else { p.muted }))
            .when(updating, |d| {
                d.child(
                    Button::new(SharedString::from(format!("follow-{}", m.id)))
                        .xsmall()
                        .label("Follow")
                        .on_click(cx.listener(move |this, _, window, cx| this.run_step(&m1, "update-log", window, cx))),
                )
            })
            .when(!updating && waiting, |d| {
                d.child(
                    Button::new(SharedString::from(format!("update-{}", m.id)))
                        .xsmall()
                        .label("Update…")
                        .on_click(cx.listener(move |this, _, window, cx| this.run_step(&m2, "updates", window, cx))),
                )
            })
            .when(!updating && r.last_update.is_some(), |d| {
                d.child(
                    Button::new(SharedString::from(format!("log-{}", m.id)))
                        .xsmall()
                        .ghost()
                        .label("Log")
                        .on_click(cx.listener(move |this, _, window, cx| this.run_step(&m3, "update-log", window, cx))),
                )
            })
            .child(recheck);
        let missing = r.parts.iter().filter(|part| !part.ok).map(|part| {
            let (m, step) = (
                m.clone(),
                match part.id.as_str() {
                    "libvirt" => "libvirt",
                    "power" => "power",
                    _ => "desktop",
                },
            );
            row()
                .child(div().flex_1().min_w_0().truncate().text_color(color(p.muted)).child(format!(
                    "{}: {}",
                    part_label(&part.id),
                    part.detail
                )))
                .child(
                    Button::new(SharedString::from(format!("setup-{}-{}", m.id, part.id)))
                        .xsmall()
                        .label("Set up…")
                        .on_click(cx.listener(move |this, _, window, cx| this.run_step(&m, step, window, cx))),
                )
        });
        Some(v_flex().children(missing).child(updates).into_any_element())
    }

    /// Opens the server's desktop, or a VM's screen.
    fn screen(&mut self, machine: &str, vm: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let target = RemoteTarget { machine: machine.to_string(), vm: vm.map(str::to_string), step: None };
        let title = self.machines.read(cx).target_title(&target);
        self.workspace.update(cx, |w, cx| w.open_screen(target, title, window, cx)).ok();
    }

    /// Opens a terminal on the server, or in one of its guests.
    fn terminal(&mut self, machine: &str, vm: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let target = RemoteTarget { machine: machine.to_string(), vm: vm.map(str::to_string), step: None };
        let title = self.machines.read(cx).target_title(&target);
        self.workspace.update(cx, |w, cx| w.open_shell(target, title, window, cx)).ok();
    }

    /// Runs an action, keeps its buttons disabled meanwhile, and says how it went.
    fn run(
        &mut self,
        key: String,
        task: Task<anyhow::Result<()>>,
        done: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.busy.insert(key.clone());
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                this.busy.remove(&key);
                match result {
                    Ok(()) => {
                        if let Some(text) = done {
                            window.push_notification(Notification::success(text), cx);
                        }
                    }
                    Err(e) => window.push_notification(Notification::error(format!("{e:#}")), cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn wake(&mut self, m: &Machine, window: &mut Window, cx: &mut Context<Self>) {
        let task = self.machines.update(cx, |ms, cx| ms.wake(&m.id, cx));
        self.run(m.id.clone(), task, Some(format!("Wake-on-LAN sent to {}.", m.name)), window, cx);
    }

    fn power(&mut self, m: Machine, action: PowerAction, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let (title, text, ok) = match action {
            PowerAction::Poweroff => (
                format!("Shut down {}?", m.name),
                "Its VMs stop with it. Wake-on-LAN can start it again, if it is set up.",
                "Shut down",
            ),
            PowerAction::Reboot => (format!("Restart {}?", m.name), "Its VMs stop and start again with it.", "Restart"),
        };
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (this, m) = (this.clone(), m.clone());
            alert.title(title.clone()).description(text).confirm().ok_text(ok).on_ok(move |_, window, cx| {
                let m = m.clone();
                this.update(cx, |v, cx| {
                    let task = v.machines.update(cx, |ms, cx| ms.power(&m.id, action, cx));
                    v.run(m.id.clone(), task, None, window, cx);
                })
                .ok();
                true
            })
        });
    }

    fn vm_action(&mut self, m: &Machine, vm: Vm, action: VmAction, window: &mut Window, cx: &mut Context<Self>) {
        let key = format!("{}/{}", m.id, vm.id);
        let confirm = match action {
            VmAction::Shutdown => {
                Some((format!("Shut down {}?", vm.name), "The guest is asked to shut down.", "Shut down"))
            }
            VmAction::Destroy => Some((
                format!("Turn {} off?", vm.name),
                "Like pulling the plug: what the guest has not saved is lost.",
                "Turn off",
            )),
            _ => None,
        };
        let Some((title, text, ok)) = confirm else {
            let task = self.machines.update(cx, |ms, cx| ms.vm_action(&m.id, &vm.id, action, cx));
            self.run(key, task, None, window, cx);
            return;
        };
        let (this, id) = (cx.entity().downgrade(), m.id.clone());
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (this, id, vm_id, key) = (this.clone(), id.clone(), vm.id.clone(), key.clone());
            alert.title(title.clone()).description(text).confirm().ok_text(ok).on_ok(move |_, window, cx| {
                let (id, vm_id, key) = (id.clone(), vm_id.clone(), key.clone());
                this.update(cx, |v, cx| {
                    let task = v.machines.update(cx, |ms, cx| ms.vm_action(&id, &vm_id, action, cx));
                    v.run(key, task, None, window, cx);
                })
                .ok();
                true
            })
        });
    }

    fn autostart(&mut self, m: &Machine, vm: &Vm, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let task = self.machines.update(cx, |ms, cx| ms.vm_autostart(&m.id, &vm.id, on, cx));
        self.run(format!("{}/{}", m.id, vm.id), task, None, window, cx);
    }

    /// Asks whether to trust a server's host key that DevBench does not know yet.
    fn trust(&mut self, m: &Machine, key: HostKeyProblem, window: &mut Window, cx: &mut Context<Self>) {
        let (machines, id, name) = (self.machines.clone(), m.id.clone(), m.name.clone());
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (machines, id, key) = (machines.clone(), id.clone(), key.clone());
            alert
                .title(format!("Trust the host key of {name}?"))
                .description(format!(
                    "{}:{} shows the key {}. Trust it if it is the key of your server; DevBench then remembers it.",
                    key.host, key.port, key.fingerprint
                ))
                .confirm()
                .ok_text("Trust")
                .on_ok(move |_, window, cx| {
                    if let Err(e) = machines.update(cx, |ms, _| ms.trust(&id, &key)) {
                        window.push_notification(Notification::error(format!("{e:#}")), cx);
                    }
                    true
                })
        });
    }

    fn header(&self, count: usize, p: &Palette, cx: &Context<Self>) -> impl IntoElement {
        h_flex()
            .flex_shrink_0()
            .h(size::ROW + px(10.))
            .px_4()
            .gap_2()
            .border_b_1()
            .border_color(color(p.border))
            .text_sm()
            .child(div().font_weight(FontWeight::MEDIUM).child("Servers"))
            .when(count > 0, |d| d.child(div().text_color(color(p.faint)).child(count.to_string())))
            .child(div().flex_1())
            .child(self.add_buttons(cx))
    }

    fn add_buttons(&self, cx: &Context<Self>) -> impl IntoElement {
        h_flex()
            .gap_1()
            .child(
                Button::new("agent-activity")
                    .small()
                    .ghost()
                    .label("Agent activity")
                    .on_click(|_, window, cx| crate::activity::open(window, cx)),
            )
            .child(Button::new("import-ssh").small().ghost().label("Import from SSH config…").on_click(
                cx.listener(|this, _, window, cx| crate::settings::import_from_ssh(this.machines.clone(), window, cx)),
            ))
            .child(Button::new("add-server").small().label("Add server…").on_click(
                cx.listener(|this, _, window, cx| {
                    crate::settings::edit_server(this.machines.clone(), None, window, cx)
                }),
            ))
    }

    /// Asks before taking a server out of DevBench (the server itself stays as it is).
    fn remove(&mut self, m: Machine, window: &mut Window, cx: &mut Context<Self>) {
        let machines = self.machines.clone();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let (machines, m) = (machines.clone(), m.clone());
            alert
                .title(format!("Remove {} from DevBench?", m.name))
                .description("Only its entry goes, with its VMs. The server itself is not touched.")
                .confirm()
                .ok_text("Remove")
                .on_ok(move |_, window, cx| {
                    let task = machines.update(cx, |ms, cx| ms.remove_machine(&m.id, cx));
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

    fn machine(&self, m: &Machine, live: &Live, now: Instant, p: &Palette, cx: &Context<Self>) -> impl IntoElement {
        let state = live.state(now);
        let online = state == State::Online;
        let busy = self.busy.contains(&m.id);
        let dot = match state {
            _ if live.pending.is_some() => p.working,
            State::Online => p.done,
            State::NotResponding(_) => p.waiting,
            State::Checking => p.faint,
            State::Offline => p.ended,
        };
        let this = cx.entity().downgrade();
        let menu_machine = m.clone();
        let actions = h_flex()
            .gap_1()
            .when(state == State::Offline && !m.mac.trim().is_empty(), |d| {
                let m = m.clone();
                d.child(
                    Button::new(SharedString::from(format!("wake-{}", m.id)))
                        .small()
                        .label("Wake")
                        .disabled(busy || live.pending.is_some())
                        .on_click(cx.listener(move |this, _, window, cx| this.wake(&m, window, cx))),
                )
            })
            .when(online && m.desktop_vnc_port != 0, |d| {
                let id = m.id.clone();
                d.child(
                    Button::new(SharedString::from(format!("desktop-{}", m.id)))
                        .small()
                        .ghost()
                        .icon(gpui_kit::assets::IconName::Monitor)
                        .tooltip("Desktop")
                        .on_click(cx.listener(move |this, _, window, cx| this.screen(&id, None, window, cx))),
                )
            })
            .when(online, |d| {
                let id = m.id.clone();
                d.child(
                    Button::new(SharedString::from(format!("terminal-{}", m.id)))
                        .small()
                        .ghost()
                        .icon(IconName::SquareTerminal)
                        .tooltip("Terminal")
                        .on_click(cx.listener(move |this, _, window, cx| this.terminal(&id, None, window, cx))),
                )
            })
            .child(
                Button::new(SharedString::from(format!("power-{}", m.id)))
                    .small()
                    .ghost()
                    .icon(IconName::Ellipsis)
                    .disabled(busy)
                    .dropdown_menu(move |menu, _, _| {
                        let item = |label: &'static str, action: PowerAction| {
                            let (this, m) = (this.clone(), menu_machine.clone());
                            PopupMenuItem::new(label).on_click(move |_, window, cx| {
                                let m = m.clone();
                                this.update(cx, |v, cx| v.power(m, action, window, cx)).ok();
                            })
                        };
                        let edit = {
                            let (this, m) = (this.clone(), menu_machine.clone());
                            PopupMenuItem::new("Edit…").on_click(move |_, window, cx| {
                                if let Some(v) = this.upgrade() {
                                    let machines = v.read(cx).machines.clone();
                                    crate::settings::edit_server(machines, Some(m.clone()), window, cx);
                                }
                            })
                        };
                        let remove = {
                            let (this, m) = (this.clone(), menu_machine.clone());
                            PopupMenuItem::new("Remove…").on_click(move |_, window, cx| {
                                let m = m.clone();
                                this.update(cx, |v, cx| v.remove(m, window, cx)).ok();
                            })
                        };
                        let ports = {
                            let (this, id) = (this.clone(), menu_machine.id.clone());
                            PopupMenuItem::new("Forward ports…").on_click(move |_, window, cx| {
                                if let Some(v) = this.upgrade() {
                                    let machines = v.read(cx).machines.clone();
                                    crate::ports::open(machines, id.clone(), None, window, cx);
                                }
                            })
                        };
                        let menu = menu.item(edit);
                        let menu = if online {
                            menu.item(ports)
                                .separator()
                                .item(item("Restart…", PowerAction::Reboot))
                                .item(item("Shut down…", PowerAction::Poweroff))
                        } else {
                            menu
                        };
                        menu.separator().item(remove)
                    }),
            );

        let figures = live.status.as_ref().filter(|s| s.online).map(|s| self.figures(s, p));
        let updating = live.status.as_ref().filter(|s| s.online).and_then(|s| s.updating.as_ref()).map(|u| {
            let text = match (u.devbench, u.line.is_empty()) {
                (true, true) => "DevBench is installing updates".to_string(),
                (true, false) => format!("Installing updates: {}", u.line),
                (false, _) => format!("System updates are running ({})", u.process),
            };
            div().text_xs().text_color(color(p.working)).truncate().child(text)
        });
        let trouble = match (&live.host_key, &live.error) {
            (Some(key), _) if !key.changed => {
                let (m, key) = (m.clone(), key.clone());
                Some(
                    h_flex()
                        .gap_2()
                        .text_xs()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_color(color(p.muted))
                                .child(format!("New host key {}", key.fingerprint)),
                        )
                        .child(
                            Button::new(SharedString::from(format!("trust-{}", m.id)))
                                .xsmall()
                                .label("Trust…")
                                .on_click(
                                    cx.listener(move |this, _, window, cx| this.trust(&m, key.clone(), window, cx)),
                                ),
                        )
                        .into_any_element(),
                )
            }
            (Some(key), _) => {
                Some(div().text_xs().text_color(color(p.danger)).child(key.to_string()).into_any_element())
            }
            (None, Some(e)) if !online => {
                Some(div().text_xs().text_color(color(p.faint)).line_clamp(2).child(e.clone()).into_any_element())
            }
            _ => None,
        };

        let server_up = matches!(state, State::Online | State::NotResponding(_));
        let vms = m
            .vms
            .iter()
            .map(|vm| {
                v_flex()
                    .child(self.vm_row(m, vm, live, server_up, p, cx))
                    .children(self.vm_detail(m, vm, live, p, cx))
                    .into_any_element()
            })
            .collect::<Vec<_>>();

        v_flex()
            .px_4()
            .py_3()
            .gap_2()
            .border_b_1()
            .border_color(color(p.border))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().size(size::DOT).flex_shrink_0().rounded_full().bg(color(dot)))
                    .child(crate::identity::tile(&m.name, &m.color, 20., p))
                    .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(m.name.clone()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(color(p.muted))
                            .child(summary(m, live, now)),
                    )
                    .child(actions),
            )
            .children(figures)
            .children(self.desktop_picture(m, p, cx))
            .children(updating)
            .children(self.forwards(m, p, cx))
            .children(
                online
                    .then(|| {
                        let updating =
                            live.status.as_ref().and_then(|s| s.updating.as_ref()).is_some_and(|u| u.devbench);
                        self.setup(m, self.machines.read(cx).checks.get(&m.id), updating, p, cx)
                    })
                    .flatten(),
            )
            .children(trouble)
            .when(!vms.is_empty(), |d| d.child(v_flex().gap_px().children(vms)))
    }

    /// The ports of the server and its guests forwarded to this PC, each with a link.
    fn forwards(&self, m: &Machine, p: &Palette, cx: &Context<Self>) -> Option<impl IntoElement> {
        let list = self.machines.read(cx).forwards_on(&m.id);
        if list.is_empty() {
            return None;
        }
        Some(h_flex().pl(size::DOT + px(8.)).gap_3().flex_wrap().text_xs().children(list.into_iter().map(|f| {
            let on = f.vm.as_ref().and_then(|v| m.vms.iter().find(|x| x.id == *v)).map(|v| format!(" in {}", v.name));
            let url = format!("http://localhost:{}", f.local_port);
            div()
                .id(SharedString::from(format!("fwd-{}", f.id)))
                .cursor_pointer()
                .text_color(color(if f.error.is_some() { p.danger } else { p.muted }))
                .hover(|d| d.text_color(color(p.text)).underline())
                .child(format!("{}{}", crate::ports::forward_text(&f), on.unwrap_or_default()))
                .on_click(move |_, _, cx| cx.open_url(&url))
        })))
    }

    fn figures(&self, s: &MachineStatus, p: &Palette) -> impl IntoElement {
        let meter =
            |label: &'static str, share: f64, text: String| {
                h_flex()
                    .gap_2()
                    .child(div().w(px(56.)).text_color(color(p.faint)).child(label))
                    .child(div().w(px(48.)).h(px(4.)).rounded_full().bg(color(p.border_strong)).child(
                        div().h_full().rounded_full().bg(color(p.muted)).w(relative(share.clamp(0.0, 1.0) as f32)),
                    ))
                    .child(div().text_color(color(p.muted)).child(text))
            };
        let mem_used = s.mem_total.saturating_sub(s.mem_available);
        let share = |a: u64, b: u64| if b == 0 { 0.0 } else { a as f64 / b as f64 };
        h_flex()
            .pl(size::DOT + px(8.))
            .gap_6()
            .flex_wrap()
            .text_xs()
            .child(meter(
                "CPU",
                s.cpu_percent / 100.0,
                if s.cpus > 0 {
                    format!("{:.0}% of {}", s.cpu_percent, s.cpus)
                } else {
                    format!("{:.0}%", s.cpu_percent)
                },
            ))
            .child(meter(
                "Memory",
                share(mem_used, s.mem_total),
                format!("{} / {}", bytes(mem_used), bytes(s.mem_total)),
            ))
            .child(meter(
                "Disk",
                share(s.disk_used, s.disk_total),
                format!("{} / {}", bytes(s.disk_used), bytes(s.disk_total)),
            ))
            .child(h_flex().gap_2().child(div().text_color(color(p.faint)).child("Network")).child(
                div().text_color(color(p.muted)).child(format!("↓ {}  ↑ {}", rate(s.net_rx_rate), rate(s.net_tx_rate))),
            ))
    }

    /// A live picture that opens the screen when clicked.
    fn picture(
        &self,
        image: std::sync::Arc<RenderImage>,
        (w, h): (f32, f32),
        (machine, vm): (&str, Option<&str>),
        p: &Palette,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let (machine, vm) = (machine.to_string(), vm.map(str::to_string));
        div()
            .id(SharedString::from(format!("picture-{}", preview_key(&machine, vm.as_deref()))))
            .w(px(w))
            .h(px(h))
            .flex_shrink_0()
            .rounded(size::RADIUS)
            .overflow_hidden()
            .border_1()
            .border_color(color(p.border))
            .bg(color(p.panel))
            .cursor_pointer()
            .hover(|d| d.border_color(color(p.border_strong)))
            .child(img(image).size_full().object_fit(ObjectFit::Contain))
            .on_click(cx.listener(move |this, _, window, cx| this.screen(&machine, vm.as_deref(), window, cx)))
    }

    /// The server's own desktop, as a small live picture.
    fn desktop_picture(&self, m: &Machine, p: &Palette, cx: &Context<Self>) -> Option<impl IntoElement> {
        let image = self.machines.read(cx).previews.get(&preview_key(&m.id, None))?.image.clone()?;
        Some(h_flex().pl(size::DOT + px(8.)).child(self.picture(image, (192., 108.), (&m.id, None), p, cx)))
    }

    /// Under a running VM: its screen as a small live picture, and what the guest reports.
    fn vm_detail(
        &self,
        m: &Machine,
        vm: &Vm,
        live: &Live,
        p: &Palette,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement> {
        let running =
            live.status.as_ref().and_then(|s| s.vms.iter().find(|v| v.id == vm.id)).is_some_and(|v| v.running);
        if !running {
            return None;
        }
        let key = preview_key(&m.id, Some(&vm.id));
        let machines = self.machines.read(cx);
        let image = machines.previews.get(&key).and_then(|x| x.image.clone());
        let picture_error = machines.previews.get(&key).and_then(|x| x.error.clone()).filter(|_| image.is_none());
        let guest = machines.guests.get(&key).cloned().unwrap_or_default();
        let mut lines: Vec<(String, u32)> =
            guest.stats.as_ref().map(guest_lines).unwrap_or_default().into_iter().map(|l| (l, p.muted)).collect();
        if let (Some(e), None) = (&guest.error, &guest.stats) {
            lines.push((format!("The guest did not answer: {e}"), p.faint));
        }
        if let Some(e) = picture_error {
            lines.push((format!("No picture: {e}"), p.faint));
        }
        if image.is_none() && lines.is_empty() {
            return None;
        }
        Some(
            h_flex()
                .pl(size::DOT + px(48.))
                .pb_2()
                .gap_3()
                .items_start()
                .children(image.map(|image| self.picture(image, (160., 90.), (&m.id, Some(&vm.id)), p, cx)))
                .child(
                    v_flex()
                        .min_w_0()
                        .gap_0p5()
                        .text_xs()
                        .children(lines.into_iter().map(|(l, c)| div().line_clamp(2).text_color(color(c)).child(l))),
                ),
        )
    }

    fn vm_row(
        &self,
        m: &Machine,
        vm: &Vm,
        live: &Live,
        server_up: bool,
        p: &Palette,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let vs = live.status.as_ref().and_then(|s| s.vms.iter().find(|v| v.id == vm.id));
        let pending = live.vm_pending.get(&vm.id).map(|p| p.label);
        let key = format!("{}/{}", m.id, vm.id);
        let busy = self.busy.contains(&key) || pending.is_some();
        let running = vs.is_some_and(|v| v.running);
        let dot = match vs {
            _ if !server_up => p.ended,
            _ if pending.is_some() => p.working,
            Some(v) if v.error.is_some() => p.danger,
            Some(v) if v.running => p.done,
            _ => p.ended,
        };
        let id = |what: &str| SharedString::from(format!("{what}-{key}"));
        let can_act = server_up && vs.is_some_and(|v| v.error.is_none());
        let this = cx.entity().downgrade();
        let (menu_machine, menu_vm) = (m.clone(), vm.clone());

        h_flex()
            .h(size::ROW)
            .pl(size::DOT + px(8.))
            .gap_2()
            .text_sm()
            .child(div().size(px(6.)).flex_shrink_0().rounded_full().bg(color(dot)))
            .child(crate::identity::tile(&vm.name, &vm.color, 18., p))
            .child(div().w(px(140.)).flex_shrink_0().truncate().child(vm.name.clone()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(color(p.muted))
                    .child(vm_line(vs, pending, server_up)),
            )
            .when(can_act, |d| {
                let (m, vm) = (m.clone(), vm.clone());
                let on = vs.is_some_and(|v| v.autostart);
                d.child(
                    Checkbox::new(id("autostart"))
                        .small()
                        .label("Starts with the server")
                        .checked(on)
                        .disabled(busy)
                        .on_click(
                            cx.listener(move |this, on: &bool, window, cx| this.autostart(&m, &vm, *on, window, cx)),
                        ),
                )
            })
            .when(can_act && !running, |d| {
                let (m, vm) = (m.clone(), vm.clone());
                d.child(Button::new(id("start")).xsmall().label("Start").disabled(busy).on_click(
                    cx.listener(move |this, _, window, cx| this.vm_action(&m, vm.clone(), VmAction::Start, window, cx)),
                ))
            })
            .when(can_act && running && vm.vnc_mode != devbench_core::config::VncMode::None, |d| {
                let (machine, guest) = (m.id.clone(), vm.id.clone());
                d.child(
                    Button::new(id("vm-screen"))
                        .xsmall()
                        .ghost()
                        .icon(gpui_kit::assets::IconName::Monitor)
                        .tooltip("Screen")
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.screen(&machine, Some(&guest), window, cx)),
                        ),
                )
            })
            .when(can_act && running && !vm.guest_ssh_user.trim().is_empty(), |d| {
                let (machine, guest) = (m.id.clone(), vm.id.clone());
                d.child(
                    Button::new(id("vm-terminal"))
                        .xsmall()
                        .ghost()
                        .icon(IconName::SquareTerminal)
                        .tooltip("Terminal in the guest")
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.terminal(&machine, Some(&guest), window, cx)),
                        ),
                )
            })
            .when(can_act && running, |d| {
                d.child(
                    Button::new(id("vm-menu")).xsmall().ghost().icon(IconName::Ellipsis).disabled(busy).dropdown_menu(
                        move |menu, _, _| {
                            let item = |label: &'static str, action: VmAction| {
                                let (this, m, vm) = (this.clone(), menu_machine.clone(), menu_vm.clone());
                                PopupMenuItem::new(label).on_click(move |_, window, cx| {
                                    let vm = vm.clone();
                                    this.update(cx, |v, cx| v.vm_action(&m, vm, action, window, cx)).ok();
                                })
                            };
                            let ports = {
                                let (this, machine, vm) = (this.clone(), menu_machine.id.clone(), menu_vm.id.clone());
                                PopupMenuItem::new("Forward ports…").on_click(move |_, window, cx| {
                                    if let Some(v) = this.upgrade() {
                                        let machines = v.read(cx).machines.clone();
                                        crate::ports::open(machines, machine.clone(), Some(vm.clone()), window, cx);
                                    }
                                })
                            };
                            menu.item(ports)
                                .separator()
                                .item(item("Restart", VmAction::Reboot))
                                .item(item("Shut down…", VmAction::Shutdown))
                                .separator()
                                .item(item("Turn off…", VmAction::Destroy))
                        },
                    ),
                )
            })
    }

    fn empty(&self, error: Option<String>, p: &Palette, cx: &Context<Self>) -> impl IntoElement {
        v_flex()
            .flex_1()
            .items_center()
            .justify_center()
            .gap_1()
            .text_sm()
            .child("No servers yet")
            .child(
                div()
                    .text_xs()
                    .text_color(color(p.muted))
                    .child("Add one, or take hosts from ~/.ssh/config. Their VMs show up with them."),
            )
            .children(error.map(|e| div().text_xs().text_color(color(p.danger)).child(e)))
            .child(div().pt_2().child(self.add_buttons(cx)))
    }
}

impl Render for ServersView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Pictures replaced since the last frame leave the GPU with this window.
        for image in self.machines.update(cx, |m, _| std::mem::take(&mut m.retired)) {
            window.drop_image(image).ok();
        }
        let p = Look::get(cx).palette.clone();
        let now = Instant::now();
        let machines = self.machines.read(cx);
        let config = machines.config.clone();
        let error = machines.config_error.clone();
        let placeholder = Live::default();
        let sections: Vec<AnyElement> = config
            .machines
            .iter()
            .map(|m| {
                let live = self.machines.read(cx).live.get(&m.id).unwrap_or(&placeholder);
                self.machine(m, live, now, &p, cx).into_any_element()
            })
            .collect();
        v_flex()
            .size_full()
            .child(self.header(config.machines.len(), &p, cx))
            .when(sections.is_empty(), |d| d.child(self.empty(error.clone(), &p, cx)))
            .when(!sections.is_empty(), |d| {
                d.children(error.map(|e| {
                    div().px_4().py_2().text_xs().text_color(color(p.danger)).child(format!("The config file: {e}"))
                }))
                .child(v_flex().id("servers").flex_1().min_h_0().overflow_y_scroll().children(sections))
            })
    }
}

/// What a guest reports, in up to three lines: system and uptime, memory and disk, the GPU.
pub fn guest_lines(s: &GuestStats) -> Vec<String> {
    let mut lines = Vec::new();
    let mut first = Vec::new();
    if !s.os.trim().is_empty() {
        first.push(s.os.trim().to_string());
    }
    if s.uptime_secs > 0 {
        first.push(format!("up {}", duration(s.uptime_secs)));
    }
    let mut second = Vec::new();
    if s.mem_total > 0 {
        second.push(format!("memory {} of {}", bytes(s.mem_total.saturating_sub(s.mem_available)), bytes(s.mem_total)));
    }
    if s.disk_total > 0 {
        second.push(format!("{} {} free of {}", s.disk_name, bytes(s.disk_free), bytes(s.disk_total)));
    }
    for part in [first, second] {
        if !part.is_empty() {
            lines.push(part.join(" · "));
        }
    }
    if let Some(g) = &s.gpu {
        let mut gpu = vec![g.name.clone(), format!("{:.0}%", g.util)];
        if g.mem_total > 0 {
            gpu.push(format!("{} of {}", bytes(g.mem_used), bytes(g.mem_total)));
        }
        if let Some(t) = g.temp {
            gpu.push(format!("{t:.0} °C"));
        }
        lines.push(gpu.join(" · "));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::{guest_lines, summary, updates_text, vm_line};
    use devbench_core::guest::{Gpu, GuestStats};

    #[test]
    fn a_guest_report_in_lines() {
        let gib = 1024 * 1024 * 1024;
        let mut s = GuestStats {
            windows: true,
            os: "Windows 11 Pro".into(),
            uptime_secs: 3 * 3600 + 5 * 60,
            mem_total: 16 * gib,
            mem_available: 10 * gib,
            disk_name: "C:".into(),
            disk_total: 200 * gib,
            disk_free: 120 * gib,
            gpu: None,
        };
        assert_eq!(
            guest_lines(&s),
            ["Windows 11 Pro · up 3h 5m", "memory 6.0 GB of 16.0 GB · C: 120 GB free of 200 GB"]
        );
        s.gpu =
            Some(Gpu { name: "RTX 4090".into(), util: 12.4, mem_used: 3 * gib, mem_total: 24 * gib, temp: Some(45.0) });
        assert_eq!(guest_lines(&s)[2], "RTX 4090 · 12% · 3.0 GB of 24.0 GB · 45 °C");
        assert!(guest_lines(&GuestStats::default()).is_empty());
    }
    use crate::machines::{Goal, Live, Pending};
    use anyhow::anyhow;
    use devbench_core::config::Machine;
    use devbench_core::server::{LastUpdate, ServerCheck};
    use devbench_core::status::{MachineStatus, VmStatus};
    use std::time::Instant;

    #[test]
    fn the_summary_says_what_the_server_is_doing() {
        let now = Instant::now();
        let mut m = Machine { name: "srv".into(), ..Default::default() };
        let mut live = Live::default();
        assert_eq!(summary(&m, &live, now), "Checking…");
        live.polled(
            Ok(MachineStatus {
                online: true,
                os: "Ubuntu 24.04".into(),
                ip: "192.0.2.4".into(),
                uptime_secs: 3 * 86_400 + 4 * 3600,
                ..Default::default()
            }),
            now,
        );
        assert_eq!(summary(&m, &live, now), "Ubuntu 24.04 · 192.0.2.4 · up 3d 4h");
        live.pending = Some(Pending::new("Restarting…", Goal::Back { seen_down: false }, now));
        assert_eq!(summary(&m, &live, now), "Restarting…");
        let mut off = Live::default();
        off.polled(Err(anyhow!("timed out")), now);
        assert_eq!(summary(&m, &off, now), "Off or out of reach");
        m.mac = "aa:bb:cc:dd:ee:ff".into();
        assert!(summary(&m, &off, now).contains("Wake-on-LAN"));
    }

    #[test]
    fn the_updates_line_says_what_waits_and_how_the_last_went() {
        let mut c = ServerCheck { apt: true, ..Default::default() };
        assert_eq!(updates_text(&c, false, 0), "Up to date");
        c.updates = 12;
        c.security_updates = 3;
        c.snap_updates = 1;
        c.reboot_required = true;
        assert_eq!(updates_text(&c, false, 0), "12 updates, 3 for security, 1 snap · restart needed");
        c = ServerCheck { snap_updates: 2, ..Default::default() };
        assert_eq!(updates_text(&c, false, 0), "2 snaps");
        c.snap_updates = 0;
        c.last_update = Some(LastUpdate { finished: Some(1000), code: Some(0), ..Default::default() });
        assert_eq!(updates_text(&c, false, 1000 + 2 * 3600), "Up to date · last update 2h 0m ago");
        // While it runs, the last one is not news.
        assert_eq!(updates_text(&c, true, 1000), "Up to date");
        c.last_update = Some(LastUpdate { code: Some(100), ..Default::default() });
        assert_eq!(updates_text(&c, false, 0), "Up to date · last update stopped at an error (100)");
        c.last_update = Some(LastUpdate { started: Some(5), ..Default::default() });
        assert_eq!(updates_text(&c, false, 0), "Up to date · last update did not finish");
    }

    #[test]
    fn the_vm_line_shows_state_and_figures() {
        let vs = VmStatus {
            id: "w".into(),
            state: "running".into(),
            running: true,
            vcpus: 4,
            memory: 8 * 1024 * 1024 * 1024,
            cpu_percent: Some(23.4),
            ip: "192.0.2.10".into(),
            ..Default::default()
        };
        assert_eq!(vm_line(Some(&vs), None, true), "running · 4 vCPUs · 8.0 GB · CPU 23% · 192.0.2.10");
        assert_eq!(
            vm_line(Some(&vs), Some("Restarting…"), true),
            "Restarting… · 4 vCPUs · 8.0 GB · CPU 23% · 192.0.2.10"
        );
        let off = VmStatus { state: "shut off".into(), running: false, vcpus: 1, ..Default::default() };
        assert_eq!(vm_line(Some(&off), None, true), "shut off · 1 vCPU");
        assert_eq!(vm_line(None, None, true), "Not found by libvirt");
        assert_eq!(vm_line(Some(&vs), None, false), "Unknown while the server is off");
    }
}
