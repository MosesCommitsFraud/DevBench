//! The desktop host: a Node process (the server executable's `__desktop-host` command) that runs
//! the desktop services written in Node (`packages/desktop-core`), such as SSH environments, network access,
//! the WSL backend and the `devbench` command. The shell talks to it over its stdin and stdout with
//! newline-delimited JSON (see `DesktopHostProtocol.ts`), so nothing listens on a port and only
//! this process can reach it.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_opener::OpenerExt;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, oneshot, Notify};

use crate::backend::{Backend, ServerExposure};
use crate::commands::is_external_url;
use crate::storage::Storage;

pub const SSH_PASSWORD_PROMPT_EVENT: &str = "devbench://ssh-password-prompt";
pub const SSH_PASSWORD_PROMPT_SETTLED_EVENT: &str = "devbench://ssh-password-prompt-settled";
pub const LOCAL_ENVIRONMENTS_EVENT: &str = "devbench://local-environments";

/// What the app's page may ask the host for; `shell.*` methods stay with the shell.
pub const PAGE_METHODS: &[&str] = &[
    "ssh.discoverHosts",
    "ssh.resolveHost",
    "ssh.ensureEnvironment",
    "ssh.releaseTunnelClaim",
    "ssh.disconnectEnvironment",
    "ssh.fetchEnvironmentDescriptor",
    "ssh.bootstrapBearerSession",
    "ssh.fetchSessionState",
    "ssh.resolvePasswordPrompt",
    "wsl.getState",
    "wsl.setBackendEnabled",
    "wsl.setDistro",
    "wsl.setOnly",
    "wsl.pickFolderDefaultPath",
    "wsl.toLinuxPath",
    "localEnvironments.list",
    "localEnvironments.toBackendPath",
    "localEnvironments.hostEnvironmentId",
    "exposure.getState",
    "exposure.setMode",
    "exposure.setTailscaleServeEnabled",
    "exposure.getAdvertisedEndpoints",
    "localEnvironment.setEnabled",
    "providerAuth.receive",
    "providerAuth.cancel",
    "cliCommand.getState",
    "cliCommand.install",
    "cliCommand.uninstall",
    "cliCommand.addToPath",
    "editors.probeRemote",
];

/// More crashes than this inside the window leave the host stopped.
const MAX_RESTARTS: usize = 3;
const RESTART_WINDOW: Duration = Duration::from_secs(120);
const STOP_GRACE: Duration = Duration::from_secs(3);
const STOPPED: &str = "The DevBench desktop helper is not running.";

pub struct HostLaunch {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    pub remove_env: Vec<String>,
    /// None inherits the app's stderr (development).
    pub log_file: Option<PathBuf>,
}

type Reply = oneshot::Sender<Result<Value, String>>;

pub struct Host {
    launch: HostLaunch,
    port: u16,
    outbox: mpsc::UnboundedSender<String>,
    inbox: Mutex<Option<mpsc::UnboundedReceiver<String>>>,
    pending: Mutex<HashMap<u64, Reply>>,
    next_id: AtomicU64,
    gone: AtomicBool,
    stopping: AtomicBool,
    stop_requested: Notify,
    stopped: Notify,
    #[cfg(windows)]
    job: crate::job::Job,
}

impl Host {
    pub fn new(launch: HostLaunch, port: u16) -> Arc<Self> {
        let (outbox, inbox) = mpsc::unbounded_channel();
        Arc::new(Self {
            launch,
            port,
            outbox,
            inbox: Mutex::new(Some(inbox)),
            pending: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
            gone: AtomicBool::new(false),
            stopping: AtomicBool::new(false),
            stop_requested: Notify::new(),
            stopped: Notify::new(),
            #[cfg(windows)]
            job: crate::job::Job::new(),
        })
    }

