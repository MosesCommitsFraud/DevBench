//! Setting up servers and their VMs (the config file the old app also reads), importing hosts
//! from `~/.ssh/config`, and the app's general options.

use devbench_core::config::{Machine, Vm, VncMode};
use devbench_core::sshconf::SshHostEntry;
use gpui_kit::base::{Disableable as _, Selectable as _};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::machines::Machines;
use crate::theme::{Look, Palette, color, size};

/// A port typed into a field: empty is `empty`, anything else must be 1–65535 (or 0 if allowed).
pub fn parse_port(text: &str, what: &str, empty: u16) -> Result<u16, String> {
    let t = text.trim();
    if t.is_empty() {
        return Ok(empty);
    }
    t.parse::<u16>().map_err(|_| format!("{what}: “{t}” is not a port (1–65535)."))
}

/// A server made from a `Host` entry of `~/.ssh/config`: the alias is enough, SSH reads the rest.
pub fn machine_from_ssh(h: &SshHostEntry) -> Machine {
    Machine { name: h.alias.clone(), ssh_host: h.alias.clone(), ..Default::default() }
}

/// A VM as the form adds it. Its screen comes from QEMU's own VNC display on the server, which
/// works without SSH into the guest; VNC inside the guest needs a guest user first.
pub fn new_vm(libvirt_name: &str, uri: &str) -> Vm {
    Vm {
        name: libvirt_name.to_string(),
        libvirt_name: libvirt_name.to_string(),
        libvirt_uri: if uri.trim().is_empty() { "qemu:///system".into() } else { uri.to_string() },
        vnc_mode: VncMode::Host,
        ..Default::default()
    }
}

/// Which hosts of `~/.ssh/config` are not set up as servers yet.
pub fn importable<'a>(hosts: &'a [SshHostEntry], machines: &[Machine]) -> Vec<&'a SshHostEntry> {
    hosts.iter().filter(|h| !machines.iter().any(|m| m.ssh_host.eq_ignore_ascii_case(&h.alias))).collect()
}

fn input(
    value: impl Into<SharedString>,
    placeholder: &'static str,
    window: &mut Window,
    cx: &mut App,
) -> Entity<InputState> {
    let value = value.into();
    cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).default_value(value))
}

fn port_text(port: u16) -> String {
    if port == 0 { String::new() } else { port.to_string() }
}

struct VmDraft {
    base: Vm,
    open: bool,
    name: Entity<InputState>,
    libvirt_name: Entity<InputState>,
    libvirt_uri: Entity<InputState>,
    guest_address: Entity<InputState>,
    guest_user: Entity<InputState>,
    guest_port: Entity<InputState>,
    guest_key: Entity<InputState>,
    vnc_mode: VncMode,
    vnc_host: Entity<InputState>,
    vnc_port: Entity<InputState>,
    vnc_password: Entity<InputState>,
    agent_access: bool,
    agent_exec: bool,
    /// The colour key, empty to follow the name.
    color: String,
}

impl VmDraft {
    fn new(vm: Vm, open: bool, window: &mut Window, cx: &mut App) -> Self {
        VmDraft {
            open,
            name: input(vm.name.clone(), "Same as the libvirt name", window, cx),
            libvirt_name: input(vm.libvirt_name.clone(), "As virsh lists it", window, cx),
            libvirt_uri: input(vm.libvirt_uri.clone(), "qemu:///system", window, cx),
            guest_address: input(vm.guest_address.clone(), "Ask libvirt", window, cx),
            guest_user: input(vm.guest_ssh_user.clone(), "No SSH into the guest", window, cx),
            guest_port: input(port_text(vm.guest_ssh_port), "22", window, cx),
            guest_key: input(vm.guest_ssh_key.clone(), "Same as the server's", window, cx),
            vnc_mode: vm.vnc_mode,
            vnc_host: input(vm.vnc_host.clone(), "127.0.0.1", window, cx),
            vnc_port: input(port_text(vm.vnc_port), "5900", window, cx),
            vnc_password: input(vm.vnc_password.clone(), "None", window, cx),
            agent_access: vm.agent_access,
            agent_exec: vm.agent_exec,
            color: vm.color.clone(),
            base: vm,
        }
    }

