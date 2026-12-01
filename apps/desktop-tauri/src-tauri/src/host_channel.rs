//! The desktop host channel to the server (`DesktopHostReceiver` in the server): the app reports
//! the machine's power state, and the server asks the app to update itself, so a server the app
//! started is never updated apart from it. The Electron shell hands the server two extra
//! descriptors; a Windows program that is not Node cannot, so this shell creates two named pipes
//! per launch, names them in the bootstrap, and serves only the server process it started.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use tauri::{AppHandle, Manager};
use tokio::io::{AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{broadcast, Notify};

use crate::power;
use crate::updates::{Channel, Updates};

const DEFAULT_ACTIVE_INTERVAL: Duration = Duration::from_secs(30);
const DEFAULT_IDLE_INTERVAL: Duration = Duration::from_secs(120);
/// The server connects while it reads its configuration, right after it starts.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(60);

pub struct HostChannel {
    app: AppHandle,
    /// How often to sample while the machine is in use and while it is idle, locked or asleep.
    intervals: Mutex<(Duration, Duration)>,
    sequence: AtomicU64,
    wake: Notify,
    reports: broadcast::Sender<Value>,
    latest_report: Mutex<Option<Value>>,
    cancelled: Mutex<HashSet<String>>,
    /// The request whose download is ready, with the version it prepared.
    prepared: Mutex<Option<(String, String)>>,
}

/// The two pipes of one server launch, created before the server starts.
pub struct ChannelPipes {
    pub host_pipe: String,
    pub control_pipe: String,
    pub can_install_updates: bool,
    #[cfg(windows)]
    host: tokio::net::windows::named_pipe::NamedPipeServer,
    #[cfg(windows)]
    control: tokio::net::windows::named_pipe::NamedPipeServer,
    channel: Arc<HostChannel>,
}

impl HostChannel {
    pub fn new(app: AppHandle) -> Arc<Self> {
        let (reports, _) = broadcast::channel(16);
        Arc::new(Self {
            app,
            intervals: Mutex::new((DEFAULT_ACTIVE_INTERVAL, DEFAULT_IDLE_INTERVAL)),
            sequence: AtomicU64::new(0),
            wake: Notify::new(),
            reports,
            latest_report: Mutex::new(None),
            cancelled: Mutex::new(HashSet::new()),
            prepared: Mutex::new(None),
        })
    }

    #[cfg(windows)]
    pub fn open(self: &Arc<Self>) -> std::io::Result<ChannelPipes> {
        use tokio::net::windows::named_pipe::ServerOptions;

        let id = crate::backend::random_hex(16);
        let host_pipe = format!(r"\\.\pipe\devbench-host-{id}");
        let control_pipe = format!(r"\\.\pipe\devbench-host-control-{id}");
        // One instance each, created here first, so no other process can take either name.
        let host = ServerOptions::new()
            .first_pipe_instance(true)
            .max_instances(1)
            .reject_remote_clients(true)
            .access_inbound(false)
            .create(&host_pipe)?;
        let control = ServerOptions::new()
            .first_pipe_instance(true)
            .max_instances(1)
            .reject_remote_clients(true)
            .access_outbound(false)
            .create(&control_pipe)?;
        Ok(ChannelPipes {
            host_pipe,
            control_pipe,
            can_install_updates: self
                .app
                .try_state::<Updates>()
                .is_some_and(|updates| updates.enabled()),
            host,
            control,
            channel: self.clone(),
        })
    }

    #[cfg(not(windows))]
    pub fn open(self: &Arc<Self>) -> std::io::Result<ChannelPipes> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "the host channel uses Windows named pipes",
        ))
    }

    fn snapshot(&self) -> Value {
        let sample = power::sample();
        let suspended = power::events().suspended();
        let locked = sample.locked;
        let idle = match (locked, sample.idle_seconds) {
            (Some(true), _) => "true",
            (_, Some(seconds)) if seconds >= power::IDLE_THRESHOLD_SECONDS => "true",
            (_, Some(_)) => "false",
            _ => "unknown",
        };
        let state = |value: Option<bool>| match value {
            Some(true) => "true",
            Some(false) => "false",
            None => "unknown",
        };
        let sequence = self.sequence.fetch_add(1, Ordering::SeqCst) + 1;
        json!({
            "version": 1,
            "type": "desktopHost",
            "sequence": sequence,
            "sampledAtUnixMs": unix_millis(),
            "electronPid": std::process::id(),
            "power": {
                // The contract's name for the desktop app's main process.
                "source": "electron-main",
                "idle": idle,
                "idleSeconds": sample.idle_seconds,
                "locked": state(locked),
                "suspended": suspended,
                "onBattery": state(sample.on_battery),
                "lowPowerMode": state(sample.battery_saver),
                // Windows reports no thermal state; the speed limit stands in for throttling.
                "thermalState": "unknown",
                "stale": false,
                "updatedAt": crate::updates::now_iso(),
            },
            "speedLimitPercent": sample.speed_limit_percent,
            "electronProcesses": [],
        })
    }

    fn interval(&self, snapshot: &Value) -> Duration {
        let (active, idle) = *self.intervals.lock().unwrap();
        let power = &snapshot["power"];
        let resting =
            power["suspended"] == true || power["locked"] == "true" || power["idle"] == "true";
        if resting {
            idle
        } else {
            active
        }
    }

    async fn write_messages<W: AsyncWrite + Unpin>(self: Arc<Self>, mut pipe: W) {
        let hello =
            json!({ "version": 1, "type": "desktopHostHello", "electronPid": std::process::id() });
        if write_line(&mut pipe, &hello).await.is_err() {
            return;
        }
        let latest = self.latest_report.lock().unwrap().clone();
        if let Some(report) = latest {
            if write_line(&mut pipe, &report).await.is_err() {
                return;
            }
        }
        let mut reports = self.reports.subscribe();
        let events = power::events();
        loop {
            let snapshot = self.snapshot();
            if write_line(&mut pipe, &snapshot).await.is_err() {
                return;
            }
            let wait = self.interval(&snapshot);
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = self.wake.notified() => {}
                () = events.changed() => {}
                report = reports.recv() => match report {
                    Ok(report) => {
                        if write_line(&mut pipe, &report).await.is_err() {
                            return;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(broadcast::error::RecvError::Closed) => return,
                },
            }
        }
    }

    fn handle_control(self: &Arc<Self>, message: &Value) {
        match message["type"].as_str() {
            Some("setHostPowerIntervals") => {
                let millis = |key: &str| message[key].as_u64().filter(|ms| *ms > 0);
                if let (Some(active), Some(idle)) =
                    (millis("activeIntervalMs"), millis("idleIntervalMs"))
                {
                    *self.intervals.lock().unwrap() =
                        (Duration::from_millis(active), Duration::from_millis(idle));
                    self.wake.notify_waiters();
                }
            }
            Some("requestDesktopUpdate") => {
                let Some(request_id) = message["requestId"].as_str().map(str::to_string) else {
                    return;
                };
                let channel = message["channel"].as_str().and_then(Channel::parse);
                let target = message["targetVersion"].as_str().map(str::to_string);
                let channel_handle = self.clone();
                tauri::async_runtime::spawn(async move {
                    channel_handle
                        .prepare_update(request_id, channel, target)
                        .await;
                });
            }
            Some("commitDesktopUpdate") => {
                let Some(request_id) = message["requestId"].as_str().map(str::to_string) else {
                    return;
                };
                let channel_handle = self.clone();
                tauri::async_runtime::spawn(async move {
                    channel_handle.commit_update(request_id).await;
                });
            }
            Some("cancelDesktopUpdate") => {
                if let Some(request_id) = message["requestId"].as_str() {
                    self.cancelled
                        .lock()
                        .unwrap()
                        .insert(request_id.to_string());
                }
            }
            // Diagnostics demand asks for the app's own processes, which this shell does not list.
            _ => {}
        }
    }

    fn report(&self, request_id: &str, outcome: Option<&str>, reason: Option<String>) {
        let state = self
            .app
            .try_state::<Updates>()
            .and_then(|updates| serde_json::to_value(updates.state()).ok())
            .unwrap_or(Value::Null);
        let mut report = json!({
            "version": 1,
            "type": "desktopUpdateStatus",
            "requestId": request_id,
            "state": state,
        });
        if let Some(outcome) = outcome {
            report["outcome"] = outcome.into();
        }
        if outcome == Some("ready-to-install") {
            report["preparedRequestId"] = request_id.into();
        }
        if let Some(reason) = reason.filter(|reason| !reason.trim().is_empty()) {
            report["reason"] = reason.trim().into();
        }
        *self.latest_report.lock().unwrap() = Some(report.clone());
        let _ = self.reports.send(report);
    }

    fn is_cancelled(&self, request_id: &str) -> bool {
        self.cancelled.lock().unwrap().contains(request_id)
    }

    /// Checks and downloads for the server, as the Electron shell's remote update flow does;
    /// installing waits for the server's commit.
    async fn prepare_update(
        self: Arc<Self>,
        request_id: String,
        channel: Option<Channel>,
        target: Option<String>,
    ) {
        let app = self.app.clone();
        let Some(updates) = app.try_state::<Updates>() else {
            return;
        };
        if !updates.enabled() {
            self.report(
                &request_id,
                Some("failed"),
                Some("This DevBench desktop app cannot install updates.".to_string()),
            );
            return;
        }
        let state = match channel {
            Some(channel) => match updates.set_channel(&app, channel, target).await {
                Ok(state) => state,
                Err(reason) => {
                    self.report(&request_id, Some("failed"), Some(reason));
                    return;
                }
            },
            None => updates.check(&app).await.state,
        };
        if self.is_cancelled(&request_id) {
            return;
        }
        let state = serde_json::to_value(state).unwrap_or(Value::Null);
        let message = state["message"].as_str().map(str::to_string);
        match state["status"].as_str() {
            Some("downloaded") => {}
            Some("available") => {
                self.report(&request_id, None, None);
                let result =
                    serde_json::to_value(updates.download(&app).await).unwrap_or(Value::Null);
                if self.is_cancelled(&request_id) {
                    return;
                }
                if result["completed"] != true {
                    let reason = result["state"]["message"].as_str().map(str::to_string);
                    self.report(&request_id, Some("failed"), reason);
                    return;
                }
            }
            Some("up-to-date") => {
                self.report(&request_id, Some("up-to-date"), None);
                return;
            }
            _ => {
                let reason = message
                    .unwrap_or_else(|| "The desktop app could not check for updates.".to_string());
                self.report(&request_id, Some("failed"), Some(reason));
                return;
            }
        }
        let version = serde_json::to_value(updates.state())
            .ok()
            .and_then(|state| state["downloadedVersion"].as_str().map(str::to_string));
        let Some(version) = version else {
            self.report(
                &request_id,
                Some("failed"),
                Some("The update was not downloaded.".to_string()),
            );
            return;
        };
        *self.prepared.lock().unwrap() = Some((request_id.clone(), version));
        self.report(&request_id, Some("ready-to-install"), None);
    }

    async fn commit_update(self: Arc<Self>, request_id: String) {
        let prepared = self.prepared.lock().unwrap().clone();
        let Some((prepared_id, version)) = prepared.filter(|(id, _)| *id == request_id) else {
            self.report(
                &request_id,
                Some("failed"),
                Some("This desktop app has no prepared update for that request.".to_string()),
            );
            return;
        };
        let app = self.app.clone();
        let Some(updates) = app.try_state::<Updates>() else {
            return;
        };
        // Success stops the server and restarts the app into the new version.
        let result =
            serde_json::to_value(updates.install(&app, Some(version)).await).unwrap_or(Value::Null);
        let reason = result["state"]["message"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| "The desktop app failed to install the update.".to_string());
        self.report(&prepared_id, Some("failed"), Some(reason));
    }
}

