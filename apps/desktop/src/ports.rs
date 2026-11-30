//! Ports of servers and guests forwarded to this PC (like `ssh -L`): which ports something
//! listens on, forwarding one with a click, and the forwards that run. What the user forwarded is
//! kept in `<config dir>/app-forwards.json` and opened again at the next start; a forward costs
//! nothing until something connects, so a sleeping server does no harm.

use std::time::Duration;

use devbench_core::forward::{ForwardInfo, ListenPort};
use gpui_kit::base::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde::{Deserialize, Serialize};

use crate::machines::Machines;
use crate::theme::{Look, color, size};

/// A forward the user made, to open again at the next start.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saved {
    pub machine: String,
    pub vm: Option<String>,
    pub port: u16,
    pub host: Option<String>,
}

fn saved_path() -> Option<std::path::PathBuf> {
    devbench_core::config::config_dir().ok().map(|d| d.join("app-forwards.json"))
}

pub fn load_saved() -> Vec<Saved> {
    saved_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// Remembers (`keep`) or forgets a forward.
pub fn remember(entry: Saved, keep: bool) {
    let Some(path) = saved_path() else { return };
    let mut list = load_saved();
    list.retain(|s| !(s.machine == entry.machine && s.vm == entry.vm && s.port == entry.port));
    if keep {
        list.push(entry);
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).ok();
    }
    if let Ok(text) = serde_json::to_string_pretty(&list) {
        std::fs::write(path, text).ok();
    }
}

/// A port typed by the user: "3000", or "host:3000" for a port another machine of the server's
/// network offers.
pub fn parse_target(text: &str) -> Option<(Option<String>, u16)> {
    let t = text.trim();
    let (host, port) = match t.rsplit_once(':') {
        Some((h, p)) => ((!h.is_empty()).then(|| h.to_string()), p),
        None => (None, t),
    };
    port.parse::<u16>().ok().filter(|p| *p != 0).map(|p| (host, p))
}

/// What a forward shows: "localhost:3000 → 3000", "localhost:8081 → db:5432".
pub fn forward_text(f: &ForwardInfo) -> String {
    let remote = if f.remote_host == "localhost" {
        f.remote_port.to_string()
    } else {
        format!("{}:{}", f.remote_host, f.remote_port)
    };
    format!("localhost:{} → {remote}", f.local_port)
}

/// The dialog for one system: its forwards, the ports it listens on, a port to type in.
pub struct PortsView {
    machines: Entity<Machines>,
    machine: String,
    vm: Option<String>,
    listening: Option<Result<Vec<ListenPort>, String>>,
    manual: Entity<InputState>,
    busy: bool,
    _subscription: Subscription,
    _tick: Task<()>,
}