    fn read(&self, cx: &App) -> Result<Vm, String> {
        let text = |e: &Entity<InputState>| e.read(cx).value().trim().to_string();
        let libvirt_name = text(&self.libvirt_name);
        let label = if libvirt_name.is_empty() { "A VM".to_string() } else { libvirt_name.clone() };
        if libvirt_name.is_empty() {
            return Err("A VM needs its libvirt name.".into());
        }
        Ok(Vm {
            name: text(&self.name),
            libvirt_name,
            libvirt_uri: text(&self.libvirt_uri),
            guest_address: text(&self.guest_address),
            guest_ssh_user: text(&self.guest_user),
            guest_ssh_port: parse_port(&text(&self.guest_port), &format!("{label}: guest SSH port"), 22)?,
            guest_ssh_key: text(&self.guest_key),
            vnc_mode: self.vnc_mode,
            vnc_host: text(&self.vnc_host),
            vnc_port: parse_port(&text(&self.vnc_port), &format!("{label}: VNC port"), 5900)?,
            vnc_password: self.vnc_password.read(cx).value().to_string(),
            agent_access: self.agent_access,
            agent_exec: self.agent_access && self.agent_exec,
            color: self.color.clone(),
            ..self.base.clone()
        })
    }
}

/// The form for one server and its VMs.
pub struct ServerForm {
    machines: Entity<Machines>,
    base: Machine,
    /// The server is in the config already (VMs can be looked up on it).
    saved: bool,
    name: Entity<InputState>,
    ssh_host: Entity<InputState>,
    ssh_user: Entity<InputState>,
    ssh_port: Entity<InputState>,
    ssh_key: Entity<InputState>,
    jump_host: Entity<InputState>,
    mac: Entity<InputState>,
    wol_broadcast: Entity<InputState>,
    wol_port: Entity<InputState>,
    desktop_port: Entity<InputState>,
    desktop_host: Entity<InputState>,
    agent_access: bool,
    agent_exec: bool,
    agent_power: bool,
    vms: Vec<VmDraft>,
    /// The colour key, empty to follow the name.
    color: String,
    busy: bool,
    error: Option<String>,
}

impl ServerForm {
    pub fn new(
        machines: Entity<Machines>,
        machine: Option<Machine>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let saved = machine.is_some();
        let m = machine.unwrap_or_default();
        let vms = m.vms.iter().map(|v| VmDraft::new(v.clone(), false, window, cx)).collect();
        ServerForm {
            machines,
            saved,
            name: input(m.name.clone(), "Same as the SSH host", window, cx),
            ssh_host: input(m.ssh_host.clone(), "Host name, address or ~/.ssh/config alias", window, cx),
            ssh_user: input(m.ssh_user.clone(), "From ~/.ssh/config", window, cx),
            ssh_port: input(port_text(m.ssh_port), "From ~/.ssh/config, else 22", window, cx),
            ssh_key: input(m.ssh_key.clone(), "From ~/.ssh/config", window, cx),
            jump_host: input(m.jump_host.clone(), "None", window, cx),
            mac: input(m.mac.clone(), "aa:bb:cc:dd:ee:ff", window, cx),
            wol_broadcast: input(m.wol_broadcast.clone(), "255.255.255.255", window, cx),
            wol_port: input(port_text(m.wol_port), "9", window, cx),
            desktop_port: input(port_text(m.desktop_vnc_port), "No desktop", window, cx),
            desktop_host: input(m.desktop_vnc_host.clone(), "127.0.0.1", window, cx),
            agent_access: m.agent_access,
            agent_exec: m.agent_exec,
            agent_power: m.agent_power,
            vms,
            color: m.color.clone(),
            busy: false,
            error: None,
            base: m,
        }
    }