impl ChannelPipes {
    /// Serves the pipes to the server process `pid` until it closes them.
    #[cfg(windows)]
    pub fn serve(self, pid: u32) {
        let ChannelPipes {
            host,
            control,
            channel,
            ..
        } = self;
        tauri::async_runtime::spawn(async move {
            let connected = tokio::time::timeout(CONNECT_TIMEOUT, async {
                host.connect().await?;
                control.connect().await?;
                std::io::Result::Ok(())
            })
            .await;
            if !matches!(connected, Ok(Ok(()))) {
                eprintln!("[desktop] The server did not open the host channel.");
                return;
            }
            if client_pid(&host) != Some(pid) || client_pid(&control) != Some(pid) {
                eprintln!("[desktop] A process other than the server opened the host channel.");
                return;
            }
            let writer = tauri::async_runtime::spawn(channel.clone().write_messages(host));
            let mut lines = BufReader::new(control).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Ok(message) = serde_json::from_str::<Value>(&line) {
                    channel.handle_control(&message);
                }
            }
            writer.abort();
        });
    }

    #[cfg(not(windows))]
    pub fn serve(self, _pid: u32) {}
}

#[cfg(windows)]
fn client_pid(pipe: &tokio::net::windows::named_pipe::NamedPipeServer) -> Option<u32> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Pipes::GetNamedPipeClientProcessId;

    let mut pid = 0u32;
    // SAFETY: the handle belongs to the connected pipe, which outlives the call.
    let ok = unsafe { GetNamedPipeClientProcessId(pipe.as_raw_handle(), &mut pid) };
    (ok != 0).then_some(pid)
}

async fn write_line<W: AsyncWrite + Unpin>(pipe: &mut W, message: &Value) -> std::io::Result<()> {
    pipe.write_all(format!("{message}\n").as_bytes()).await?;
    pipe.flush().await
}

fn unix_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or_default()
}