impl PortsView {
    pub fn new(
        machines: Entity<Machines>,
        machine: String,
        vm: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let manual = cx.new(|cx| InputState::new(window, cx).placeholder("Port, or host:port"));
        let subscription = cx.subscribe_in(&manual, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.forward_typed(window, cx);
            }
        });
        // Connection counts change without an event: look again every second.
        let tick = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        });
        let mut view = PortsView {
            machines,
            machine,
            vm,
            listening: None,
            manual,
            busy: false,
            _subscription: subscription,
            _tick: tick,
        };
        view.scan(cx);
        view
    }

    fn scan(&mut self, cx: &mut Context<Self>) {
        self.listening = None;
        let task = self.machines.read(cx).listening_ports(&self.machine, self.vm.as_deref(), cx);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.listening = Some(result.map_err(|e| format!("{e:#}")));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn forward(&mut self, host: Option<String>, port: u16, window: &mut Window, cx: &mut Context<Self>) {
        self.busy = true;
        cx.notify();
        let task = self.machines.update(cx, |m, cx| m.forward(&self.machine, self.vm.as_deref(), host, port, cx));
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(f) => window.push_notification(
                        Notification::success(format!("Port {port} is at localhost:{}.", f.local_port)),
                        cx,
                    ),
                    Err(e) => window.push_notification(Notification::error(format!("{e:#}")), cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn forward_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.manual.read(cx).value().to_string();
        match parse_target(&text) {
            Some((host, port)) => {
                self.manual.update(cx, |i, cx| i.set_value("", window, cx));
                self.forward(host, port, window, cx);
            }
            None => window.push_notification(Notification::error(format!("“{}” is not a port.", text.trim())), cx),
        }
    }
}

impl Render for PortsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Look::get(cx).palette.clone();
        let forwards = self.machines.read(cx).forwards_of(&self.machine, self.vm.as_deref());
        let label = |text: &'static str| div().pt_1().text_xs().text_color(color(p.faint)).child(text);
        let active = forwards.iter().enumerate().map(|(i, f)| {
            let (url, id, info) = (format!("http://localhost:{}", f.local_port), f.id.clone(), f.clone());
            let detail = match (&f.error, f.connections) {
                (Some(e), _) => Some((e.clone(), p.danger)),
                (None, 0) => None,
                (None, n) => Some((format!("{n} open"), p.faint)),
            };
            h_flex()
                .h(size::ROW)
                .gap_2()
                .child(div().w(px(220.)).flex_shrink_0().child(forward_text(f)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .children(detail.map(|(t, c)| div().text_color(color(c)).child(t))),
                )
                .child(
                    Button::new(("fwd-open", i))
                        .xsmall()
                        .ghost()
                        .label("Open")
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                )
                .child(Button::new(("fwd-stop", i)).xsmall().ghost().label("Stop").on_click(cx.listener(
                    move |this, _, _, cx| {
                        let id = id.clone();
                        this.machines.update(cx, |m, cx| m.stop_forward(&id, cx));
                        remember(
                            Saved {
                                machine: info.machine.clone(),
                                vm: info.vm.clone(),
                                port: info.remote_port,
                                host: Some(info.remote_host.clone()),
                            },
                            false,
                        );
                        cx.notify();
                    },
                )))
        });
        let listening = match &self.listening {
            None => div().text_xs().text_color(color(p.faint)).child("Looking…").into_any_element(),
            Some(Err(e)) => div().text_xs().text_color(color(p.danger)).child(e.clone()).into_any_element(),
            Some(Ok(ports)) if ports.is_empty() => div()
                .text_xs()
                .text_color(color(p.faint))
                .child("Nothing listens besides the system's own services.")
                .into_any_element(),
            Some(Ok(ports)) => v_flex()
                .children(ports.iter().enumerate().map(|(i, lp)| {
                    let done = forwards.iter().any(|f| f.remote_port == lp.port);
                    let (host, port) = ((lp.host != "localhost").then(|| lp.host.clone()), lp.port);
                    h_flex()
                        .h(size::ROW)
                        .gap_2()
                        .child(div().w(px(80.)).child(lp.port.to_string()))
                        .child(div().flex_1().min_w_0().truncate().text_xs().text_color(color(p.muted)).child(
                            if lp.process.is_empty() { "unknown program".to_string() } else { lp.process.clone() },
                        ))
                        .when(done, |d| d.child(div().text_xs().text_color(color(p.faint)).child("forwarded")))
                        .when(!done, |d| {
                            d.child(
                                Button::new(("listen-fwd", i)).xsmall().label("Forward").disabled(self.busy).on_click(
                                    cx.listener(move |this, _, window, cx| {
                                        this.forward(host.clone(), port, window, cx)
                                    }),
                                ),
                            )
                        })
                }))
                .into_any_element(),
        };
        v_flex()
            .gap_2()
            .text_sm()
            .child(label("Forwarded to this PC"))
            .when(forwards.is_empty(), |d| d.child(div().text_xs().text_color(color(p.faint)).child("None yet.")))
            .children(active)
            .child(
                h_flex().gap_2().child(label("Listening there")).child(div().flex_1()).child(
                    Button::new("rescan").xsmall().ghost().label("Look again").on_click(cx.listener(|this, _, _, cx| this.scan(cx))),
                ),
            )
            .child(listening)
            .child(label("Another port"))
            .child(
                h_flex().gap_2().child(div().flex_1().child(Input::new(&self.manual).small())).child(
                    Button::new("manual-fwd")
                        .small()
                        .label("Forward")
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, _, window, cx| this.forward_typed(window, cx))),
                ),
            )
            .child(div().text_xs().text_color(color(p.faint)).child(
                "A forwarded port listens on 127.0.0.1 of this PC and goes through SSH. It is opened again when DevBench starts.",
            ))
    }
}

/// Opens the ports dialog for a server (`vm` None) or a guest.
pub fn open(machines: Entity<Machines>, machine: String, vm: Option<String>, window: &mut Window, cx: &mut App) {
    let title = {
        let target = crate::terminal::RemoteTarget { machine: machine.clone(), vm: vm.clone(), step: None };
        format!("Ports of {}", machines.read(cx).target_title(&target))
    };
    let view = cx.new(|cx| PortsView::new(machines, machine, vm, window, cx));
    window.open_dialog(cx, move |dialog, _, _| dialog.title(title.clone()).w(px(560.)).child(view.clone()));
}

#[cfg(test)]
mod tests {
    use super::{forward_text, parse_target};
    use devbench_core::forward::ForwardInfo;

    #[test]
    fn typed_ports() {
        assert_eq!(parse_target(" 3000 "), Some((None, 3000)));
        assert_eq!(parse_target("db:5432"), Some((Some("db".into()), 5432)));
        assert_eq!(parse_target("0"), None);
        assert_eq!(parse_target("web"), None);
        assert_eq!(parse_target(":80"), Some((None, 80)));
    }

    #[test]
    fn forwards_in_words() {
        let f = |host: &str, remote, local| ForwardInfo {
            id: String::new(),
            machine: "m".into(),
            vm: None,
            remote_host: host.into(),
            remote_port: remote,
            local_port: local,
            connections: 0,
            error: None,
        };
        assert_eq!(forward_text(&f("localhost", 3000, 3000)), "localhost:3000 → 3000");
        assert_eq!(forward_text(&f("db", 5432, 8081)), "localhost:8081 → db:5432");
    }
}