    fn read(&self, cx: &App) -> Result<Machine, String> {
        let text = |e: &Entity<InputState>| e.read(cx).value().trim().to_string();
        let ssh_host = text(&self.ssh_host);
        if ssh_host.is_empty() {
            return Err("The server needs an SSH host.".into());
        }
        let vms = self.vms.iter().map(|v| v.read(cx)).collect::<Result<Vec<_>, _>>()?;
        Ok(Machine {
            name: text(&self.name),
            ssh_host,
            ssh_user: text(&self.ssh_user),
            ssh_port: parse_port(&text(&self.ssh_port), "SSH port", 0)?,
            ssh_key: text(&self.ssh_key),
            jump_host: text(&self.jump_host),
            mac: text(&self.mac),
            wol_broadcast: text(&self.wol_broadcast),
            wol_port: parse_port(&text(&self.wol_port), "Wake-on-LAN port", 9)?,
            desktop_vnc_port: parse_port(&text(&self.desktop_port), "Desktop VNC port", 0)?,
            desktop_vnc_host: text(&self.desktop_host),
            agent_access: self.agent_access,
            agent_exec: self.agent_access && self.agent_exec,
            agent_power: self.agent_access && self.agent_power,
            vms,
            color: self.color.clone(),
            ..self.base.clone()
        })
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let machine = match self.read(cx) {
            Ok(m) => m,
            Err(e) => {
                self.error = Some(e);
                cx.notify();
                return;
            }
        };
        self.busy = true;
        self.error = None;
        cx.notify();
        let task = self.machines.update(cx, |m, cx| m.save_machine(machine, cx));
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(name) => {
                        window.close_dialog(cx);
                        window.push_notification(Notification::success(format!("{name} saved.")), cx);
                    }
                    Err(e) => this.error = Some(format!("{e:#}")),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Adds the VMs libvirt knows on the server that are not in the form yet.
    fn find_vms(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let uri = self.vms.first().map_or_else(String::new, |v| v.libvirt_uri.read(cx).value().to_string());
        let task = self.machines.read(cx).list_domains(&self.base.id, &uri, cx);
        self.busy = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(names) => {
                        let known: Vec<String> =
                            this.vms.iter().map(|v| v.libvirt_name.read(cx).value().trim().to_string()).collect();
                        let fresh: Vec<String> = names.into_iter().filter(|n| !known.contains(n)).collect();
                        if fresh.is_empty() {
                            window.push_notification(
                                Notification::new().message("No VMs found that are not set up yet."),
                                cx,
                            );
                        }
                        for name in fresh {
                            this.vms.push(VmDraft::new(new_vm(&name, &uri), true, window, cx));
                        }
                    }
                    Err(e) => this.error = Some(format!("{e:#}")),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn section(title: &'static str, p: &Palette) -> impl IntoElement {
        div().pt_2().text_xs().font_weight(FontWeight::MEDIUM).text_color(color(p.muted)).child(title)
    }

    fn field(label: &'static str, input: &Entity<InputState>, p: &Palette) -> impl IntoElement {
        v_flex()
            .flex_1()
            .min_w(px(160.))
            .gap_1()
            .child(div().text_xs().text_color(color(p.faint)).child(label))
            .child(Input::new(input).small())
    }

    /// "Colour" and the swatches to choose it.
    fn colors(
        id: (&'static str, usize),
        chosen: &str,
        name: &str,
        p: &Palette,
        cx: &mut Context<Self>,
        set: impl Fn(&mut Self, String, &mut Context<Self>) + Clone + 'static,
    ) -> Div {
        h_flex()
            .gap_3()
            .child(div().text_xs().text_color(color(p.faint)).child("Colour"))
            .child(crate::identity::tile(name, chosen, 20., p))
            .child(crate::identity::picker(format!("{}-{}", id.0, id.1), chosen, name, p, cx, set))
    }

    fn vm_block(&self, i: usize, v: &VmDraft, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let title = {
            let name = v.name.read(cx).value();
            if name.trim().is_empty() { v.libvirt_name.read(cx).value().to_string() } else { name.to_string() }
        };
        let mode = |id: &'static str, label: &'static str, m: VncMode, cx: &mut Context<Self>| {
            Button::new((id, i)).xsmall().ghost().selected(v.vnc_mode == m).label(label).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.vms[i].vnc_mode = m;
                    cx.notify();
                },
            ))
        };
        v_flex()
            .gap_2()
            .p_2()
            .rounded(size::RADIUS)
            .border_1()
            .border_color(color(p.border))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .id(("vm-toggle", i))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .cursor_pointer()
                            .child(format!(
                                "{} {}",
                                if v.open { "▾" } else { "▸" },
                                if title.is_empty() { "New VM" } else { &title }
                            ))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.vms[i].open = !this.vms[i].open;
                                cx.notify();
                            })),
                    )
                    .child(Button::new(("vm-remove", i)).xsmall().ghost().label("Remove").on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.vms.remove(i);
                            cx.notify();
                        },
                    ))),
            )
            .when(v.open, |d| {
                d.child(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .child(Self::field("Name", &v.name, p))
                        .child(Self::field("libvirt name", &v.libvirt_name, p))
                        .child(Self::field("libvirt URI", &v.libvirt_uri, p)),
                )
                .child(Self::colors(("vm-color", i), &v.color, &title, p, cx, move |this, key, _| {
                    this.vms[i].color = key
                }))
                .child(
                    h_flex()
                        .gap_2()
                        .flex_wrap()
                        .child(Self::field("Guest SSH user", &v.guest_user, p))
                        .child(Self::field("Guest SSH port", &v.guest_port, p))
                        .child(Self::field("Guest address", &v.guest_address, p)),
                )
                .child(h_flex().gap_2().child(Self::field("Guest SSH key", &v.guest_key, p)))
                .child(
                    h_flex()
                        .gap_1()
                        .text_xs()
                        .child(div().text_color(color(p.faint)).mr_1().child("VNC"))
                        .child(mode("vnc-guest", "In the guest", VncMode::Guest, cx))
                        .child(mode("vnc-host", "On the server", VncMode::Host, cx))
                        .child(mode("vnc-none", "None", VncMode::None, cx)),
                )
                .when(v.vnc_mode != VncMode::None, |d| {
                    d.child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(Self::field("VNC host", &v.vnc_host, p))
                            .child(Self::field("VNC port", &v.vnc_port, p))
                            .child(Self::field("VNC password", &v.vnc_password, p)),
                    )
                })
                .child(
                    h_flex()
                        .gap_4()
                        .child(
                            Checkbox::new(("vm-agent", i))
                                .small()
                                .label("Agents may use it")
                                .checked(v.agent_access)
                                .disabled(!self.agent_access)
                                .on_click(cx.listener(move |this, on: &bool, _, cx| {
                                    this.vms[i].agent_access = *on;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Checkbox::new(("vm-agent-exec", i))
                                .small()
                                .label("…run commands and change files in it")
                                .checked(v.agent_exec)
                                .disabled(!self.agent_access || !v.agent_access)
                                .on_click(cx.listener(move |this, on: &bool, _, cx| {
                                    this.vms[i].agent_exec = *on;
                                    cx.notify();
                                })),
                        ),
                )
            })
    }
}