    /// Calls a host method; fails once the host has stopped for good.
    pub async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        if self.gone.load(Ordering::SeqCst) {
            return Err(STOPPED.to_string());
        }
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (reply, answer) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, reply);
        let line = json!({ "type": "request", "id": id, "method": method, "params": params });
        if self.outbox.send(format!("{line}\n")).is_err() {
            self.pending.lock().unwrap().remove(&id);
            return Err(STOPPED.to_string());
        }
        answer.await.unwrap_or_else(|_| Err(STOPPED.to_string()))
    }

    /// Tells the host something without waiting for it.
    pub fn notify(self: &Arc<Self>, method: &'static str) {
        let host = self.clone();
        tauri::async_runtime::spawn(async move {
            let _ = host.call(method, Value::Null).await;
        });
    }

    fn fail_pending(&self, reason: &str) {
        let pending: Vec<Reply> = self
            .pending
            .lock()
            .unwrap()
            .drain()
            .map(|(_, r)| r)
            .collect();
        for reply in pending {
            let _ = reply.send(Err(reason.to_string()));
        }
    }

    /// Runs the host, restarting it a bounded number of times, until the app stops it.
    pub async fn supervise(self: Arc<Self>, app: AppHandle) {
        let Some(mut inbox) = self.inbox.lock().unwrap().take() else {
            return;
        };
        let mut crashes: Vec<Instant> = Vec::new();
        let mut first = true;
        while !self.stopping.load(Ordering::SeqCst) {
            let mut child = match self.spawn() {
                Ok(child) => child,
                Err(error) => {
                    eprintln!("[desktop] {error}");
                    break;
                }
            };
            let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
                let _ = child.start_kill();
                break;
            };
            // A restarted host starts without the server's port; the first one gets it from setup.
            if !first {
                let host = self.clone();
                // In WSL-only mode the host also runs the primary, which went with it.
                let wsl_primary = app
                    .try_state::<crate::startup::WslPrimaryMode>()
                    .is_some_and(|mode| mode.0.load(Ordering::SeqCst));
                tauri::async_runtime::spawn(async move {
                    let start = json!({ "port": host.port, "wslPrimary": wsl_primary });
                    let _ = host.call("shell.start", start).await;
                });
            }
            first = false;
            let reader = tauri::async_runtime::spawn(read_messages(
                self.clone(),
                app.clone(),
                BufReader::new(stdout),
            ));

            let stopped = loop {
                tokio::select! {
                    line = inbox.recv() => match line {
                        Some(line) => {
                            if stdin.write_all(line.as_bytes()).await.is_err() {
                                // Gone; `wait` reports how.
                                let _ = child.wait().await;
                                break false;
                            }
                        }
                        None => break true,
                    },
                    status = child.wait() => {
                        if let Ok(status) = status {
                            eprintln!("[desktop] The desktop helper exited ({status}).");
                        }
                        break false;
                    }
                    () = self.stop_requested.notified() => break true,
                }
            };
            if stopped {
                // Closing stdin lets the host close its SSH tunnels before it exits.
                drop(stdin);
                if tokio::time::timeout(STOP_GRACE, child.wait())
                    .await
                    .is_err()
                {
                    let _ = child.start_kill();
                }
            }
            reader.abort();
            self.fail_pending("The DevBench desktop helper stopped.");
            if stopped || self.stopping.load(Ordering::SeqCst) {
                break;
            }
            // Their callers were just told the host stopped; the next host must not run them.
            while inbox.try_recv().is_ok() {}
            let now = Instant::now();
            crashes.retain(|at| now.duration_since(*at) < RESTART_WINDOW);
            crashes.push(now);
            if crashes.len() > MAX_RESTARTS {
                eprintln!("[desktop] The desktop helper keeps crashing; leaving it stopped.");
                break;
            }
            tokio::time::sleep(Duration::from_millis(500 * (1 << crashes.len().min(4)))).await;
        }
        self.gone.store(true, Ordering::SeqCst);
        self.fail_pending(STOPPED);
        self.stopped.notify_waiters();
    }

    pub async fn stop(&self) {
        if self.gone.load(Ordering::SeqCst) {
            return;
        }
        self.stopping.store(true, Ordering::SeqCst);
        let stopped = self.stopped.notified();
        self.stop_requested.notify_one();
        let _ = tokio::time::timeout(STOP_GRACE + Duration::from_secs(1), stopped).await;
        #[cfg(windows)]
        self.job.terminate();
    }

    fn spawn(&self) -> Result<Child, String> {
        let launch = &self.launch;
        let mut command = Command::new(&launch.program);
        command
            .args(&launch.args)
            .current_dir(&launch.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true);
        for name in &launch.remove_env {
            command.env_remove(name);
        }
        for (name, value) in &launch.env {
            command.env(name, value);
        }
        match &launch.log_file {
            Some(path) => {
                let log = crate::backend::open_log(path).map_err(|error| {
                    format!(
                        "Could not open the desktop helper log {}: {error}",
                        path.display()
                    )
                })?;
                command.stderr(Stdio::from(log));
            }
            None => {
                command.stderr(Stdio::inherit());
            }
        }
        #[cfg(windows)]
        command.creation_flags(0x0800_0000);
        let child = command.spawn().map_err(|error| {
            format!(
                "Could not start the desktop helper ({}): {error}",
                launch.program.display()
            )
        })?;
        #[cfg(windows)]
        if let Some(handle) = child.raw_handle() {
            self.job.assign(handle);
        }
        Ok(child)
    }

    fn reply(&self, id: &Value, result: Result<Value, String>) {
        let message = match result {
            Ok(result) => json!({ "type": "response", "id": id, "result": result }),
            Err(message) => {
                json!({ "type": "response", "id": id, "error": { "message": message } })
            }
        };
        let _ = self.outbox.send(format!("{message}\n"));
    }
}

