//! Sessions in devbenchd, for the window: one connection to the daemon (started when it does not
//! run yet), its events passed on as `devbench://sessions`, and each open terminal's frames sent
//! to that terminal's channel.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use anyhow::{Result, bail};
use devbench_client::{Connection, Incoming};
use devbench_proto::{CreateSession, Request, Response, SessionId, SessionInfo};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Emitter};

pub struct Sessions {
    conn: tokio::sync::Mutex<Option<Arc<Connection>>>,
    terminals: Arc<Mutex<HashMap<SessionId, Channel<InvokeResponseBody>>>>,
}

impl Default for Sessions {
    fn default() -> Self {
        Sessions { conn: tokio::sync::Mutex::new(None), terminals: Arc::default() }
    }
}

impl Sessions {
    /// The connection, made (and the daemon started) when there is none.
    pub async fn conn(&self, app: &AppHandle) -> Result<Arc<Connection>> {
        let mut slot = self.conn.lock().await;
        if let Some(c) = slot.as_ref().filter(|c| !c.is_closed()) {
            return Ok(c.clone());
        }
        let name = format!("devbench {}", env!("CARGO_PKG_VERSION"));
        let (conn, incoming) = devbench_client::daemon::connect_or_start(&name).await?;
        tokio::spawn(pump(app.clone(), incoming, self.terminals.clone()));
        *slot = Some(conn.clone());
        Ok(conn)
    }

    pub async fn request(&self, app: &AppHandle, request: Request) -> Result<Response> {
        self.conn(app).await?.request(request).await
    }

    pub async fn list(&self, app: &AppHandle) -> Result<Vec<SessionInfo>> {
        match self.request(app, Request::List).await? {
            Response::Sessions(list) => Ok(list),
            other => bail!("devbenchd answered {other:?}"),
        }
    }

    pub async fn session(&self, app: &AppHandle, request: Request) -> Result<SessionInfo> {
        match self.request(app, request).await? {
            Response::Session(info) => Ok(info),
            other => bail!("devbenchd answered {other:?}"),
        }
    }

    pub async fn create(&self, app: &AppHandle, req: CreateSession) -> Result<SessionInfo> {
        self.session(app, Request::Create(req)).await
    }

    /// Sends the session's screen and then its output to `channel`, as raw protocol frames.
    pub async fn attach(
        &self,
        app: &AppHandle,
        id: SessionId,
        cols: u16,
        rows: u16,
        channel: Channel<InvokeResponseBody>,
    ) -> Result<SessionInfo> {
        let conn = self.conn(app).await?;
        self.terminals.lock().unwrap().insert(id, channel);
        conn.request(Request::Resize { session: id, cols, rows }).await?;
        match conn.request(Request::Attach { session: id }).await {
            Ok(Response::Session(info)) => Ok(info),
            Ok(other) => bail!("devbenchd answered {other:?}"),
            Err(e) => {
                self.terminals.lock().unwrap().remove(&id);
                Err(e)
            }
        }
    }

    pub async fn detach(&self, app: &AppHandle, id: SessionId) -> Result<()> {
        self.terminals.lock().unwrap().remove(&id);
        self.request(app, Request::Detach { session: id }).await?;
        Ok(())
    }

    pub async fn input(&self, app: &AppHandle, id: SessionId, data: &[u8]) -> Result<()> {
        self.conn(app).await?.input(id, data)
    }
}

/// Passes what the daemon sends on to the window.
async fn pump(
    app: AppHandle,
    mut incoming: tokio::sync::mpsc::UnboundedReceiver<Incoming>,
    terminals: Arc<Mutex<HashMap<SessionId, Channel<InvokeResponseBody>>>>,
) {
    while let Some(msg) = incoming.recv().await {
        match msg {
            Incoming::Event(e) => {
                let _ = app.emit("devbench://sessions", e);
            }
            Incoming::Frame { session, bytes } => {
                let channel = terminals.lock().unwrap().get(&session).cloned();
                if let Some(c) = channel {
                    let _ = c.send(InvokeResponseBody::Raw(bytes));
                }
            }
            Incoming::Closed => {
                terminals.lock().unwrap().clear();
                let _ = app.emit("devbench://daemon", "closed");
                break;
            }
        }
    }
}

/// Whether devbenchd starts at login.
pub fn autostart_enabled() -> bool {
    devbench_client::daemon::autostart_enabled()
}

/// Starts devbenchd at login from this version's copy, or stops doing so.
pub fn set_autostart(on: bool) -> Result<()> {
    devbench_client::daemon::set_autostart(on)
}
