//! The servers and VMs from DevBench's config, and what each one is doing right now. The app
//! talks to them itself through `devbench-core` (SSH, Wake-on-LAN, libvirt), as the old app
//! did; devbenchd is not involved. Each server is polled in a loop of its own: every two
//! seconds while the servers page is shown, every ten otherwise, every second for a while
//! after an action so its effect shows quickly.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use devbench_core::config::Config;
use devbench_core::error::HostKeyProblem;
use devbench_core::files::{Drive, Fs, Listing, Location, Progress};
use devbench_core::server::ServerCheck;
use devbench_core::status::MachineStatus;
use devbench_core::{Core, PowerAction, VmAction};
use gpui_kit::*;

/// How long a server that stops answering keeps its last status, marked as not responding,
/// before it counts as off: a busy server (updates, SSH restarting) is not asleep.
pub const GRACE: Duration = Duration::from_secs(60);
/// How long an action keeps its server on the fast poll.
const BOOST: Duration = Duration::from_secs(60);
/// The longest a transition ("Starting…") is shown without the state it waits for.
const PENDING_MAX: Duration = Duration::from_secs(120);
/// How often the config file is checked for changes made elsewhere.
const CONFIG_EVERY: Duration = Duration::from_secs(3);
/// How often an online server is asked what it lacks and which updates wait.
const CHECK_EVERY: Duration = Duration::from_secs(10 * 60);
/// Opening the page asks again if the last answer is older than this (a setup step may have
/// run meanwhile).
const CHECK_ON_OPEN: Duration = Duration::from_secs(15);

/// What a server is, as the page shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Not asked yet.
    Checking,
    Online,
    /// Was online, polls fail since this long: its last figures stay.
    NotResponding(Duration),
    Offline,
}

/// What a transition waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Goal {
    /// The server answers (after Wake-on-LAN).
    Online,
    /// The server stops answering (shut down).
    Offline,
    /// The server went away and answers again (restart).
    Back { seen_down: bool },
    /// The VM is (not) running.
    Running(bool),
    /// The VM runs again after a while (restart: libvirt may report it running throughout).
    Rebooted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pending {
    pub label: &'static str,
    pub goal: Goal,
    pub since: Instant,
}

impl Pending {
    pub fn new(label: &'static str, goal: Goal, now: Instant) -> Self {
        Pending { label, goal, since: now }
    }
}

/// One server's live state.
#[derive(Default)]
pub struct Live {
    pub status: Option<MachineStatus>,
    /// Why the last poll failed.
    pub error: Option<String>,
    /// The last poll failed on a host key the user has to decide about.
    pub host_key: Option<HostKeyProblem>,
    /// Polled at least once.
    pub polled: bool,
    /// When polls started failing while the server was online.
    pub lost_at: Option<Instant>,
    /// A transition of the server itself.
    pub pending: Option<Pending>,
    /// Transitions of its VMs, by VM id.
    pub vm_pending: HashMap<String, Pending>,
    /// Transitions that ended without reaching their goal, not told to the user yet:
    /// the VM id (None for the server itself) and what it waited for.
    pub gave_up: Vec<(Option<String>, Goal)>,
}

impl Live {
    pub fn state(&self, now: Instant) -> State {
        match (&self.status, self.lost_at) {
            _ if !self.polled => State::Checking,
            (Some(s), Some(at)) if s.online => State::NotResponding(now.saturating_duration_since(at)),
            (Some(s), None) if s.online => State::Online,
            _ => State::Offline,
        }
    }

    /// Takes in a poll's answer: a failed poll keeps an online server's figures for a while.
    pub fn polled(&mut self, result: Result<MachineStatus>, now: Instant) {
        self.polled = true;
        match result {
            Ok(status) => {
                self.status = Some(status);
                self.error = None;
                self.host_key = None;
                self.lost_at = None;
            }
            Err(e) => {
                self.host_key = e.chain().find_map(|c| c.downcast_ref::<HostKeyProblem>()).cloned();
                self.error = Some(format!("{e:#}"));
                // Told to go away: no grace, it is off.
                let expected =
                    self.pending.as_ref().is_some_and(|p| matches!(p.goal, Goal::Offline | Goal::Back { .. }));
                if self.status.as_ref().is_some_and(|s| s.online) && !expected {
                    let since = *self.lost_at.get_or_insert(now);
                    if now.saturating_duration_since(since) > GRACE {
                        self.status = None;
                    }
                } else {
                    self.status = None;
                }
            }
        }
        self.settle(now);
    }

    /// Ends the transitions whose goal is reached, or that waited too long.
    pub fn settle(&mut self, now: Instant) {
        let state = self.state(now);
        let (online, offline) = (state == State::Online, state == State::Offline);
        if let Some(p) = &mut self.pending {
            let reached = match &mut p.goal {
                Goal::Online => online,
                Goal::Offline => offline,
                Goal::Back { seen_down } => {
                    *seen_down |= offline;
                    *seen_down && online
                }
                _ => true,
            };
            if reached {
                self.pending = None;
            } else if now.saturating_duration_since(p.since) > PENDING_MAX {
                self.gave_up.push((None, p.goal));
                self.pending = None;
            }
        }
        let vms = self.status.as_ref().map(|s| &s.vms);
        let gave_up = &mut self.gave_up;
        self.vm_pending.retain(|id, p| {
            let running = vms.and_then(|v| v.iter().find(|v| v.id == *id)).map(|v| v.running);
            let reached = match p.goal {
                Goal::Running(want) => running == Some(want),
                Goal::Rebooted => {
                    now.saturating_duration_since(p.since) > Duration::from_secs(8) && running == Some(true)
                }
                _ => true,
            };
            let late = now.saturating_duration_since(p.since) > PENDING_MAX;
            if !reached && late {
                gave_up.push((Some(id.clone()), p.goal));
            }
            !reached && !late
        });
    }
}

