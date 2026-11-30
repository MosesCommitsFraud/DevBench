//! The app's connection to devbenchd: made at start (devbenchd is started when it does not run
//! yet), the session list kept current from the daemon's events, and each terminal frame handed
//! to the open terminal of its session.
//!
//! `devbench-client` runs on tokio; GPUI has its own executor. Requests run on a small tokio
//! runtime and their results come back to GPUI as tasks.

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Result, anyhow};
use devbench_client::{Connection, Incoming};
use devbench_proto::lane::LaneInfo;
use devbench_proto::project::RepoInfo;
use devbench_proto::vcs::VcsState;
use devbench_proto::{Event, Request, Response, SessionId, SessionInfo};
use gpui_kit::*;

use crate::terminal::TerminalView;

/// What views with their own data (the issue tracker) hear from devbenchd.
#[derive(Clone, Debug)]
pub enum DaemonEvent {
    IssueUpdated(Box<devbench_proto::IssueInfo>),
    /// A session's git folder changed; its state is in `vcs`.
    VcsUpdated(SessionId),
    PrUpdated(Box<devbench_proto::PrInfo>),
    PrClosed(devbench_proto::PrRef),
    /// devbenchd woke a session about its pull request.
    PrWoke {
        session: SessionId,
        pr: devbench_proto::PrRef,
        reason: String,
    },
    /// A line an agent program's update printed.
    ProviderLog {
        provider: devbench_proto::ProviderId,
        line: String,
    },
    /// An agent program's state changed (an update queued, running or done).
    ProviderUpdated(Box<devbench_proto::ProviderInfo>),
}

impl EventEmitter<DaemonEvent> for Daemon {}

/// Something for the open terminals.
enum Delivery {
    Frame(Entity<TerminalView>, Vec<u8>),
    Lost(Vec<Entity<TerminalView>>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Connecting,
    Connected {
        server: String,
    },
    Failed(String),
    /// A devbenchd runs but speaks another protocol version. `daemon_is_older`: it kept running
    /// from before an update of the app, and restarting it helps; otherwise the app is older.
    Outdated {
        message: String,
        daemon_is_older: bool,
    },
}

pub struct Daemon {
    runtime: tokio::runtime::Handle,
    conn: Option<Arc<Connection>>,
    pub state: State,
    pub sessions: Vec<SessionInfo>,
    pub repos: Vec<RepoInfo>,
    pub lanes: Vec<LaneInfo>,
    /// Each session's git folder as devbenchd last reported it.
    pub vcs: HashMap<SessionId, VcsState>,
    /// The plans' limits as the agents last reported them.
    pub limits: Vec<devbench_proto::ProviderLimits>,
    terminals: HashMap<SessionId, WeakEntity<TerminalView>>,
}

impl Daemon {
    pub fn new(runtime: tokio::runtime::Handle, cx: &mut Context<Self>) -> Self {
        let mut daemon = Daemon {
            runtime,
            conn: None,
            state: State::Connecting,
            sessions: Vec::new(),
            repos: Vec::new(),
            lanes: Vec::new(),
            vcs: HashMap::new(),
            limits: Vec::new(),
            terminals: HashMap::new(),
        };
        daemon.connect(cx);
        daemon
    }

    pub fn connect(&mut self, cx: &mut Context<Self>) {
        self.attach(false, cx);
    }

    /// Ends the outdated devbenchd and starts this version's. Its running sessions end.
    pub fn restart(&mut self, cx: &mut Context<Self>) {
        self.attach(true, cx);
    }

