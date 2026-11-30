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
use devbench_proto::{Event, Request, Response, SessionId, SessionInfo};
use gpui_kit::*;

use crate::terminal::TerminalView;

/// Something for the open terminals.
enum Delivery {
    Frame(Entity<TerminalView>, Vec<u8>),
    Lost(Vec<Entity<TerminalView>>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Connecting,
    Connected { server: String },
    Failed(String),
}

pub struct Daemon {
    runtime: tokio::runtime::Handle,
    conn: Option<Arc<Connection>>,
    pub state: State,
    pub sessions: Vec<SessionInfo>,
    terminals: HashMap<SessionId, WeakEntity<TerminalView>>,
}

impl Daemon {
    pub fn new(runtime: tokio::runtime::Handle, cx: &mut Context<Self>) -> Self {
        let mut daemon =
            Daemon { runtime, conn: None, state: State::Connecting, sessions: Vec::new(), terminals: HashMap::new() };
        daemon.connect(cx);
        daemon
    }

    pub fn connect(&mut self, cx: &mut Context<Self>) {
        self.state = State::Connecting;
        cx.notify();
        let runtime = self.runtime.clone();
        cx.spawn(async move |this, cx| {
            let name = format!("devbench-app {}", env!("CARGO_PKG_VERSION"));
            let made = runtime.spawn(async move { devbench_client::daemon::connect_or_start(&name).await }).await;
            let (conn, mut incoming) = match made.map_err(|e| anyhow!(e)).and_then(|r| r) {
                Ok(c) => c,
                Err(e) => {
                    return this.update(cx, |d, cx| {
                        d.state = State::Failed(format!("{e:#}"));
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
                cx.notify();
            }
            // Repositories, lanes, issues, changes and pull requests: not shown in the app yet.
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