/// What to tell the user when an action showed no effect in time.
pub fn gave_up_text(server: &str, vm: Option<&str>, goal: Goal) -> String {
    match (vm, goal) {
        (Some(vm), Goal::Running(false)) => format!(
            "{vm} is still running two minutes after the shutdown. A guest that is still starting may ignore it: \
             try again, or turn it off."
        ),
        (Some(vm), Goal::Running(true)) => format!("{vm} has not started within two minutes."),
        (Some(vm), _) => format!("{vm} is not running again two minutes after the restart."),
        (None, Goal::Online) => {
            format!("{server} has not woken up within two minutes. Is Wake-on-LAN enabled in its firmware?")
        }
        (None, Goal::Offline) => format!("{server} still answers two minutes after the shutdown."),
        (None, _) => format!("{server} is not back two minutes after the restart."),
    }
}

/// An action on a server or VM that showed no effect in time, for the window to tell.
pub struct GaveUp(pub String);

impl EventEmitter<GaveUp> for Machines {}

/// DevBench's update on a server ended: what to tell the user, and whether it went through.
pub struct UpdateFinished {
    pub text: String,
    pub ok: bool,
}

impl EventEmitter<UpdateFinished> for Machines {}

/// What DevBench needs on a server, what is there, and the waiting updates, as last asked.
#[derive(Default)]
pub struct Check {
    pub result: Option<ServerCheck>,
    pub error: Option<String>,
    /// When the last answer came.
    pub at: Option<Instant>,
    pub running: bool,
}

impl Check {
    fn due(&self, every: Duration, now: Instant) -> bool {
        !self.running && self.at.is_none_or(|t| now.saturating_duration_since(t) > every)
    }
}

/// How DevBench's last update on a server ended, for the notice.
pub fn update_finished_text(server: &str, check: &ServerCheck) -> (String, bool) {
    let Some(last) = &check.last_update else {
        return (format!("The update on {server} ended."), true);
    };
    let restart = if check.reboot_required { " A restart finishes them." } else { "" };
    match last.code {
        Some(0) if last.upgraded == 0 => (format!("{server} is up to date.{restart}"), true),
        Some(0) => (
            format!(
                "{} update{} installed on {server}.{restart}",
                last.upgraded,
                if last.upgraded == 1 { "" } else { "s" }
            ),
            true,
        ),
        Some(code) => (format!("The update on {server} stopped at an error (exit code {code}). See its log."), false),
        None => (format!("The update on {server} did not finish. See its log."), false),
    }
}

pub struct Machines {
    core: Arc<Core>,
    runtime: tokio::runtime::Handle,
    pub config: Config,
    /// The config file could not be read.
    pub config_error: Option<String>,
    pub live: HashMap<String, Live>,
    /// The servers page is shown: poll often.
    watching: bool,
    /// When each server is polled next.
    next_poll: HashMap<String, Instant>,
    boost_until: HashMap<String, Instant>,
    /// Servers boosted while their poll ran: poll again right away.
    poked: HashSet<String>,
    /// Servers whose loop runs.
    loops: HashSet<String>,
    /// What each server lacks and which updates wait.
    pub checks: HashMap<String, Check>,
    /// Servers whose update just ended: the next check's answer is told.
    update_ended: HashSet<String>,
    /// Ports of servers and guests forwarded to this PC.
    forwards: Arc<devbench_core::forward::Forwards>,
    /// Small live pictures of the VMs' screens and the servers' desktops, by `preview_key`.
    pub previews: HashMap<String, Preview>,
    /// What running guests report about themselves, by `preview_key`.
    pub guests: HashMap<String, GuestReport>,
    /// Pictures replaced since the Servers page last drew; it frees them with its window.
    pub retired: Vec<Arc<RenderImage>>,
    /// The VNC connections the pictures come through, kept while the page shows.
    screens: Arc<std::sync::Mutex<HashMap<String, Arc<devbench_core::vncclient::Screen>>>>,
    /// The loops fetching pictures and guest reports, while the page shows.
    dashboard: Vec<Task<()>>,
}

/// A small live picture of a VM's screen or a server's desktop.
#[derive(Clone, Default)]
pub struct Preview {
    pub image: Option<Arc<RenderImage>>,
    pub error: Option<String>,
    version: u64,
    at: Option<Instant>,
}

/// What a running guest reports about itself over its SSH.
#[derive(Clone, Default)]
pub struct GuestReport {
    pub stats: Option<devbench_core::guest::GuestStats>,
    pub error: Option<String>,
    at: Option<Instant>,
}

/// How often a picture is fetched, and after a failure.
const PREVIEW_EVERY: Duration = Duration::from_secs(5);
const PREVIEW_AFTER_ERROR: Duration = Duration::from_secs(60);
/// How often a guest is asked (PowerShell takes seconds to start).
const GUEST_EVERY: Duration = Duration::from_secs(15);
/// The longer side of a picture, in pixels.
const PREVIEW_SIDE: usize = 360;

/// "machine/vm", or "machine/" for its desktop.
pub fn preview_key(machine: &str, vm: Option<&str>) -> String {
    format!("{machine}/{}", vm.unwrap_or(""))
}

/// Whether something fetched at `at` is due again.
pub fn due(at: Option<Instant>, failed: bool, now: Instant, every: Duration, after_error: Duration) -> bool {
    at.is_none_or(|at| now.duration_since(at) >= if failed { after_error } else { every })
}