    fn attach(&mut self, restart: bool, cx: &mut Context<Self>) {
        self.state = State::Connecting;
        cx.notify();
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let name = format!("devbench-app {}", env!("CARGO_PKG_VERSION"));
            let made = runtime
                .spawn(async move {
                    if restart {
                        devbench_client::daemon::restart(&name).await
                    } else {
                        devbench_client::daemon::connect_or_start(&name).await
                    }
                })
                .await;
            let (conn, mut incoming) = match made.map_err(|e| anyhow!(e)).and_then(|r| r) {
                Ok(c) => c,
                Err(e) => {
                    return this.update(cx, |d, cx| {
                        d.state = failed(&e);
                        cx.notify();
                    });
                }
            };
            let list = {
                let conn = conn.clone();
                runtime.spawn(async move { conn.request(Request::List).await }).await
            };
            let open = this.update(cx, |d, cx| {
                d.state = State::Connected { server: conn.server.clone() };
                d.conn = Some(conn);
                match list.map_err(|e| anyhow!(e)).and_then(|r| r) {
                    Ok(Response::Sessions(sessions)) => d.sessions = sessions,
                    Ok(other) => log::warn!("devbenchd answered the session list with {other:?}"),
                    Err(e) => log::warn!("listing sessions: {e:#}"),
                }
                d.load(cx);
                cx.notify();
                d.terminals.values().filter_map(|v| v.upgrade()).collect::<Vec<_>>()
            })?;
            // The terminals talk to the daemon entity, so they hear from it outside its update.
            for view in open {
                view.update(cx, |v, cx| v.reattach(cx));
            }
            // Whatever has arrived goes to GPUI in one update, not one per frame.
            while let Some(first) = incoming.recv().await {
                let mut batch = vec![first];
                while batch.len() < 512
                    && let Ok(next) = incoming.try_recv()
                {
                    batch.push(next);
                }
                let deliveries = this.update(cx, |d, cx| {
                    batch.into_iter().filter_map(|message| d.handle(message, cx)).collect::<Vec<_>>()
                })?;
                for delivery in deliveries {
                    match delivery {
                        Delivery::Frame(view, bytes) => view.update(cx, |v, cx| v.frame(&bytes, cx)),
                        Delivery::Lost(views) => {
                            for view in views {
                                view.update(cx, |v, cx| v.lost(cx));
                            }
                        }
                    }
                }
            }
            Ok(())
        })
        .detach();
    }

    /// Takes in what the daemon sent. What is for a terminal comes back, to be handed over once
    /// this entity's update is done.
    fn handle(&mut self, message: Incoming, cx: &mut Context<Self>) -> Option<Delivery> {
        match message {
            Incoming::Event(Event::Created(info)) => {
                self.sessions.retain(|s| s.id != info.id);
                self.sessions.push(info);
                cx.notify();
            }
            Incoming::Event(Event::Updated(info)) => {
                match self.sessions.iter_mut().find(|s| s.id == info.id) {
                    Some(s) => *s = info,
                    None => self.sessions.push(info),
                }
                cx.notify();
            }
            Incoming::Event(Event::Removed { session }) => {
                self.sessions.retain(|s| s.id != session);
                self.vcs.remove(&session);
                cx.notify();
            }
            Incoming::Event(Event::RepoAdded(info)) => {
                upsert(&mut self.repos, info, |r| r.id);
                cx.notify();
            }
            Incoming::Event(Event::RepoRemoved { repo }) => {
                self.repos.retain(|r| r.id != repo);
                self.lanes.retain(|l| l.repo != repo);
                cx.notify();
            }
            Incoming::Event(Event::LaneCreated(info) | Event::LaneUpdated(info)) => {
                upsert(&mut self.lanes, info, |l| l.id);
                cx.notify();
            }
            Incoming::Event(Event::LaneRemoved { lane }) => {
                self.lanes.retain(|l| l.id != lane);
                cx.notify();
            }
            Incoming::Event(Event::VcsUpdated(state)) => {
                let session = state.session;
                self.vcs.insert(session, *state);
                cx.emit(DaemonEvent::VcsUpdated(session));
                cx.notify();
            }
            Incoming::Event(Event::IssueUpdated(info)) => cx.emit(DaemonEvent::IssueUpdated(Box::new(info))),
            Incoming::Event(Event::PrUpdated(info)) => cx.emit(DaemonEvent::PrUpdated(info)),
            Incoming::Event(Event::PrClosed { pr }) => cx.emit(DaemonEvent::PrClosed(pr)),
            Incoming::Event(Event::PrWoke { session, pr, reason }) => {
                cx.emit(DaemonEvent::PrWoke { session, pr, reason })
            }
            Incoming::Event(Event::ProviderLog { provider, line }) => {
                cx.emit(DaemonEvent::ProviderLog { provider, line })
            }
            Incoming::Event(Event::ProviderUpdated(info)) => cx.emit(DaemonEvent::ProviderUpdated(info)),
            Incoming::Event(Event::LimitsUpdated(info)) => {
                upsert(&mut self.limits, *info, |l| l.provider);
                cx.notify();
            }
            // devbenchd adds events over time; a new one must not break this app's build.
            #[allow(unreachable_patterns)]
            Incoming::Event(_) => {}
            Incoming::Frame { session, bytes } => {
                return self.terminals.get(&session).and_then(|v| v.upgrade()).map(|v| Delivery::Frame(v, bytes));
            }
            Incoming::Closed => {
                self.conn = None;
                self.state = State::Failed("devbenchd stopped".into());
                cx.notify();
                return Some(Delivery::Lost(self.terminals.values().filter_map(|v| v.upgrade()).collect()));
            }
        }
        None
    }

    /// Repositories, lanes and the running sessions' git folders, after (re)connecting.
    /// Asks for the plans' limits again (Codex is asked anew at most once a minute).
    pub fn load_limits(&self, cx: &mut Context<Self>) {
        let task = self.request(Request::UsageLimits, cx);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |d, cx| match result {
                Ok(Response::Limits(limits)) => {
                    d.limits = limits;
                    cx.notify();
                }
                Ok(other) => log::warn!("devbenchd answered the limits with {other:?}"),
                Err(e) => log::warn!("asking for the limits: {e:#}"),
            })
            .ok();
        })
        .detach();
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.load_limits(cx);
        let repos = self.request(Request::RepoList, cx);
        let lanes = self.request(Request::LaneList, cx);
        let folders: Vec<_> = self
            .sessions
            .iter()
            .filter(|s| s.status.is_live())
            .map(|s| self.request(Request::VcsState { session: s.id }, cx))
            .collect();
        cx.spawn(async move |this, cx| {
            let (repos, lanes) = (repos.await, lanes.await);
            let mut states = Vec::new();
            for folder in folders {
                if let Ok(Response::Vcs(Some(state))) = folder.await {
                    states.push(*state);
                }
            }
            this.update(cx, |d, cx| {
                match repos {
                    Ok(Response::Repos(repos)) => d.repos = repos,
                    Ok(other) => log::warn!("devbenchd answered the repository list with {other:?}"),
                    Err(e) => log::warn!("listing repositories: {e:#}"),
                }
                match lanes {
                    Ok(Response::Lanes(lanes)) => d.lanes = lanes.into_iter().map(|l| l.lane).collect(),
                    Ok(other) => log::warn!("devbenchd answered the lane list with {other:?}"),
                    Err(e) => log::warn!("listing lanes: {e:#}"),
                }
                for state in states {
                    d.vcs.insert(state.session, state);
                }
                cx.notify();
            })
        })
        .detach();
    }

    pub fn register(&mut self, session: SessionId, view: WeakEntity<TerminalView>) {
        self.terminals.insert(session, view);
    }

    pub fn unregister(&mut self, session: SessionId) {
        self.terminals.remove(&session);
    }

    pub fn request(&self, request: Request, cx: &App) -> Task<Result<Response>> {
        let Some(conn) = self.conn.clone() else {
            return Task::ready(Err(anyhow!("not connected to devbenchd")));
        };
        let answer = self.runtime.spawn(async move { conn.request(request).await });
        cx.background_spawn(async move { answer.await.map_err(|e| anyhow!(e))? })
    }

    /// Keyboard input for a session; dropped while not connected.
    pub fn input(&self, session: SessionId, bytes: &[u8]) {
        if let Some(conn) = &self.conn
            && let Err(e) = conn.input(session, bytes)
        {
            log::warn!("input for session {session}: {e:#}");
        }
    }

    pub fn session(&self, id: SessionId) -> Option<&SessionInfo> {
        self.sessions.iter().find(|s| s.id == id)
    }
}

