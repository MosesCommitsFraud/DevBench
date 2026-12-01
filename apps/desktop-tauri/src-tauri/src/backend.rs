//! Starts the DevBench server as a child process, proves it is the one this launch
//! started, restarts it a bounded number of times, and stops it with the app.

use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, Command};
use tokio::sync::{watch, Notify};

/// Matches `DESKTOP_READINESS_PROOF_PATH` in `@devbench/shared/desktopReadinessProof`.
const READINESS_PATH: &str = "/.well-known/devbench/desktop-readiness";
const DEFAULT_PORT: u16 = 3773;
/// More crashes than this inside the window leave the server stopped.
const MAX_RESTARTS: usize = 3;
const RESTART_WINDOW: Duration = Duration::from_secs(120);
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

#[derive(Clone, Debug, PartialEq)]
pub enum BackendStatus {
    Starting {
        migration: Option<(u32, u32)>,
    },
    Ready {
        generation: u64,
    },
    /// Crashed too often, or could not be started at all.
    Failed(String),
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
    status: watch::Sender<BackendStatus>,
    launch: Mutex<Option<Launch>>,
    bearer: tokio::sync::Mutex<Option<String>>,
    stopping: AtomicBool,
    stop_requested: Notify,
    restart_requested: Notify,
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
    pub fn new(spec: LaunchSpec, port: u16, home: PathBuf) -> Arc<Self> {
        let (status, _) = watch::channel(BackendStatus::Starting { migration: None });
        Arc::new(Self {
            spec,
            port,
            home,
            status,
            launch: Mutex::new(None),
            bearer: tokio::sync::Mutex::new(None),
            stopping: AtomicBool::new(false),
            stop_requested: Notify::new(),
            restart_requested: Notify::new(),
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

    /// Runs the server until the app stops it or it crashes more than the restart budget allows.
    pub async fn supervise(self: Arc<Self>) {
        let mut crashes: Vec<Instant> = Vec::new();
        loop {
            if self.stopping.load(Ordering::SeqCst) {
                break;
            }
            let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
            let token = random_hex(32);
            let readiness_secret = random_hex(32);
            self.status
                .send_replace(BackendStatus::Starting { migration: None });
            let mut child = match self.spawn(&token, &readiness_secret).await {
                Ok(child) => child,
                Err(error) => {
                    self.status.send_replace(BackendStatus::Failed(error));
                    return;
                }
            };
            *self.launch.lock().unwrap() = Some(Launch {
                bootstrap_token: token,
            });

            let exit = tokio::select! {
                exit = child.wait() => Exit::Exited(exit),
                () = self.wait_until_ready(generation, &readiness_secret) => {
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

            let exit = match exit {
                Exit::Stop => {
                    self.kill(&mut child).await;
                    break;
                }
                Exit::Restart => {
                    eprintln!(
                        "[desktop] Restarting the DevBench server with new network settings."
                    );
                    self.kill(&mut child).await;
                    continue;
                }
                Exit::Exited(exit) => exit,
            };
            if self.stopping.load(Ordering::SeqCst) {
                break;
            }
            let reason = match exit {
                Ok(status) => format!("The DevBench server exited ({status})."),
                Err(error) => format!("The DevBench server could not be watched: {error}"),
            };
            eprintln!("[desktop] {reason}");
            let now = Instant::now();
            crashes.retain(|at| now.duration_since(*at) < RESTART_WINDOW);
            crashes.push(now);
            if crashes.len() > MAX_RESTARTS {
                self.status.send_replace(BackendStatus::Failed(reason));
                return;
            }
            self.status
                .send_replace(BackendStatus::Starting { migration: None });
            let backoff = Duration::from_millis(500 * (1 << crashes.len().min(4)));
            tokio::select! {
                () = tokio::time::sleep(backoff) => {}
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
            status.wait_for(|status| {
                matches!(status, BackendStatus::Stopped | BackendStatus::Failed(_))
            }),
        )
        .await;
        if stopped.is_err() {
            eprintln!("[desktop] The DevBench server did not stop in time.");
        }
        #[cfg(windows)]
        self.job.terminate();
    }

    /// Waits for a ready server; fails once it stopped or gave up restarting.
    pub async fn wait_ready(&self) -> Result<(), String> {
        let mut status = self.status.subscribe();
        let ready = status
            .wait_for(|status| {
                matches!(
                    status,
                    BackendStatus::Ready { .. } | BackendStatus::Failed(_) | BackendStatus::Stopped
                )
            })
            .await
            .map_err(|_| "The DevBench server is gone.".to_string())?;
        match &*ready {
            BackendStatus::Ready { .. } => Ok(()),
            BackendStatus::Failed(reason) => Err(reason.clone()),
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

    async fn spawn(&self, token: &str, readiness_secret: &str) -> Result<Child, String> {
        let spec = &self.spec;
        let mut command = Command::new(&spec.program);
        command
            .args(&spec.args)
            .current_dir(&spec.cwd)
            .stdin(Stdio::piped())
            .kill_on_drop(true);
        for name in STRIPPED_ENV {
            command.env_remove(name);
        }
        for (name, value) in &spec.env {
            command.env(name, value);
        }
        match &spec.log_file {
            Some(path) => {
                let log = open_log(path).map_err(|error| {
                    format!("Could not open the server log {}: {error}", path.display())
                })?;
                let log_err = log
                    .try_clone()
                    .map_err(|error| format!("Could not share the server log: {error}"))?;
                command
                    .stdout(Stdio::from(log))
                    .stderr(Stdio::from(log_err));
            }
            None => {
                command.stdout(Stdio::inherit()).stderr(Stdio::inherit());
            }
        }
        #[cfg(windows)]
        {
            // CREATE_NO_WINDOW: the server is a console program; the app has no console to share.
            command.creation_flags(0x0800_0000);
        }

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

        let exposure = self.exposure.lock().unwrap().clone();
        let bootstrap = serde_json::json!({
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
        Ok(child)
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
                    self.status
                        .send_replace(BackendStatus::Starting { migration });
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
