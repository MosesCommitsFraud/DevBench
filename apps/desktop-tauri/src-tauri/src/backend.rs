//! Starts the DevBench server as a child process, proves it is the one this launch
//! started, restarts it when it crashes, and stops it with the app.

use std::io::Write;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};
use tokio::sync::{watch, Notify};

use crate::home::{self, HomeOwner};
use crate::host_channel::HostChannel;

/// Matches `DESKTOP_READINESS_PROOF_PATH` in `@devbench/shared/desktopReadinessProof`.
const READINESS_PATH: &str = "/.well-known/devbench/desktop-readiness";
const DEFAULT_PORT: u16 = 3773;
/// After this many starts in a row without readiness, the failure is shown; restarts go on.
const FAILURES_BEFORE_REPORT: u32 = 3;
const MAX_RESTART_DELAY: Duration = Duration::from_secs(10);
/// How much of the server's latest output a failure shows.
const OUTPUT_TAIL_CHARS: usize = 12_000;
/// Matches `SERVER_EXIT_CODE_STATE_DIR_OWNED` and `SERVER_EXIT_CODE_MANAGED_POLICY` in
/// `@devbench/contracts`.
const EXIT_STATE_DIR_OWNED: i32 = 78;
const EXIT_MANAGED_POLICY: i32 = 77;
/// Each `/oauth/token` attempt can wait on a server that is busy right after it became ready.
const BEARER_RETRY_WINDOW: Duration = Duration::from_secs(60);

/// Variables a parent DevBench process may leak that would override the bootstrap.
const STRIPPED_ENV: &[&str] = &[
    "DEVBENCH_PORT",
    "DEVBENCH_MODE",
    "DEVBENCH_NO_BROWSER",
    "DEVBENCH_HOST",
    "DEVBENCH_DESKTOP_WS_URL",
    "DEVBENCH_DESKTOP_LAN_HOST",
    "DEVBENCH_DESKTOP_HTTPS_ENDPOINTS",
    "DEVBENCH_TAILSCALE_SERVE",
    "DEVBENCH_TAILSCALE_SERVE_PORT",
    "DEVBENCH_LAN",
    "DEVBENCH_BOOTSTRAP_FD",
    "DEVBENCH_SERVICE_LAUNCHER_CONTEXT",
    "DEVBENCH_BOOT_SERVICE_UNIT",
];

/// What the server wrote last before it failed, with why it failed.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupFailure {
    pub reason: String,
    pub output: String,
    /// The organization's managed policy refused it, so a newer release is the only way out.
    pub managed_policy: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum BackendStatus {
    Starting {
        migration: Option<(u32, u32)>,
    },
    Ready {
        generation: u64,
    },
    /// It failed to start several times in a row; the supervisor keeps trying in the background.
    Failing(StartupFailure),
    /// Another server holds the DevBench home; the supervisor waits for `retry`.
    HomeOwned(Option<HomeOwner>),
    Stopped,
}

/** How the server listens, as the desktop host resolves it from the desktop settings. */
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ServerExposure {
    pub bind_host: String,
    pub tailscale_serve_enabled: bool,
    pub tailscale_serve_port: u16,
}

impl Default for ServerExposure {
    fn default() -> Self {
        Self {
            bind_host: "127.0.0.1".to_string(),
            tailscale_serve_enabled: false,
            tailscale_serve_port: 443,
        }
    }
}

pub struct LaunchSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    /// None inherits the app's stdout and stderr (development).
    pub log_file: Option<PathBuf>,
}

struct Launch {
    bootstrap_token: String,
}

pub struct Backend {
    spec: LaunchSpec,
    port: u16,
    home: PathBuf,
    state_dir: PathBuf,
    status: watch::Sender<BackendStatus>,
    launch: Mutex<Option<Launch>>,
    bearer: tokio::sync::Mutex<Option<String>>,
    /// The latest launch's output, which a failure shows.
    output: Arc<Mutex<String>>,
    host_channel: Option<Arc<HostChannel>>,
    stopping: AtomicBool,
    stop_requested: Notify,
    restart_requested: Notify,
    retry_requested: Notify,
    exposure: Mutex<ServerExposure>,
    generation: AtomicU64,
    http: reqwest::Client,
    #[cfg(windows)]
    job: crate::job::Job,
}