impl Machines {
    pub fn new(runtime: tokio::runtime::Handle, cx: &mut Context<Self>) -> Self {
        let (core, config_error) = Core::load();
        let core = Arc::new(core);
        let config = core.config();
        let mut machines = Machines {
            core,
            runtime,
            config,
            config_error,
            live: HashMap::new(),
            watching: false,
            next_poll: HashMap::new(),
            boost_until: HashMap::new(),
            poked: HashSet::new(),
            loops: HashSet::new(),
            checks: HashMap::new(),
            update_ended: HashSet::new(),
            forwards: Arc::default(),
            previews: HashMap::new(),
            guests: HashMap::new(),
            retired: Vec::new(),
            screens: Arc::default(),
            dashboard: Vec::new(),
        };
        machines.restore_forwards(cx);
        machines.start_loops(cx);
        machines.watch_config(cx);
        machines
    }

    pub fn set_watching(&mut self, on: bool, cx: &mut Context<Self>) {
        if on && !self.watching {
            // Fresh figures as soon as the page opens, and a fresh check of the online servers.
            let now = Instant::now();
            for t in self.next_poll.values_mut() {
                *t = (*t).min(now);
            }
            let online: Vec<String> = self
                .live
                .iter()
                .filter(|(id, l)| l.state(now) == State::Online && self.check_due(id, CHECK_ON_OPEN, now))
                .map(|(id, _)| id.clone())
                .collect();
            for id in online {
                self.check(&id, cx);
            }
        }
        self.watching = on;
        if on && self.dashboard.is_empty() {
            self.dashboard = vec![self.preview_loop(cx), self.guest_loop(cx)];
        }
        if !on {
            // The pictures' connections close with the page; so do the loops.
            self.dashboard.clear();
            self.screens.lock().unwrap().clear();
            let old: Vec<_> = self.previews.drain().filter_map(|(_, p)| p.image).collect();
            self.retired.extend(old);
        }
    }

    /// The screens worth a picture now: running VMs with VNC and the desktops of online servers,
    /// with their key, password and the picture already shown.
    fn preview_targets(&self, now: Instant) -> Vec<(String, String, Option<String>, String, u64)> {
        let mut out = Vec::new();
        for m in &self.config.machines {
            let Some(live) = self.live.get(&m.id) else { continue };
            if live.state(now) != State::Online {
                continue;
            }
            let mut want = |vm: Option<&str>, password: &str| {
                let key = preview_key(&m.id, vm);
                let p = self.previews.get(&key);
                if p.is_none_or(|p| due(p.at, p.error.is_some(), now, PREVIEW_EVERY, PREVIEW_AFTER_ERROR)) {
                    let seen = p.map_or(0, |p| p.version);
                    out.push((key, m.id.clone(), vm.map(str::to_string), password.to_string(), seen));
                }
            };
            if m.desktop_vnc_port != 0 {
                want(None, "");
            }
            for vm in &m.vms {
                let running =
                    live.status.as_ref().and_then(|s| s.vms.iter().find(|v| v.id == vm.id)).is_some_and(|v| v.running);
                if running && vm.vnc_mode != devbench_core::config::VncMode::None {
                    want(Some(&vm.id), &vm.vnc_password);
                }
            }
        }
        out
    }

