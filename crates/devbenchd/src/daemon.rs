//! The daemon's state: the sessions it knows, the ones running, and the events every client
//! hears about them.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Result, anyhow, bail};
use devbench_proto::{CreateSession, Event, NewSessionKind, SessionId, SessionInfo, SessionKind, Status};
use tokio::sync::broadcast;

use crate::session::{Live, Spawn};
use crate::store::{Store, ended_status};

pub struct Daemon {
    store: Store,
    live: Mutex<HashMap<SessionId, Arc<Live>>>,
    /// The current info of every known session; the store holds the same.
    infos: Mutex<HashMap<SessionId, SessionInfo>>,
    events: broadcast::Sender<Event>,
    pub scrollback: usize,
}

impl Daemon {
    pub fn open(store: Store, scrollback: usize) -> Result<Arc<Daemon>> {
        store.mark_ended()?;
        let infos = store.all()?.into_iter().map(|i| (i.id, i)).collect();
        let (events, _) = broadcast::channel(256);
        Ok(Arc::new(Daemon { store, live: Mutex::default(), infos: Mutex::new(infos), events, scrollback }))
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    pub fn list(&self) -> Vec<SessionInfo> {
        let mut all: Vec<_> = self.infos.lock().unwrap().values().cloned().collect();
        all.sort_by_key(|i| i.id);
        all
    }

    pub fn info(&self, id: SessionId) -> Result<SessionInfo> {
        self.infos.lock().unwrap().get(&id).cloned().ok_or_else(|| anyhow!("There is no session {id}."))
    }

    pub fn live(&self, id: SessionId) -> Result<Arc<Live>> {
        if let Some(l) = self.live.lock().unwrap().get(&id) {
            return Ok(l.clone());
        }
        let info = self.info(id)?;
        bail!("Session {id} ({}) is not running.", info.title)
    }

    pub fn create(self: &Arc<Self>, req: CreateSession) -> Result<SessionInfo> {
        req.validate().map_err(|e| anyhow!(e))?;
        if !std::path::Path::new(&req.cwd).is_dir() {
            bail!("The folder {} does not exist.", req.cwd);
        }
        let (kind, argv) = match &req.kind {
            NewSessionKind::Shell { argv } => {
                let argv = if argv.is_empty() { default_shell() } else { argv.clone() };
                (SessionKind::Shell { argv: argv.clone() }, argv)
            }
            NewSessionKind::Claude { .. } => bail!("Claude sessions are not supported by this devbenchd yet."),
        };
        let id = self.store.new_id()?;
        let title = req.title.clone().filter(|t| !t.trim().is_empty()).unwrap_or_else(|| default_title(&argv));
        let info = SessionInfo {
            id,
            title,
            cwd: req.cwd.clone(),
            kind,
            runner: req.runner,
            status: Status::Starting,
            cols: req.cols,
            rows: req.rows,
            created: now(),
        };
        self.store.save(&info)?;
        self.infos.lock().unwrap().insert(id, info.clone());
        let _ = self.events.send(Event::Created(info.clone()));

        let env = vec![
            ("TERM".into(), "xterm-256color".into()),
            ("COLORTERM".into(), "truecolor".into()),
            ("DEVBENCH_SESSION".into(), id.to_string()),
        ];
        let spawn = Spawn { argv, cwd: req.cwd, env, cols: req.cols, rows: req.rows, scrollback: self.scrollback };
        let me = self.clone();
        // Held until the session is in the map and marked running: a program that ends at once
        // calls `ended`, which waits for this lock and so always comes after.
        let mut live = self.live.lock().unwrap();
        match Live::start(spawn, move |code| me.ended(id, code)) {
            Ok(l) => {
                live.insert(id, l);
                log::info!("session {id} started");
                self.set_status(id, Status::Running)
            }
            Err(e) => {
                drop(live);
                let _ = self.set_status(id, Status::Exited { code: None });
                Err(e)
            }
        }
    }

    pub fn resize(&self, id: SessionId, cols: u16, rows: u16) -> Result<()> {
        if cols == 0 || rows == 0 {
            bail!("A terminal needs at least one column and one row.");
        }
        self.live(id)?.resize(cols, rows)?;
        self.update(id, |i| {
            i.cols = cols;
            i.rows = rows;
        })?;
        Ok(())
    }

    pub fn kill(&self, id: SessionId) -> Result<()> {
        self.live(id)?.kill()
    }

    pub fn remove(&self, id: SessionId) -> Result<()> {
        if self.live.lock().unwrap().contains_key(&id) {
            bail!("Session {id} is still running: end it first.");
        }
        self.info(id)?;
        self.store.remove(id)?;
        self.infos.lock().unwrap().remove(&id);
        let _ = self.events.send(Event::Removed { session: id });
        Ok(())
    }

    /// Ends every running session, for a clean shutdown. Their programs stop with the daemon.
    pub fn shutdown(&self) {
        let live: Vec<_> = self.live.lock().unwrap().drain().collect();
        for (id, l) in live {
            let _ = l.kill();
            if let Ok(info) = self.info(id) {
                let _ = self.set_status(id, ended_status(&info.kind));
            }
        }
    }

    pub fn set_status(&self, id: SessionId, status: Status) -> Result<SessionInfo> {
        self.update(id, |i| i.status = status)
    }

    fn update(&self, id: SessionId, change: impl FnOnce(&mut SessionInfo)) -> Result<SessionInfo> {
        let info = {
            let mut infos = self.infos.lock().unwrap();
            let info = infos.get_mut(&id).ok_or_else(|| anyhow!("There is no session {id}."))?;
            change(info);
            info.clone()
        };
        self.store.save(&info)?;
        let _ = self.events.send(Event::Updated(info.clone()));
        Ok(info)
    }

    fn ended(&self, id: SessionId, code: Option<i32>) {
        self.live.lock().unwrap().remove(&id);
        log::info!("session {id} ended with {code:?}");
        // A shutdown sets the status itself; a session removed meanwhile has none to set.
        if self.info(id).is_ok_and(|i| i.status.is_live()) {
            let _ = self.set_status(id, Status::Exited { code });
        }
    }
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// The user's shell: PowerShell 7 if installed, else Windows PowerShell; `$SHELL` elsewhere.
fn default_shell() -> Vec<String> {
    if cfg!(windows) {
        let pwsh = std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).any(|d| d.join("pwsh.exe").is_file()))
            .unwrap_or(false);
        vec![if pwsh { "pwsh.exe" } else { "powershell.exe" }.into(), "-NoLogo".into()]
    } else {
        vec![std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".into())]
    }
}

fn default_title(argv: &[String]) -> String {
    let program = argv.first().map(String::as_str).unwrap_or("shell");
    let name = std::path::Path::new(program).file_stem().and_then(|s| s.to_str()).unwrap_or(program);
    name.to_string()
}