async fn read_messages(
    host: Arc<Host>,
    app: AppHandle,
    mut stdout: BufReader<tokio::process::ChildStdout>,
) {
    let mut line = String::new();
    loop {
        line.clear();
        match stdout.read_line(&mut line).await {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            eprintln!("[desktop] The desktop helper sent a malformed message.");
            continue;
        };
        match message.get("type").and_then(Value::as_str) {
            Some("response") => {
                let Some(id) = message.get("id").and_then(Value::as_u64) else {
                    continue;
                };
                let Some(reply) = host.pending.lock().unwrap().remove(&id) else {
                    continue;
                };
                let result = match message.get("error") {
                    Some(error) => Err(error
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("The desktop helper failed.")
                        .to_string()),
                    None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
                };
                let _ = reply.send(result);
            }
            Some("event") => {
                let payload = message.get("payload").cloned().unwrap_or(Value::Null);
                // The shell's own: it opens the page once the WSL primary is ready.
                if message.get("event").and_then(Value::as_str) == Some("wslPrimary.changed") {
                    if let Some(startup) = app.try_state::<Arc<crate::startup::Startup>>() {
                        startup.wsl_primary_changed(&app, &payload);
                    }
                    continue;
                }
                let event = match message.get("event").and_then(Value::as_str) {
                    Some("ssh.passwordPrompt") => SSH_PASSWORD_PROMPT_EVENT,
                    Some("ssh.passwordPromptSettled") => SSH_PASSWORD_PROMPT_SETTLED_EVENT,
                    Some("localEnvironments.changed") => LOCAL_ENVIRONMENTS_EVENT,
                    _ => continue,
                };
                let _ = app.emit_to(crate::MAIN_WINDOW, event, payload);
            }
            Some("request") => {
                let id = message.get("id").cloned().unwrap_or(Value::Null);
                let method = message
                    .get("method")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                let params = message.get("params").cloned().unwrap_or(Value::Null);
                let host = host.clone();
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    let result = answer_host(&app, &method, params).await;
                    host.reply(&id, result);
                });
            }
            _ => {}
        }
    }
}

/// What the host asks of the shell.
async fn answer_host(app: &AppHandle, method: &str, params: Value) -> Result<Value, String> {
    match method {
        "openExternal" => {
            let url = params
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or_default();
            Ok(Value::Bool(
                is_external_url(url) && app.opener().open_url(url, None::<&str>).is_ok(),
            ))
        }
        "revealWindow" => {
            if let Some(window) = app.get_webview_window(crate::MAIN_WINDOW) {
                crate::reveal(&window);
            }
            Ok(Value::Null)
        }
        "restartServer" => {
            let exposure: ServerExposure =
                serde_json::from_value(params).map_err(|error| error.to_string())?;
            let backend = app.state::<Arc<Backend>>();
            backend.restart_with(exposure);
            Ok(Value::Null)
        }
        "relaunch" => {
            // The page's local environment is fixed for its lifetime, so the app relaunches.
            app.request_restart();
            Ok(Value::Null)
        }
        "writeConnectionCatalog" => {
            let catalog = params
                .get("catalog")
                .and_then(Value::as_str)
                .ok_or("No catalog.")?;
            let storage = app.state::<Storage>();
            Ok(Value::Bool(
                storage.write_connection_catalog(catalog).is_ok(),
            ))
        }
        _ => Err(format!("Unknown shell method {method}.")),
    }
}

#[cfg(test)]
mod tests {
    use super::PAGE_METHODS;

    #[test]
    fn the_page_cannot_reach_shell_methods() {
        assert!(PAGE_METHODS
            .iter()
            .all(|method| !method.starts_with("shell.")));
        assert!(!PAGE_METHODS.contains(&"connectionCatalog.saveWithClaim"));
    }
}