    /// Fetches the pictures in turn while the page shows.
    fn preview_loop(&self, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                let Ok(targets) = this.update(cx, |m, _| m.preview_targets(Instant::now())) else { return };
                for (key, machine, vm, password, seen) in targets {
                    let Ok(task) = this.update(cx, |m, cx| {
                        let (screens, key) = (m.screens.clone(), key.clone());
                        m.run(
                            move |core| async move {
                                let cached = screens.lock().unwrap().get(&key).filter(|s| s.is_alive()).cloned();
                                let screen = match cached {
                                    Some(s) => s,
                                    None => {
                                        let (conn, channel, _) = match &vm {
                                            Some(vm) => core.vnc_channel(&machine, vm).await?,
                                            None => core.machine_vnc_channel(&machine).await?,
                                        };
                                        let s = Arc::new(
                                            devbench_core::vncclient::Screen::connect(conn, channel, password).await?,
                                        );
                                        s.set_refresh(Duration::from_secs(1));
                                        screens.lock().unwrap().insert(key, s.clone());
                                        s
                                    }
                                };
                                Ok(screen.thumbnail_if_newer(seen, PREVIEW_SIDE).await)
                            },
                            cx,
                        )
                    }) else {
                        return;
                    };
                    let result = task.await;
                    let ok = this.update(cx, |m, cx| {
                        if !m.watching {
                            return;
                        }
                        let p = m.previews.entry(key.clone()).or_default();
                        p.at = Some(Instant::now());
                        match result {
                            Ok(Some(frame)) => {
                                let buffer =
                                    image::ImageBuffer::from_raw(frame.width as u32, frame.height as u32, frame.bgra)
                                        .expect("BGRA of the thumbnail's size");
                                let fresh = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
                                if let Some(old) = p.image.replace(fresh) {
                                    m.retired.push(old);
                                }
                                p.version = frame.version;
                                p.error = None;
                            }
                            Ok(None) => p.error = None,
                            Err(e) => {
                                p.error = Some(format!("{e:#}"));
                                m.screens.lock().unwrap().remove(&key);
                            }
                        }
                        cx.notify();
                    });
                    if ok.is_err() {
                        return;
                    }
                }
                // Pictures of screens that went away go too.
                let ok = this.update(cx, |m, _| {
                    let now = Instant::now();
                    let wanted: HashSet<String> = m
                        .config
                        .machines
                        .iter()
                        .filter(|x| m.live.get(&x.id).is_some_and(|l| l.state(now) == State::Online))
                        .flat_map(|x| {
                            let vms = x.vms.iter().map(|v| preview_key(&x.id, Some(&v.id)));
                            std::iter::once(preview_key(&x.id, None)).chain(vms)
                        })
                        .collect();
                    let gone: Vec<String> = m.previews.keys().filter(|k| !wanted.contains(*k)).cloned().collect();
                    for k in gone {
                        if let Some(img) = m.previews.remove(&k).and_then(|p| p.image) {
                            m.retired.push(img);
                        }
                        m.screens.lock().unwrap().remove(&k);
                    }
                });
                if ok.is_err() {
                    return;
                }
                cx.background_executor().timer(Duration::from_millis(1500)).await;
            }
        })
    }

    /// Asks the running guests with SSH about themselves, one after another, while the page shows.
    fn guest_loop(&self, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                let Ok(targets) = this.update(cx, |m, _| {
                    let now = Instant::now();
                    let mut out = Vec::new();
                    for x in &m.config.machines {
                        let Some(live) = m.live.get(&x.id).filter(|l| l.state(now) == State::Online) else { continue };
                        for vm in x.vms.iter().filter(|v| !v.guest_ssh_user.trim().is_empty()) {
                            let running = live
                                .status
                                .as_ref()
                                .and_then(|s| s.vms.iter().find(|v| v.id == vm.id))
                                .is_some_and(|v| v.running);
                            let key = preview_key(&x.id, Some(&vm.id));
                            let at = m.guests.get(&key).and_then(|g| g.at);
                            if running && due(at, false, now, GUEST_EVERY, GUEST_EVERY) {
                                out.push((key, x.id.clone(), vm.id.clone()));
                            }
                        }
                    }
                    out
                }) else {
                    return;
                };
                for (key, machine, vm) in targets {
                    let Ok(task) = this.update(cx, |m, cx| {
                        m.run(move |core| async move { core.guest_stats(&machine, &vm).await }, cx)
                    }) else {
                        return;
                    };
                    let result = task.await;
                    let ok = this.update(cx, |m, cx| {
                        let g = m.guests.entry(key).or_default();
                        g.at = Some(Instant::now());
                        match result {
                            Ok(stats) => {
                                g.stats = Some(stats);
                                g.error = None;
                            }
                            Err(e) => g.error = Some(format!("{e:#}")),
                        }
                        cx.notify();
                    });
                    if ok.is_err() {
                        return;
                    }
                }
                cx.background_executor().timer(Duration::from_secs(2)).await;
            }
        })
    }

    fn check_due(&self, id: &str, every: Duration, now: Instant) -> bool {
        self.checks.get(id).is_none_or(|c| c.due(every, now))
    }

    /// Asks the server what DevBench needs there and which updates wait.
    pub fn check(&mut self, id: &str, cx: &mut Context<Self>) {
        let entry = self.checks.entry(id.to_string()).or_default();
        if entry.running {
            return;
        }
        entry.running = true;
        cx.notify();
        let key = id.to_string();
        let task = self.run(move |core| async move { core.server_check(&key).await }, cx);
        let id = id.to_string();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |m, cx| {
                let check = m.checks.entry(id.clone()).or_default();
                check.running = false;
                check.at = Some(Instant::now());
                match result {
                    Ok(r) => {
                        check.result = Some(r);
                        check.error = None;
                    }
                    Err(e) => check.error = Some(format!("{e:#}")),
                }
                if m.update_ended.remove(&id)
                    && let Some(r) = &m.checks[&id].result
                {
                    let name = m.config.machines.iter().find(|x| x.id == id).map_or(id.as_str(), |x| x.name.as_str());
                    let (text, ok) = update_finished_text(name, r);
                    cx.emit(UpdateFinished { text, ok });
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Polls the server now and every second for a while.
    pub fn boost(&mut self, id: &str) {
        let now = Instant::now();
        self.boost_until.insert(id.to_string(), now + BOOST);
        self.next_poll.insert(id.to_string(), now);
        self.poked.insert(id.to_string());
    }

    fn interval(&self, id: &str, now: Instant) -> Duration {
        if self.boost_until.get(id).is_some_and(|t| *t > now) {
            Duration::from_secs(1)
        } else if self.watching {
            Duration::from_secs(2)
        } else {
            Duration::from_secs(10)
        }
    }

    fn start_loops(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<String> = self.config.machines.iter().map(|m| m.id.clone()).collect();
        for id in ids {
            self.live.entry(id.clone()).or_default();
            if self.loops.insert(id.clone()) {
                self.next_poll.insert(id.clone(), Instant::now());
                self.spawn_loop(id, cx);
            }
        }
        let known: HashSet<&str> = self.config.machines.iter().map(|m| m.id.as_str()).collect();
        self.live.retain(|id, _| known.contains(id.as_str()));
    }

    /// One steady loop per server: wait until it is due, poll, take in the answer. It ends
    /// when the server leaves the config.
    fn spawn_loop(&mut self, id: String, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                // Wait until due, in short steps so a boost takes effect at once.
                loop {
                    let due = this.update(cx, |m, _| {
                        if !m.config.machines.iter().any(|x| x.id == id) {
                            m.loops.remove(&id);
                            m.next_poll.remove(&id);
                            return None;
                        }
                        let due = m.next_poll.get(&id).is_none_or(|t| *t <= Instant::now());
                        if due {
                            m.poked.remove(&id);
                        }
                        Some(due)
                    });
                    match due {
                        Ok(Some(true)) => break,
                        Ok(Some(false)) => cx.background_executor().timer(Duration::from_millis(200)).await,
                        _ => return,
                    }
                }
                let Ok(task) = this.update(cx, |m, cx| {
                    let id = id.clone();
                    m.run(move |core| async move { core.status(&id).await }, cx)
                }) else {
                    return;
                };
                let result = task.await;
                let ok = this.update(cx, |m, cx| {
                    let now = Instant::now();
                    if let Some(live) = m.live.get_mut(&id) {
                        let updating =
                            |l: &Live| l.status.as_ref().and_then(|s| s.updating.as_ref()).is_some_and(|u| u.devbench);
                        let was_updating = updating(live);
                        live.polled(result, now);
                        let online = live.state(now) == State::Online;
                        // DevBench's update ended: check again, and tell how it went.
                        if was_updating && !updating(live) && online {
                            m.update_ended.insert(id.clone());
                            m.checks.entry(id.clone()).or_default().at = None;
                        }
                        let late = std::mem::take(&mut live.gave_up);
                        let server = m.config.machines.iter().find(|x| x.id == id);
                        for (vm, goal) in late {
                            let name = server.map_or(id.as_str(), |s| s.name.as_str());
                            let vm_name = vm.as_ref().map(|v| {
                                server
                                    .and_then(|s| s.vms.iter().find(|x| x.id == *v))
                                    .map_or(v.as_str(), |x| x.name.as_str())
                            });
                            cx.emit(GaveUp(gave_up_text(name, vm_name, goal)));
                        }
                        if online && m.check_due(&id, CHECK_EVERY, now) {
                            m.check(&id, cx);
                        }
                    }
                    // A boost while the poll ran asks for the next one at once.
                    let next = if m.poked.contains(&id) { now } else { now + m.interval(&id, now) };
                    m.next_poll.insert(id.clone(), next);
                    cx.notify();
                });
                if ok.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// Re-reads the config file when another program (the old app, an editor) changed it.
    fn watch_config(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(CONFIG_EVERY).await;
                let Ok(core) = this.update(cx, |m, _| m.core.clone()) else { return };
                let result = cx.background_spawn(async move { core.refresh_config().map(|_| core.config()) }).await;
                let ok = this.update(cx, |m, cx| {
                    match result {
                        Ok(config) => {
                            m.config = config;
                            m.config_error = None;
                            m.start_loops(cx);
                        }
                        Err(e) => m.config_error = Some(format!("{e:#}")),
                    }
                    cx.notify();
                });
                if ok.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// Runs one of the core's calls on the I/O runtime; the answer comes back as a task.
    fn run<T, F>(&self, call: impl FnOnce(Arc<Core>) -> F, cx: &App) -> Task<Result<T>>
    where
        T: Send + 'static,
        F: Future<Output = Result<T>> + Send + 'static,
    {
        let handle = self.runtime.spawn(call(self.core.clone()));
        cx.background_spawn(async move { handle.await.map_err(|e| anyhow!(e))? })
    }

    /// Starts an action on a server; on success its transition shows until the poll sees it done.
    fn act<F>(
        &mut self,
        id: &str,
        vm: Option<&str>,
        pending: Pending,
        call: impl FnOnce(Arc<Core>) -> F,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>>
    where
        F: Future<Output = Result<()>> + Send + 'static,
    {
        let task = self.run(call, cx);
        let (id, vm) = (id.to_string(), vm.map(str::to_string));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |m, cx| {
                if result.is_ok() {
                    let now = Instant::now();
                    if let Some(live) = m.live.get_mut(&id) {
                        live.settle(now);
                        match vm {
                            Some(vm) => {
                                live.vm_pending.insert(vm, pending.clone());
                            }
                            None => live.pending = Some(pending.clone()),
                        }
                    }
                    m.boost(&id);
                    cx.notify();
                }
            })
            .ok();
            result
        })
    }

    pub fn wake(&mut self, id: &str, cx: &mut Context<Self>) -> Task<Result<()>> {
        let key = id.to_string();
        let pending = Pending::new("Waking up…", Goal::Online, Instant::now());
        self.act(id, None, pending, move |core| async move { core.wake(&key).await }, cx)
    }

    pub fn power(&mut self, id: &str, action: PowerAction, cx: &mut Context<Self>) -> Task<Result<()>> {
        let key = id.to_string();
        let pending = match action {
            PowerAction::Poweroff => Pending::new("Shutting down…", Goal::Offline, Instant::now()),
            PowerAction::Reboot => Pending::new("Restarting…", Goal::Back { seen_down: false }, Instant::now()),
        };
        self.act(id, None, pending, move |core| async move { core.power(&key, action).await }, cx)
    }

    pub fn vm_action(&mut self, id: &str, vm: &str, action: VmAction, cx: &mut Context<Self>) -> Task<Result<()>> {
        let (key, vm_key) = (id.to_string(), vm.to_string());
        let now = Instant::now();
        let pending = match action {
            VmAction::Start => Pending::new("Starting…", Goal::Running(true), now),
            VmAction::Shutdown => Pending::new("Shutting down…", Goal::Running(false), now),
            VmAction::Destroy => Pending::new("Turning off…", Goal::Running(false), now),
            VmAction::Reboot => Pending::new("Restarting…", Goal::Rebooted, now),
        };
        self.act(id, Some(vm), pending, move |core| async move { core.vm_action(&key, &vm_key, action).await }, cx)
    }

    pub fn vm_autostart(&mut self, id: &str, vm: &str, on: bool, cx: &mut Context<Self>) -> Task<Result<()>> {
        let (key, vm_key) = (id.to_string(), vm.to_string());
        let task = self.run(move |core| async move { core.vm_autostart(&key, &vm_key, on).await }, cx);
        let id = id.to_string();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |m, _| m.boost(&id)).ok();
            result
        })
    }

    /// Opens a terminal on a server or in a guest, at the given size.
    pub fn open_shell(
        &self,
        target: &crate::terminal::RemoteTarget,
        cols: u16,
        rows: u16,
        cx: &App,
    ) -> Task<Result<devbench_core::shell::Shell>> {
        let (machine, vm, step) = (target.machine.clone(), target.vm.clone(), target.step.clone());
        self.run(
            move |core| async move {
                core.shell(&machine, vm.as_deref(), cols.into(), rows.into(), step.as_deref()).await
            },
            cx,
        )
    }

    /// Connects to a server's desktop (`vm` None) or a VM's screen over VNC, and starts passing
    /// the view's mouse and keys on, in order, on the I/O runtime.
    pub fn open_screen(
        &self,
        target: &crate::terminal::RemoteTarget,
        cx: &App,
    ) -> Task<
        Result<(Arc<devbench_core::vncclient::Screen>, tokio::sync::mpsc::UnboundedSender<crate::screen::ScreenInput>)>,
    > {
        use crate::screen::ScreenInput;
        let (machine, vm) = (target.machine.clone(), target.vm.clone());
        let password = vm
            .as_ref()
            .and_then(|v| self.config.machines.iter().find(|m| m.id == machine)?.vms.iter().find(|x| x.id == *v))
            .map(|v| v.vnc_password.clone())
            .unwrap_or_default();
        self.run(
            move |core| async move {
                let (conn, channel, _) = match &vm {
                    Some(vm) => core.vnc_channel(&machine, vm).await?,
                    None => core.machine_vnc_channel(&machine).await?,
                };
                let screen = Arc::new(devbench_core::vncclient::Screen::connect_live(conn, channel, password).await?);
                screen.set_refresh(Duration::from_millis(16));
                let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<ScreenInput>();
                let s = screen.clone();
                tokio::spawn(async move {
                    while let Some(input) = rx.recv().await {
                        let sent = match input {
                            ScreenInput::Pointer { x, y, buttons } => s.pointer_at(x, y, buttons).await,
                            ScreenInput::Key { sym, down } => s.key_sym(sym, down).await,
                        };
                        if sent.is_err() {
                            return;
                        }
                    }
                });
                Ok((screen, tx))
            },
            cx,
        )
    }

    /// Runs a file operation on the system at `loc`; after an error the SFTP session is dropped,
    /// so the next call opens a fresh one (a server may have restarted meanwhile).
    fn on_fs<T, F>(&self, loc: &Location, op: impl FnOnce(Arc<Fs>) -> F + Send + 'static, cx: &App) -> Task<Result<T>>
    where
        T: Send + 'static,
        F: Future<Output = Result<T>> + Send + 'static,
    {
        let loc = loc.clone();
        self.run(
            move |core| async move {
                let fs = Arc::new(core.fs(&loc).await?);
                let result = op(fs).await;
                if result.is_err() {
                    core.forget_fs(&loc).await;
                }
                result
            },
            cx,
        )
    }

    /// A folder's entries; `path` None is the home folder.
    pub fn list(&self, loc: &Location, path: Option<String>, cx: &App) -> Task<Result<Listing>> {
        self.on_fs(
            loc,
            move |fs| async move {
                let path = match path {
                    Some(p) => p,
                    None => fs.home().await?,
                };
                fs.list(&path).await
            },
            cx,
        )
    }

    /// The disks to jump to on a system.
    pub fn drives(&self, loc: &Location, cx: &App) -> Task<Result<Vec<Drive>>> {
        let loc = loc.clone();
        self.run(move |core| async move { core.drives(&loc).await }, cx)
    }

    pub fn mkdir(&self, loc: &Location, path: String, cx: &App) -> Task<Result<()>> {
        self.on_fs(loc, move |fs| async move { fs.mkdir(&path).await }, cx)
    }

    pub fn rename(&self, loc: &Location, from: String, to: String, cx: &App) -> Task<Result<()>> {
        self.on_fs(loc, move |fs| async move { fs.rename(&from, &to).await }, cx)
    }

    /// Deletes files and folders (with what they hold).
    pub fn remove(&self, loc: &Location, paths: Vec<String>, cx: &App) -> Task<Result<()>> {
        self.on_fs(
            loc,
            move |fs| async move {
                for p in &paths {
                    fs.remove(p).await?;
                }
                Ok(())
            },
            cx,
        )
    }

    /// Copies (or moves) files from one system into a folder on another (or the same); its
    /// progress comes on the returned receiver while the task runs.
    #[allow(clippy::too_many_arguments)]
    pub fn copy(
        &self,
        id: String,
        from: &Location,
        sources: Vec<String>,
        to: &Location,
        dest: String,
        move_files: bool,
        cx: &App,
    ) -> (Task<Result<()>>, tokio::sync::mpsc::UnboundedReceiver<Progress>) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let (from, to) = (from.clone(), to.clone());
        let task = self.run(
            move |core| async move {
                let report = move |p: &Progress| {
                    tx.send(p.clone()).ok();
                };
                core.copy(id, &from, &sources, &to, &dest, move_files, &report).await
            },
            cx,
        );
        (task, rx)
    }

    pub fn cancel_transfer(&self, id: &str) {
        self.core.cancel_transfer(id);
    }

    /// Saves a server (a new one when its id is empty) into the config file and starts
    /// watching it; answers with the name it was saved under.
    pub fn save_machine(
        &mut self,
        machine: devbench_core::config::Machine,
        cx: &mut Context<Self>,
    ) -> Task<Result<String>> {
        let task = self.run(
            move |core| async move {
                let mut config = core.config();
                let new = machine.id.is_empty();
                match config.machines.iter_mut().find(|m| !new && m.id == machine.id) {
                    Some(slot) => *slot = machine.clone(),
                    None => config.machines.push(machine.clone()),
                }
                let saved = core.save_config(config)?;
                let stored =
                    if new { saved.machines.last() } else { saved.machines.iter().find(|m| m.id == machine.id) };
                let name = stored.map_or_else(String::new, |m| m.name.clone());
                Ok((saved, name))
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let (saved, name) = task.await?;
            this.update(cx, |m, cx| {
                m.config = saved;
                m.config_error = None;
                m.start_loops(cx);
                cx.notify();
            })?;
            Ok(name)
        })
    }

    /// Takes a server out of the config file.
    pub fn remove_machine(&mut self, id: &str, cx: &mut Context<Self>) -> Task<Result<()>> {
        let id = id.to_string();
        let task = self.run(
            move |core| async move {
                let mut config = core.config();
                config.machines.retain(|m| m.id != id);
                core.save_config(config)
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let saved = task.await?;
            this.update(cx, |m, cx| {
                m.config = saved;
                m.start_loops(cx);
                cx.notify();
            })?;
            Ok(())
        })
    }

    /// The VMs libvirt knows on a server.
    pub fn list_domains(&self, id: &str, uri: &str, cx: &App) -> Task<Result<Vec<String>>> {
        let (id, uri) = (id.to_string(), uri.to_string());
        self.run(move |core| async move { core.list_domains(&id, &uri).await }, cx)
    }

    /// Forwards a port of a server (or a guest) to this PC and remembers it for the next start.
    pub fn forward(
        &mut self,
        machine: &str,
        vm: Option<&str>,
        host: Option<String>,
        port: u16,
        cx: &mut Context<Self>,
    ) -> Task<Result<devbench_core::forward::ForwardInfo>> {
        let saved =
            crate::ports::Saved { machine: machine.to_string(), vm: vm.map(str::to_string), port, host: host.clone() };
        let forwards = self.forwards.clone();
        let task = self.run(
            move |core| async move {
                forwards.open(core, &saved.machine, saved.vm.as_deref(), saved.host.as_deref(), saved.port, None).await
            },
            cx,
        );
        let saved = crate::ports::Saved { machine: machine.to_string(), vm: vm.map(str::to_string), port, host };
        cx.spawn(async move |this, cx| {
            let info = task.await?;
            crate::ports::remember(saved, true);
            this.update(cx, |_, cx| cx.notify()).ok();
            Ok(info)
        })
    }

    pub fn stop_forward(&mut self, id: &str, cx: &mut Context<Self>) {
        self.forwards.close(id);
        cx.notify();
    }

    /// The forwards of a server (`vm` None) or of one of its guests.
    pub fn forwards_of(&self, machine: &str, vm: Option<&str>) -> Vec<devbench_core::forward::ForwardInfo> {
        self.forwards.list().into_iter().filter(|f| f.machine == machine && f.vm.as_deref() == vm).collect()
    }

    /// Every forward of a server and its guests.
    pub fn forwards_on(&self, machine: &str) -> Vec<devbench_core::forward::ForwardInfo> {
        self.forwards.list().into_iter().filter(|f| f.machine == machine).collect()
    }

    pub fn listening_ports(
        &self,
        machine: &str,
        vm: Option<&str>,
        cx: &App,
    ) -> Task<Result<Vec<devbench_core::forward::ListenPort>>> {
        let (machine, vm) = (machine.to_string(), vm.map(str::to_string));
        self.run(move |core| async move { core.listening_ports(&machine, vm.as_deref()).await }, cx)
    }

    /// Opens the forwards remembered from last time, for servers still in the config.
    fn restore_forwards(&mut self, cx: &mut Context<Self>) {
        let known: HashSet<String> = self.config.machines.iter().map(|m| m.id.clone()).collect();
        for s in crate::ports::load_saved().into_iter().filter(|s| known.contains(&s.machine)) {
            let forwards = self.forwards.clone();
            self.run(
                move |core| async move {
                    forwards.open(core, &s.machine, s.vm.as_deref(), s.host.as_deref(), s.port, None).await.map(|_| ())
                },
                cx,
            )
            .detach();
        }
    }

    /// The name a terminal on a server or in a guest goes by: "Devbench", "Windows · Devbench".
    pub fn target_title(&self, target: &crate::terminal::RemoteTarget) -> String {
        let Some(m) = self.config.machines.iter().find(|m| m.id == target.machine) else {
            return target.machine.clone();
        };
        match target.vm.as_ref().and_then(|v| m.vms.iter().find(|x| x.id == *v)) {
            Some(vm) => format!("{} · {}", vm.name, m.name),
            None => m.name.clone(),
        }
    }

    /// Trusts a server's new host key and polls it again.
    pub fn trust(&mut self, id: &str, key: &HostKeyProblem) -> Result<()> {
        self.core.trust_host_key(&key.host, key.port, &key.key)?;
        self.boost(id);
        Ok(())
    }
}

