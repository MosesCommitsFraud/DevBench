//! Sessions in devbenchd, for the window: one connection to the daemon (started when it does not
//! run yet), its events passed on as `devbench://sessions`, and each open terminal's frames sent
//! to that terminal's channel.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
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
        let endpoint = devbench_proto::endpoint::default();
        let name = format!("devbench {}", env!("CARGO_PKG_VERSION"));
        let (conn, incoming) = match Connection::connect(&endpoint, &name).await {
            Ok(c) => c,
            Err(first) => {
                start_daemon().with_context(|| format!("{first:#}"))?;
                let mut last = first;
                let mut made = None;
                for _ in 0..50 {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    match Connection::connect(&endpoint, &name).await {
                        Ok(c) => {
                            made = Some(c);
                            break;
                        }
                        Err(e) => last = e,
                    }
                }
                made.ok_or_else(|| anyhow!("devbenchd did not start: {last:#}"))?
            }
        };
        tokio::spawn(pump(app.clone(), incoming, self.terminals.clone()));
        *slot = Some(conn.clone());
        follow_autostart();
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

/// devbenchd as shipped: next to the app's own program (in the installation and in a build
/// folder).
fn shipped_daemon() -> Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let name = if cfg!(windows) { "devbenchd.exe" } else { "devbenchd" };
    let path = exe.parent().context("the app's folder")?.join(name);
    if !path.is_file() {
        bail!("devbenchd is missing: expected it at {}", path.display());
    }
    Ok(path)
}

/// The copy devbenchd runs from, one per version, in its own data folder. A running daemon then
/// never holds the installed file, so an update of the app can replace it while sessions go on.
fn daemon_program() -> Result<PathBuf> {
    let shipped = shipped_daemon()?;
    let dir = dirs::data_local_dir().context("this system has no local data folder")?.join("devbenchd").join("bin");
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let ext = if cfg!(windows) { ".exe" } else { "" };
    let copy = dir.join(format!("devbenchd-{}{ext}", env!("CARGO_PKG_VERSION")));
    let modified = |p: &PathBuf| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    if !copy.is_file() {
        std::fs::copy(&shipped, &copy).with_context(|| format!("copying devbenchd to {}", copy.display()))?;
    } else if modified(&shipped) > modified(&copy) {
        // A rebuilt program of the same version (development) replaces the copy, unless that copy
        // is running: Windows does not let a running program be overwritten. Then the running copy
        // stays in use, and the rebuilt one takes over once devbenchd was stopped.
        if let Err(e) = std::fs::copy(&shipped, &copy) {
            eprintln!("keeping {}, which is in use: {e}", copy.display());
        }
    }
    Ok(copy)
}

/// Whether devbenchd starts at login.
pub fn autostart_enabled() -> bool {
    devbench_client::autostart::installed().is_some()
}

/// Starts devbenchd at login from this version's copy, or stops doing so.
pub fn set_autostart(on: bool) -> Result<()> {
    if on { devbench_client::autostart::install(&daemon_program()?) } else { devbench_client::autostart::uninstall() }
}

/// After an update the login entry still names the old version's copy; point it at this one.
fn follow_autostart() {
    let Some(registered) = devbench_client::autostart::installed() else { return };
    match daemon_program() {
        Ok(current) if current != registered => {
            if let Err(e) = devbench_client::autostart::install(&current) {
                eprintln!("updating devbenchd's login entry: {e:#}");
            }
        }
        _ => {}
    }
}

/// Starts devbenchd so that it keeps running after the window closes, without a console window.
fn start_daemon() -> Result<()> {
    let program = daemon_program()?;
    let mut cmd = std::process::Command::new(&program);
    cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // A session of its own, so closing the app's terminal does not take it along.
        cmd.process_group(0);
    }
    cmd.spawn().with_context(|| format!("starting {}", program.display()))?;
    Ok(())
}