impl Render for ServerForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Look::get(cx).palette.clone();
        let vms: Vec<AnyElement> =
            (0..self.vms.len()).map(|i| self.vm_block(i, &self.vms[i], &p, cx).into_any_element()).collect();
        let check = |id: &'static str,
                     label: &'static str,
                     on: bool,
                     enabled: bool,
                     set: fn(&mut Self, bool),
                     cx: &mut Context<Self>| {
            Checkbox::new(id).small().label(label).checked(on).disabled(!enabled).on_click(cx.listener(
                move |this, on: &bool, _, cx| {
                    set(this, *on);
                    cx.notify();
                },
            ))
        };
        v_flex()
            .gap_2()
            .text_sm()
            .child(
                v_flex()
                    .id("server-form")
                    .max_h(px(520.))
                    .overflow_y_scroll()
                    .gap_2()
                    .pr_1()
                    .child(Self::section("Connection", &p))
                    .child(h_flex().gap_2().flex_wrap().child(Self::field("Name", &self.name, &p)).child(Self::field(
                        "SSH host",
                        &self.ssh_host,
                        &p,
                    )))
                    .child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(Self::field("SSH user", &self.ssh_user, &p))
                            .child(Self::field("SSH port", &self.ssh_port, &p))
                            .child(Self::field("Jump host", &self.jump_host, &p)),
                    )
                    .child(h_flex().gap_2().child(Self::field("SSH key", &self.ssh_key, &p)))
                    .child({
                        let name = self.name.read(cx).value().trim().to_string();
                        let name =
                            if name.is_empty() { self.ssh_host.read(cx).value().trim().to_string() } else { name };
                        let chosen = self.color.clone();
                        Self::colors(("server-color", 0), &chosen, &name, &p, cx, |this, key, _| this.color = key)
                    })
                    .child(Self::section("Wake-on-LAN", &p))
                    .child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(Self::field("MAC address", &self.mac, &p))
                            .child(Self::field("Broadcast", &self.wol_broadcast, &p))
                            .child(Self::field("Port", &self.wol_port, &p)),
                    )
                    .child(Self::section("Desktop over VNC", &p))
                    .child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(Self::field("VNC port", &self.desktop_port, &p))
                            .child(Self::field("VNC host, seen from the server", &self.desktop_host, &p)),
                    )
                    .child(Self::section("AI agents", &p))
                    .child(
                        v_flex()
                            .gap_1()
                            .child(check(
                                "agent-access",
                                "Agents may see this server",
                                self.agent_access,
                                true,
                                |t, on| t.agent_access = on,
                                cx,
                            ))
                            .child(check(
                                "agent-exec",
                                "…run commands and change files on it",
                                self.agent_exec,
                                self.agent_access,
                                |t, on| t.agent_exec = on,
                                cx,
                            ))
                            .child(check(
                                "agent-power",
                                "…shut it down, restart it, turn VMs off",
                                self.agent_power,
                                self.agent_access,
                                |t, on| t.agent_power = on,
                                cx,
                            )),
                    )
                    .child(
                        h_flex()
                            .pt_2()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(color(p.muted))
                                    .child("VMs"),
                            )
                            .when(self.saved, |d| {
                                d.child(
                                    Button::new("find-vms")
                                        .xsmall()
                                        .ghost()
                                        .label("Find VMs")
                                        .disabled(self.busy)
                                        .on_click(cx.listener(|this, _, window, cx| this.find_vms(window, cx))),
                                )
                            })
                            .child(Button::new("add-vm").xsmall().ghost().label("Add VM").on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.vms.push(VmDraft::new(new_vm("", ""), true, window, cx));
                                    cx.notify();
                                },
                            ))),
                    )
                    .when(vms.is_empty(), |d| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(color(p.faint))
                                .child("No VMs. “Find VMs” asks libvirt on the server."),
                        )
                    })
                    .children(vms),
            )
            .children(self.error.clone().map(|e| div().text_xs().text_color(color(p.danger)).child(e)))
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("server-cancel")
                            .small()
                            .ghost()
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("server-save")
                            .small()
                            .primary()
                            .label("Save")
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
            )
    }
}