/// Bytes as the page shows them: "512 B", "7.8 GB".
pub fn bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut unit = 0;
    while v >= 1024.0 && unit < UNITS.len() - 1 {
        v /= 1024.0;
        unit += 1;
    }
    match unit {
        0 => format!("{n} B"),
        _ if v >= 100.0 => format!("{v:.0} {}", UNITS[unit]),
        _ => format!("{v:.1} {}", UNITS[unit]),
    }
}

/// A transfer rate: "1.2 MB/s".
pub fn rate(per_sec: f64) -> String {
    format!("{}/s", bytes(per_sec.max(0.0) as u64))
}

/// A time span, two units at most: "3d 4h", "5h 12m", "12m", "40s".
pub fn duration(secs: u64) -> String {
    let (d, h, m) = (secs / 86_400, secs % 86_400 / 3600, secs % 3600 / 60);
    match (d, h, m) {
        (0, 0, 0) => format!("{secs}s"),
        (0, 0, m) => format!("{m}m"),
        (0, h, m) => format!("{h}h {m}m"),
        (d, h, _) => format!("{d}d {h}h"),
    }
}

#[cfg(test)]
mod tests {
    use super::{GRACE, Goal, Live, Pending, State, bytes, duration, rate};
    use anyhow::anyhow;
    use devbench_core::error::HostKeyProblem;
    use devbench_core::status::{MachineStatus, VmStatus};
    use std::time::{Duration, Instant};