#[derive(Deserialize)]
struct StartingBody {
    migration: Option<MigrationBody>,
}

#[derive(Deserialize)]
struct MigrationBody {
    current: u32,
    total: u32,
}

#[derive(Deserialize)]
struct TokenBody {
    access_token: String,
}

impl Backend {
    pub fn new(
        spec: LaunchSpec,
        port: u16,
        home: PathBuf,
        state_dir: PathBuf,
        host_channel: Option<Arc<HostChannel>>,
    ) -> Arc<Self> {
        let (status, _) = watch::channel(BackendStatus::Starting { migration: None });
        Arc::new(Self {
            spec,
            port,
            home,
            state_dir,
            status,
            launch: Mutex::new(None),
            bearer: tokio::sync::Mutex::new(None),
            output: Arc::new(Mutex::new(String::new())),
            host_channel,
            stopping: AtomicBool::new(false),
            stop_requested: Notify::new(),
            restart_requested: Notify::new(),
            retry_requested: Notify::new(),
            exposure: Mutex::new(ServerExposure::default()),
            generation: AtomicU64::new(0),
            http: reqwest::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(10))
                .build()
                .expect("the loopback HTTP client needs no TLS or proxy setup"),
            #[cfg(windows)]
            job: crate::job::Job::new(),
        })
    }

    pub fn http_base_url(&self) -> String {
        format!("http://127.0.0.1:{}/", self.port)
    }

    pub fn ws_base_url(&self) -> String {
        format!("ws://127.0.0.1:{}/", self.port)
    }

    pub fn set_exposure(&self, exposure: ServerExposure) {
        *self.exposure.lock().unwrap() = exposure;
    }

    /// Starts the server again with a new exposure, on the same port; the page reconnects.
    pub fn restart_with(&self, exposure: ServerExposure) {
        self.set_exposure(exposure);
        self.restart_requested.notify_one();
    }

    /// Tries again at once: after a failure, or once the DevBench home is free.
    pub fn retry(&self) {
        self.retry_requested.notify_one();
    }

    /// The local environment is off: no server runs, and asking for its session fails.
    pub fn disable(&self) {
        self.status.send_replace(BackendStatus::Stopped);
    }

    pub fn status(&self) -> watch::Receiver<BackendStatus> {
        self.status.subscribe()
    }

    pub fn migration_progress(&self) -> Option<(u32, u32)> {
        match &*self.status.borrow() {
            BackendStatus::Starting { migration } => *migration,
            _ => None,
        }
    }

    /// Waits for `retry`; false when the app stops instead.
    async fn wait_for_retry(&self) -> bool {
        tokio::select! {
            () = self.retry_requested.notified() => true,
            () = self.stop_requested.notified() => false,
        }
    }

    /// Runs the server until the app stops it. A crash restarts it after a growing delay; a
    /// failure to start is shown after a few attempts while the restarts go on, as in the Electron
    /// shell. Another server owning the DevBench home stops the restarts until `retry`.
    pub async fn supervise(self: Arc<Self>) {
        // Starts in a row that never became ready.
        let mut attempts: u32 = 0;
        let mut failure: Option<StartupFailure> = None;
        loop {
            if self.stopping.load(Ordering::SeqCst) {
                break;
            }
            // A server that is still quitting (an earlier run, an update's relaunch) gets a moment.
            if !home::await_owner_release(&self.state_dir, home::OWNER_RELEASE_GRACE).await {
                self.status
                    .send_replace(BackendStatus::HomeOwned(home::live_owner(&self.state_dir)));
                if !self.wait_for_retry().await {
                    break;
                }
                attempts = 0;
                failure = None;
                continue;
            }
            let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
            let token = random_hex(32);
            let readiness_secret = random_hex(32);
            if failure.is_none() {
                self.status
                    .send_replace(BackendStatus::Starting { migration: None });
            }
            let spawned = self.spawn(&token, &readiness_secret).await;
            let (mut child, output) = match spawned {
                Ok(spawned) => spawned,
                Err(reason) => {
                    let failed = StartupFailure {
                        reason,
                        output: String::new(),
                        managed_policy: false,
                    };
                    self.status.send_replace(BackendStatus::Failing(failed));
                    if !self.wait_for_retry().await {
                        break;
                    }
                    attempts = 0;
                    failure = None;
                    continue;
                }
            };
            let child_pid = child.id();
            if let Some(pid) = child_pid {
                home::record_backends(&self.state_dir, &[pid]);
            }
            *self.launch.lock().unwrap() = Some(Launch {
                bootstrap_token: token,
            });

            let mut became_ready = false;
            let exit = tokio::select! {
                exit = child.wait() => Exit::Exited(exit),
                () = self.wait_until_ready(generation, &readiness_secret) => {
                    became_ready = true;
                    // A launcher between the app and the server would leave the server out.
                    if let Some(pid) = child_pid {
                        let owner = home::owner_pid(&self.state_dir).unwrap_or(pid);
                        home::record_backends(&self.state_dir, &[pid, owner]);
                    }
                    tokio::select! {
                        exit = child.wait() => Exit::Exited(exit),
                        () = self.stop_requested.notified() => Exit::Stop,
                        () = self.restart_requested.notified() => Exit::Restart,
                    }
                }
                () = self.stop_requested.notified() => Exit::Stop,
                () = self.restart_requested.notified() => Exit::Restart,
            };
            *self.launch.lock().unwrap() = None;
            if became_ready {
                attempts = 0;
                failure = None;
            }

            let exit = match exit {
                Exit::Stop => {
                    self.kill(&mut child).await;
                    home::forget_backend(&self.state_dir);
                    break;
                }
                Exit::Restart => {
                    eprintln!(
                        "[desktop] Restarting the DevBench server with new network settings."
                    );
                    self.kill(&mut child).await;
                    home::forget_backend(&self.state_dir);
                    continue;
                }
                Exit::Exited(exit) => exit,
            };
            home::forget_backend(&self.state_dir);
            // The output readers end with the process; what they caught explains the exit.
            let _ = tokio::time::timeout(Duration::from_secs(1), output).await;
            if self.stopping.load(Ordering::SeqCst) {
                break;
            }
            let code = exit.as_ref().ok().and_then(|status| status.code());
            if code == Some(EXIT_STATE_DIR_OWNED) {
                eprintln!("[desktop] Another DevBench server owns this DevBench home.");
                self.status
                    .send_replace(BackendStatus::HomeOwned(home::live_owner(&self.state_dir)));
                if !self.wait_for_retry().await {
                    break;
                }
                attempts = 0;
                failure = None;
                continue;
            }
            let reason = match exit {
                Ok(status) => format!("The server could not start ({status})."),
                Err(error) => format!("The server could not be watched: {error}"),
            };
            eprintln!("[desktop] {reason}");
            attempts += 1;
            let managed_policy = code == Some(EXIT_MANAGED_POLICY);
            if managed_policy || attempts >= FAILURES_BEFORE_REPORT {
                let failed = StartupFailure {
                    reason,
                    output: self.output.lock().unwrap().trim().to_string(),
                    managed_policy,
                };
                self.status
                    .send_replace(BackendStatus::Failing(failed.clone()));
                failure = Some(failed);
            } else if failure.is_none() {
                self.status
                    .send_replace(BackendStatus::Starting { migration: None });
            }
            let delay = restart_delay(attempts);
            tokio::select! {
                () = tokio::time::sleep(delay) => {}
                () = self.retry_requested.notified() => {
                    attempts = 0;
                    failure = None;
                }
                () = self.stop_requested.notified() => break,
            }
        }
        self.status.send_replace(BackendStatus::Stopped);
    }

    /// Asks the supervisor to stop the server and waits for it, bounded.
    pub async fn stop(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        self.stop_requested.notify_one();
        let mut status = self.status.subscribe();
        let stopped = tokio::time::timeout(
            Duration::from_secs(5),
            status.wait_for(|status| matches!(status, BackendStatus::Stopped)),
        )
        .await;
        if stopped.is_err() {
            eprintln!("[desktop] The DevBench server did not stop in time.");
        }
        #[cfg(windows)]
        self.job.terminate();
    }

    /// Waits for a ready server; fails while it cannot start and once it stopped.
    pub async fn wait_ready(&self) -> Result<(), String> {
        let mut status = self.status.subscribe();
        let ready = status
            .wait_for(|status| !matches!(status, BackendStatus::Starting { .. }))
            .await
            .map_err(|_| "The DevBench server is gone.".to_string())?;
        match &*ready {
            BackendStatus::Ready { .. } => Ok(()),
            BackendStatus::Failing(failure) => Err(failure.reason.clone()),
            BackendStatus::HomeOwned(_) => {
                Err("Another DevBench server is using this DevBench home.".to_string())
            }
            _ => Err("The DevBench server stopped.".to_string()),
        }
    }

    /// The local environment's bearer session, created once from the launch's bootstrap token.
    pub async fn bearer_token(&self) -> Result<String, String> {
        let mut cached = self.bearer.lock().await;
        if let Some(token) = cached.as_ref() {
            return Ok(token.clone());
        }
        let deadline = Instant::now() + BEARER_RETRY_WINDOW;
        loop {
            self.wait_ready().await?;
            let credential = self
                .launch
                .lock()
                .unwrap()
                .as_ref()
                .map(|launch| launch.bootstrap_token.clone());
            let attempt = match credential {
                Some(credential) => self.exchange_bootstrap_token(&credential).await,
                None => Err(Exchange::Transient("not running".to_string())),
            };
            match attempt {
                Ok(token) => {
                    *cached = Some(token.clone());
                    return Ok(token);
                }
                Err(Exchange::Transient(reason)) if Instant::now() < deadline => {
                    eprintln!("[desktop] Retrying the local session: {reason}");
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
                Err(Exchange::Transient(reason) | Exchange::Rejected(reason)) => {
                    return Err(reason)
                }
            }
        }
    }

    async fn exchange_bootstrap_token(&self, credential: &str) -> Result<String, Exchange> {
        let body = form_urlencode(&[
            (
                "grant_type",
                "urn:ietf:params:oauth:grant-type:token-exchange",
            ),
            ("subject_token", credential),
            (
                "subject_token_type",
                "urn:devbench:params:oauth:token-type:environment-bootstrap",
            ),
            (
                "requested_token_type",
                "urn:ietf:params:oauth:token-type:access_token",
            ),
            ("client_label", "DevBench Desktop"),
            ("client_device_type", "desktop"),
        ]);
        let response = self
            .http
            .post(format!("{}oauth/token", self.http_base_url()))
            .header("content-type", "application/x-www-form-urlencoded")
            .body(body)
            .send()
            .await
            .map_err(|error| Exchange::Transient(error.to_string()))?;
        let status = response.status();
        if matches!(status.as_u16(), 502..=504) {
            return Err(Exchange::Transient(format!("status {status}")));
        }
        if !status.is_success() {
            return Err(Exchange::Rejected(format!(
                "The local server refused the desktop session ({status})."
            )));
        }
        let bytes = response
            .bytes()
            .await
            .map_err(|error| Exchange::Transient(error.to_string()))?;
        serde_json::from_slice::<TokenBody>(&bytes)
            .map(|body| body.access_token)
            .map_err(|error| Exchange::Rejected(error.to_string()))
    }

    /// Starts one server. The returned task copies its output to the log and keeps the tail.
    async fn spawn(
        &self,
        token: &str,
        readiness_secret: &str,
    ) -> Result<(Child, tauri::async_runtime::JoinHandle<()>), String> {
        let spec = &self.spec;
        let mut command = Command::new(&spec.program);
        command
            .args(&spec.args)
            .current_dir(&spec.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        for name in STRIPPED_ENV {
            command.env_remove(name);
        }
        for (name, value) in &spec.env {
            command.env(name, value);
        }
        let log = match &spec.log_file {
            Some(path) => Some(open_log(path).map_err(|error| {
                format!("Could not open the server log {}: {error}", path.display())
            })?),
            None => None,
        };
        #[cfg(windows)]
        {
            // CREATE_NO_WINDOW: the server is a console program; the app has no console to share.
            command.creation_flags(0x0800_0000);
        }
        let channel = match &self.host_channel {
            Some(channel) => match channel.open() {
                Ok(pipes) => Some(pipes),
                Err(error) => {
                    eprintln!("[desktop] The server starts without the host channel: {error}");
                    None
                }
            },
            None => None,
        };

        let mut child = command.spawn().map_err(|error| {
            format!(
                "Could not start the DevBench server ({}): {error}",
                spec.program.display()
            )
        })?;
        #[cfg(windows)]
        if let Some(handle) = child.raw_handle() {
            self.job.assign(handle);
        }
        self.output.lock().unwrap().clear();
        let log = log.map(|file| Arc::new(Mutex::new(file)));
        let stdout = child
            .stdout
            .take()
            .map(|stream| copy_output(stream, log.clone(), self.output.clone(), std::io::stdout));
        let stderr = child
            .stderr
            .take()
            .map(|stream| copy_output(stream, log.clone(), self.output.clone(), std::io::stderr));
        let output = tauri::async_runtime::spawn(async move {
            if let Some(stdout) = stdout {
                let _ = stdout.await;
            }
            if let Some(stderr) = stderr {
                let _ = stderr.await;
            }
        });

        let exposure = self.exposure.lock().unwrap().clone();
        let mut bootstrap = serde_json::json!({
            "mode": "desktop",
            "noBrowser": true,
            "port": self.port,
            "devbenchHome": self.home.to_string_lossy(),
            "host": exposure.bind_host,
            "desktopBootstrapToken": token,
            "desktopReadinessSecret": readiness_secret,
            "tailscaleServeEnabled": exposure.tailscale_serve_enabled,
            "tailscaleServePort": exposure.tailscale_serve_port,
            "desktopAppUpdate": false,
        });
        if let (Some(pipes), Some(pid)) = (channel, child.id()) {
            bootstrap["desktopHostPipe"] = pipes.host_pipe.clone().into();
            bootstrap["desktopHostControlPipe"] = pipes.control_pipe.clone().into();
            bootstrap["desktopAppUpdate"] = pipes.can_install_updates.into();
            pipes.serve(pid);
        }
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| "The server's input is not a pipe.".to_string())?;
        let line = format!("{bootstrap}\n");
        if let Err(error) = stdin.write_all(line.as_bytes()).await {
            let _ = child.start_kill();
            return Err(format!("Could not hand the server its bootstrap: {error}"));
        }
        drop(stdin);
        Ok((child, output))
    }

    async fn wait_until_ready(&self, generation: u64, readiness_secret: &str) {
        loop {
            let challenge = random_hex(16);
            let url = format!(
                "{}{}?challenge={challenge}",
                self.http_base_url().trim_end_matches('/'),
                READINESS_PATH
            );
            if let Ok(response) = self.http.get(&url).send().await {
                let status = response.status().as_u16();
                let body = response.bytes().await.unwrap_or_default();
                if status == 200 {
                    let proof = String::from_utf8_lossy(&body);
                    if readiness_proof(readiness_secret, &challenge) == proof.trim() {
                        self.status
                            .send_replace(BackendStatus::Ready { generation });
                        return;
                    }
                    eprintln!("[desktop] Port {} answers for another server.", self.port);
                } else if status == 503 {
                    let migration = serde_json::from_slice::<StartingBody>(&body)
                        .ok()
                        .and_then(|body| body.migration)
                        .map(|migration| (migration.current, migration.total));
                    // A failure on screen stays until the server is ready.
                    self.status.send_if_modified(|current| {
                        let starting = matches!(current, BackendStatus::Starting { .. });
                        if starting {
                            *current = BackendStatus::Starting { migration };
                        }
                        starting
                    });
                }
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    }

    async fn kill(&self, child: &mut Child) {
        #[cfg(windows)]
        self.job.terminate();
        let _ = child.start_kill();
        let _ = tokio::time::timeout(Duration::from_secs(5), child.wait()).await;
    }
}

enum Exit {
    Exited(std::io::Result<std::process::ExitStatus>),
    Stop,
    Restart,
}

enum Exchange {
    Transient(String),
    Rejected(String),
}

pub fn open_log(path: &PathBuf) -> std::io::Result<std::fs::File> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // One launch's output is enough to diagnose a crash; keep the file from growing without bound.
    let truncate = std::fs::metadata(path)
        .map(|meta| meta.len() > 10 * 1024 * 1024)
        .unwrap_or(false);
    std::fs::OpenOptions::new()
        .create(true)
        .append(!truncate)
        .write(true)
        .truncate(truncate)
        .open(path)
}

/// Copies one of the server's streams to its log (or this app's own stream in development) and
/// keeps the latest output for a failure to show.
fn copy_output<R, W>(
    mut stream: R,
    log: Option<Arc<Mutex<std::fs::File>>>,
    tail: Arc<Mutex<String>>,
    own_stream: fn() -> W,
) -> tauri::async_runtime::JoinHandle<()>
where
    R: AsyncRead + Unpin + Send + 'static,
    W: Write + 'static,
{
    tauri::async_runtime::spawn(async move {
        let mut buffer = vec![0u8; 8192];
        loop {
            let read = match stream.read(&mut buffer).await {
                Ok(0) | Err(_) => break,
                Ok(read) => read,
            };
            let chunk = &buffer[..read];
            match &log {
                Some(log) => {
                    let _ = log.lock().unwrap().write_all(chunk);
                }
                None => {
                    let _ = own_stream().write_all(chunk);
                }
            }
            append_tail(&mut tail.lock().unwrap(), &String::from_utf8_lossy(chunk));
        }
    })
}

fn append_tail(tail: &mut String, text: &str) {
    tail.push_str(text);
    if tail.len() > OUTPUT_TAIL_CHARS * 2 {
        let mut cut = tail.len() - OUTPUT_TAIL_CHARS;
        while !tail.is_char_boundary(cut) {
            cut += 1;
        }
        tail.drain(..cut);
    }
}

/// Half a second, doubling with each failed start, at most ten seconds.
fn restart_delay(attempts: u32) -> Duration {
    Duration::from_millis(500u64.saturating_mul(1 << attempts.min(5))).min(MAX_RESTART_DELAY)
}

/// HMAC-SHA256 hex over `devbench-desktop-readiness:<challenge>`, as the server derives it.
fn readiness_proof(secret: &str, challenge: &str) -> String {
    let mut mac =
        Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC accepts keys of any length");
    mac.update(format!("devbench-desktop-readiness:{challenge}").as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

pub fn random_hex(bytes: usize) -> String {
    let mut buffer = vec![0u8; bytes];
    getrandom::fill(&mut buffer).expect("the OS random source is available");
    hex::encode(buffer)
}

fn form_urlencode(pairs: &[(&str, &str)]) -> String {
    fn encode(value: &str) -> String {
        let mut out = String::with_capacity(value.len());
        for byte in value.bytes() {
            match byte {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    out.push(byte as char)
                }
                b' ' => out.push('+'),
                _ => out.push_str(&format!("%{byte:02X}")),
            }
        }
        out
    }
    pairs
        .iter()
        .map(|(key, value)| format!("{}={}", encode(key), encode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

/// Prefers the port this install used before, so the app's origin and its storage stay put.
pub fn choose_port(preferred: Option<u16>) -> Option<u16> {
    if let Some(port) = preferred.filter(|port| port_available(*port)) {
        return Some(port);
    }
    (DEFAULT_PORT..=u16::MAX).find(|port| port_available(*port))
}

/// Probes loopback only: listening on all interfaces, even briefly, makes the Windows firewall
/// ask the user about network access. A server on all interfaces still answers on loopback.
fn port_available(port: u16) -> bool {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    TcpStream::connect_timeout(&address, Duration::from_millis(200)).is_err()
        && TcpListener::bind(address).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readiness_proof_matches_the_server_derivation() {
        // What the server answered for this secret and challenge.
        assert_eq!(
            readiness_proof(&"s".repeat(64), "abc"),
            "ed7789c4ce39038cf5d61cbb2943d06fec1bbff80140a312e5bca148f5c49f34"
        );
    }

    #[test]
    fn form_encoding_escapes_reserved_characters() {
        assert_eq!(
            form_urlencode(&[("a b", "x:y/z")]),
            "a+b=x%3Ay%2Fz".to_string()
        );
    }
}
