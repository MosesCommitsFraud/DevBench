//! The servers page: every server from the config with its state and figures, its VMs below
//! it, and what the user can do with them: wake a server, restart or shut it down, start and
//! stop VMs, choose which start with the server.

use std::collections::HashSet;
use std::time::Instant;

use devbench_core::config::{Machine, Vm};
use devbench_core::error::HostKeyProblem;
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
use crate::machines::{Live, Machines, State, bytes, duration, rate};
use crate::terminal::RemoteTarget;
use crate::theme::{Look, Palette, color, size};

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

    fn header(&self, count: usize, p: &Palette) -> impl IntoElement {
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
                            menu.item(item("Restart…", PowerAction::Reboot))
                                .item(item("Shut down…", PowerAction::Poweroff))
                        }),
                )
            });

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
        let vms = m.vms.iter().map(|vm| self.vm_row(m, vm, live, server_up, p, cx)).collect::<Vec<_>>();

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
            .children(updating)
            .children(trouble)
            .when(!vms.is_empty(), |d| d.child(v_flex().gap_px().children(vms)))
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
                            menu.item(item("Restart", VmAction::Reboot))
                                .item(item("Shut down…", VmAction::Shutdown))
                                .separator()
                                .item(item("Turn off…", VmAction::Destroy))
                        },
                    ),
                )
            })
    }

    fn empty(&self, error: Option<String>, p: &Palette) -> impl IntoElement {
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
                    .child("Servers set up in DevBench show up here, with their VMs."),
            )
            .children(error.map(|e| div().text_xs().text_color(color(p.danger)).child(e)))
    }
}

impl Render for ServersView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
            .child(self.header(config.machines.len(), &p))
            .when(sections.is_empty(), |d| d.child(self.empty(error.clone(), &p)))
            .when(!sections.is_empty(), |d| {
                d.children(error.map(|e| {
                    div().px_4().py_2().text_xs().text_color(color(p.danger)).child(format!("The config file: {e}"))
                }))
                .child(v_flex().id("servers").flex_1().min_h_0().overflow_y_scroll().children(sections))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::{summary, vm_line};
    use crate::machines::{Goal, Live, Pending};
    use anyhow::anyhow;
    use devbench_core::config::Machine;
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