    fn up(vms: &[(&str, bool)]) -> MachineStatus {
        MachineStatus {
            online: true,
            vms: vms
                .iter()
                .map(|(id, running)| VmStatus { id: id.to_string(), running: *running, ..Default::default() })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn a_server_that_stops_answering_keeps_its_figures_for_a_while() {
        let t0 = Instant::now();
        let mut l = Live::default();
        assert_eq!(l.state(t0), State::Checking);
        l.polled(Ok(up(&[])), t0);
        assert_eq!(l.state(t0), State::Online);
        l.polled(Err(anyhow!("timeout")), t0 + Duration::from_secs(5));
        assert_eq!(l.state(t0 + Duration::from_secs(15)), State::NotResponding(Duration::from_secs(10)));
        l.polled(Err(anyhow!("timeout")), t0 + Duration::from_secs(5) + GRACE + Duration::from_secs(1));
        assert_eq!(l.state(t0), State::Offline);
        assert!(l.status.is_none());
    }

    #[test]
    fn an_offline_server_has_no_grace() {
        let t0 = Instant::now();
        let mut l = Live::default();
        l.polled(Err(anyhow!("no route to host")), t0);
        assert_eq!(l.state(t0), State::Offline);
        assert_eq!(l.error.as_deref(), Some("no route to host"));
    }

    #[test]
    fn a_shut_down_server_counts_as_off_at_the_first_failed_poll() {
        let t0 = Instant::now();
        let mut l = Live::default();
        l.polled(Ok(up(&[])), t0);
        l.pending = Some(Pending::new("Shutting down…", Goal::Offline, t0));
        // Still answers for a moment: still shutting down.
        l.polled(Ok(up(&[])), t0 + Duration::from_secs(1));
        assert!(l.pending.is_some());
        l.polled(Err(anyhow!("connection refused")), t0 + Duration::from_secs(2));
        assert_eq!(l.state(t0), State::Offline);
        assert!(l.pending.is_none());
    }

    #[test]
    fn a_restart_ends_when_the_server_is_back() {
        let t0 = Instant::now();
        let mut l = Live::default();
        l.polled(Ok(up(&[])), t0);
        l.pending = Some(Pending::new("Restarting…", Goal::Back { seen_down: false }, t0));
        l.polled(Err(anyhow!("refused")), t0 + Duration::from_secs(3));
        assert!(l.pending.is_some());
        l.polled(Ok(up(&[])), t0 + Duration::from_secs(40));
        assert!(l.pending.is_none());
    }

    #[test]
    fn vm_transitions_end_with_the_state_they_wait_for() {
        let t0 = Instant::now();
        let mut l = Live::default();
        l.polled(Ok(up(&[("a", false), ("b", true)])), t0);
        l.vm_pending.insert("a".into(), Pending::new("Starting…", Goal::Running(true), t0));
        l.vm_pending.insert("b".into(), Pending::new("Restarting…", Goal::Rebooted, t0));
        l.polled(Ok(up(&[("a", false), ("b", true)])), t0 + Duration::from_secs(2));
        assert_eq!(l.vm_pending.len(), 2);
        l.polled(Ok(up(&[("a", true), ("b", true)])), t0 + Duration::from_secs(10));
        assert!(l.vm_pending.is_empty());
        assert!(l.gave_up.is_empty());
        // Gives up after two minutes, and says so.
        l.vm_pending.insert("a".into(), Pending::new("Shutting down…", Goal::Running(false), t0));
        l.polled(Ok(up(&[("a", true)])), t0 + Duration::from_secs(121));
        assert!(l.vm_pending.is_empty());
        assert_eq!(l.gave_up, [(Some("a".to_string()), Goal::Running(false))]);
        assert!(super::gave_up_text("srv", Some("win"), Goal::Running(false)).starts_with("win is still running"));
    }

    #[test]
    fn a_host_key_problem_is_kept_for_the_user() {
        let problem = HostKeyProblem {
            host: "srv".into(),
            port: 22,
            fingerprint: "SHA256:x".into(),
            key: "ssh-ed25519 AAAA".into(),
            changed: false,
        };
        let mut l = Live::default();
        l.polled(Err(anyhow::Error::new(problem).context("connecting to srv")), Instant::now());
        assert_eq!(l.host_key.as_ref().map(|k| k.fingerprint.as_str()), Some("SHA256:x"));
        l.polled(Ok(up(&[])), Instant::now());
        assert!(l.host_key.is_none());
    }

    #[test]
    fn the_update_notice_says_how_it_ended() {
        use super::update_finished_text;
        use devbench_core::server::{LastUpdate, ServerCheck};
        let done = |code, upgraded, reboot| ServerCheck {
            last_update: Some(LastUpdate { code, upgraded, ..Default::default() }),
            reboot_required: reboot,
            ..Default::default()
        };
        assert_eq!(
            update_finished_text("srv", &done(Some(0), 12, false)),
            ("12 updates installed on srv.".into(), true)
        );
        assert_eq!(
            update_finished_text("srv", &done(Some(0), 1, true)),
            ("1 update installed on srv. A restart finishes them.".into(), true)
        );
        assert_eq!(update_finished_text("srv", &done(Some(0), 0, false)).0, "srv is up to date.");
        assert!(!update_finished_text("srv", &done(Some(100), 0, false)).1);
        assert!(!update_finished_text("srv", &done(None, 0, false)).1);
    }

    #[test]
    fn figures_in_words() {
        assert_eq!(bytes(512), "512 B");
        assert_eq!(bytes(8 * 1024 * 1024 * 1024 + 100 * 1024 * 1024), "8.1 GB");
        assert_eq!(bytes(930 * 1024 * 1024 * 1024), "930 GB");
        assert_eq!(rate(1_258_291.2), "1.2 MB/s");
        assert_eq!(duration(40), "40s");
        assert_eq!(duration(12 * 60 + 5), "12m");
        assert_eq!(duration(5 * 3600 + 12 * 60), "5h 12m");
        assert_eq!(duration(3 * 86_400 + 4 * 3600 + 59), "3d 4h");
    }
}