/// Opens the form for a server (`None`: a new one).
pub fn edit_server(machines: Entity<Machines>, machine: Option<Machine>, window: &mut Window, cx: &mut App) {
    let title = match &machine {
        Some(m) => format!("Edit {}", m.name),
        None => "Add a server".to_string(),
    };
    let form = cx.new(|cx| ServerForm::new(machines, machine, window, cx));
    window.open_dialog(cx, move |dialog, _, _| dialog.title(title.clone()).w(px(680.)).child(form.clone()));
}

/// Offers the hosts of `~/.ssh/config` that are not servers yet.
pub fn import_from_ssh(machines: Entity<Machines>, window: &mut Window, cx: &mut App) {
    let hosts = devbench_core::sshconf::list_hosts();
    window.open_dialog(cx, move |dialog, _, cx| {
        let p = Look::get(cx).palette.clone();
        let configured = machines.read(cx).config.machines.clone();
        let offer: Vec<SshHostEntry> = importable(&hosts, &configured).into_iter().cloned().collect();
        let rows = offer.into_iter().enumerate().map(|(i, h)| {
            let machines = machines.clone();
            let detail = [
                (h.host_name != h.alias).then(|| h.host_name.clone()),
                (!h.user.is_empty()).then(|| format!("user {}", h.user)),
                (h.port != 22).then(|| format!("port {}", h.port)),
                (!h.proxy_jump.is_empty()).then(|| format!("via {}", h.proxy_jump)),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ");
            h_flex()
                .h(size::ROW)
                .gap_2()
                .child(div().w(px(160.)).truncate().child(h.alias.clone()))
                .child(div().flex_1().min_w_0().truncate().text_xs().text_color(color(p.faint)).child(detail))
                .child(Button::new(("import-host", i)).xsmall().label("Add").on_click(move |_, window, cx| {
                    let machine = machine_from_ssh(&h);
                    let task = machines.update(cx, |m, cx| m.save_machine(machine, cx));
                    window
                        .spawn(cx, async move |cx| {
                            let result = task.await;
                            cx.update(|window, cx| {
                                let note = match result {
                                    Ok(name) => Notification::success(format!("{name} added. Its ⋯ menu edits it.")),
                                    Err(e) => Notification::error(format!("{e:#}")),
                                };
                                window.push_notification(note, cx);
                                window.refresh();
                            })
                            .ok();
                        })
                        .detach();
                }))
        });
        let rows: Vec<_> = rows.collect();
        dialog.title("Import from ~/.ssh/config").w(px(560.)).child(
            v_flex()
                .gap_1()
                .text_sm()
                .when(rows.is_empty(), |d| {
                    d.child(
                        div()
                            .text_color(color(p.faint))
                            .child("Every host in ~/.ssh/config is set up already, or there are none."),
                    )
                })
                .children(rows),
        )
    });
}

/// The app's own options.
/// The app's settings; `agents` opens the page of the agent programs.
pub fn general(
    machines: Entity<Machines>,
    agents: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let agents = std::rc::Rc::new(agents);
    let path = devbench_core::config::config_path().map(|p| p.display().to_string()).unwrap_or_default();
    window.open_dialog(cx, move |dialog, _, cx| {
        let p = Look::get(cx).palette.clone();
        let autostart = devbench_client::daemon::autostart_enabled();
        let error = machines.read(cx).config_error.clone();
        let reveal = path.clone();
        let agents = agents.clone();
        let theme = crate::theme::choice(cx);
        let theme_button = |id: &'static str, label: &'static str, c: crate::theme::Choice| {
            Button::new(id)
                .xsmall()
                .ghost()
                .selected(theme == c)
                .label(label)
                .on_click(move |_, window, cx| crate::theme::choose(c, window, cx))
        };
        dialog.title("Settings").w(px(520.)).child(
            v_flex()
                .gap_3()
                .text_sm()
                .child(
                    h_flex()
                        .gap_1()
                        .child(div().flex_1().child("Theme"))
                        .child(theme_button("theme-system", "System", crate::theme::Choice::System))
                        .child(theme_button("theme-light", "Light", crate::theme::Choice::Light))
                        .child(theme_button("theme-dark", "Dark", crate::theme::Choice::Dark)),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            v_flex().flex_1().child("Agent programs").child(
                                div()
                                    .text_xs()
                                    .text_color(color(p.faint))
                                    .child("Claude Code, Codex and OpenCode: version, sign-in, updates."),
                            ),
                        )
                        .child(Button::new("open-agents").small().label("Open").on_click(move |_, window, cx| {
                            window.close_dialog(cx);
                            agents(window, cx);
                        })),
                )
                .child(
                    Checkbox::new("autostart")
                        .small()
                        .label("Start devbenchd when I log in")
                        .checked(autostart)
                        .on_click(|on: &bool, window, cx| {
                            if let Err(e) = devbench_client::daemon::set_autostart(*on) {
                                window.push_notification(Notification::error(format!("{e:#}")), cx);
                            }
                            window.refresh();
                        }),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(color(p.faint))
                        .child("Sessions are then there right after you log in, before DevBench opens."),
                )
                .child(
                    v_flex()
                        .gap_1()
                        .child(div().text_xs().text_color(color(p.faint)).child("Servers are kept in"))
                        .child(
                            h_flex()
                                .gap_2()
                                .child(div().flex_1().min_w_0().truncate().text_xs().child(path.clone()))
                                .child(
                                    Button::new("reveal-config")
                                        .xsmall()
                                        .ghost()
                                        .label("Show in folder")
                                        .on_click(move |_, _, cx| cx.reveal_path(std::path::Path::new(&reveal))),
                                ),
                        )
                        .children(error.map(|e| div().text_xs().text_color(color(p.danger)).child(e))),
                ),
        )
    });
}