/// The state after connecting failed: a devbenchd of another protocol version is told apart,
/// because starting one more cannot fix that.
fn failed(e: &anyhow::Error) -> State {
    match e.downcast_ref::<devbench_client::ProtocolMismatch>() {
        Some(m) if m.daemon_is_older() => State::Outdated {
            message: "The running devbenchd is older than this app and does not understand it. Restart it to use this version; sessions running in it end, Claude sessions can be resumed.".into(),
            daemon_is_older: true,
        },
        Some(_) => State::Outdated {
            message: "The running devbenchd is newer than this app. Update the app.".into(),
            daemon_is_older: false,
        },
        None => State::Failed(format!("{e:#}")),
    }
}

/// Replaces the item with the same key, or adds it.
fn upsert<T, K: PartialEq>(items: &mut Vec<T>, item: T, key: impl Fn(&T) -> K) {
    let k = key(&item);
    match items.iter_mut().find(|i| key(i) == k) {
        Some(existing) => *existing = item,
        None => items.push(item),
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: gpui_kit's `test` attribute would stand in for the standard one.
    use super::{State, failed};
    use anyhow::anyhow;
    use devbench_client::ProtocolMismatch;
    use devbench_proto::PROTOCOL_VERSION;

    fn mismatch(daemon: u32) -> anyhow::Error {
        anyhow::Error::new(ProtocolMismatch { daemon, message: "another protocol".into() })
    }

    #[test]
    fn an_older_daemon_is_offered_a_restart_and_a_newer_one_is_not() {
        assert!(matches!(failed(&mismatch(PROTOCOL_VERSION - 1)), State::Outdated { daemon_is_older: true, .. }));
        assert!(matches!(failed(&mismatch(PROTOCOL_VERSION + 1)), State::Outdated { daemon_is_older: false, .. }));
        assert!(matches!(failed(&anyhow!("devbenchd is not running")), State::Failed(_)));
    }
}