#[cfg(test)]
mod tests {
    use super::{importable, machine_from_ssh, new_vm, parse_port};
    use devbench_core::config::Machine;
    use devbench_core::sshconf::SshHostEntry;

    #[test]
    fn a_new_vm_can_be_saved_without_a_guest_user() {
        let mut config = devbench_core::config::Config {
            machines: vec![Machine { ssh_host: "lab".into(), vms: vec![new_vm("win11", "")], ..Default::default() }],
        };
        config.normalize().expect("saves");
        let vm = &config.machines[0].vms[0];
        assert_eq!((vm.name.as_str(), vm.libvirt_uri.as_str()), ("win11", "qemu:///system"));
    }

    #[test]
    fn ports_in_fields() {
        assert_eq!(parse_port("", "SSH port", 0), Ok(0));
        assert_eq!(parse_port(" 2222 ", "SSH port", 0), Ok(2222));
        assert!(parse_port("70000", "SSH port", 0).unwrap_err().contains("SSH port"));
        assert!(parse_port("abc", "VNC port", 5900).is_err());
    }

    #[test]
    fn importing_skips_servers_set_up_already() {
        let host = |a: &str| SshHostEntry {
            alias: a.into(),
            host_name: format!("{a}.example.com"),
            user: String::new(),
            port: 22,
            proxy_jump: String::new(),
        };
        let hosts = [host("lab"), host("nas")];
        let machines = [Machine { ssh_host: "LAB".into(), ..Default::default() }];
        let left: Vec<_> = importable(&hosts, &machines).iter().map(|h| h.alias.clone()).collect();
        assert_eq!(left, ["nas"]);
        let m = machine_from_ssh(&hosts[1]);
        assert_eq!((m.name.as_str(), m.ssh_host.as_str(), m.ssh_user.as_str()), ("nas", "nas", ""));
    }
}
