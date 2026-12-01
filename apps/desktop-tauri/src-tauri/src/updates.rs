//! Maps the Tauri updater onto the `DesktopUpdateState` the web app renders.

use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, Runtime};
use tauri_plugin_updater::{Update, UpdaterExt};

pub const UPDATE_STATE_EVENT: &str = "devbench://update-state";

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseNote {
    version: String,
    items: Vec<String>,
    total_items: usize,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateState {
    enabled: bool,
    status: &'static str,
    channel: &'static str,
    current_version: String,
    host_arch: &'static str,
    app_arch: &'static str,
    running_under_arm64_translation: bool,
    available_version: Option<String>,
    downloaded_version: Option<String>,
    release_notes: Vec<ReleaseNote>,
    omitted_release_count: u32,
    download_percent: Option<f64>,
    checked_at: Option<String>,
    message: Option<String>,
    error_context: Option<&'static str>,
    can_retry: bool,
}

#[derive(Serialize)]
pub struct CheckResult {
    checked: bool,
    state: UpdateState,
}

#[derive(Serialize)]
pub struct ActionResult {
    accepted: bool,
    completed: bool,
    state: UpdateState,
}

struct Inner {
    state: UpdateState,
    update: Option<Update>,
    downloaded: Option<Vec<u8>>,
}

pub struct Updates {
    inner: Mutex<Inner>,
}

const ARCH: &str = if cfg!(target_arch = "aarch64") {
    "arm64"
} else if cfg!(target_arch = "x86_64") {
    "x64"
} else {
    "other"
};

impl Updates {
    pub fn new(current_version: String, enabled: bool) -> Self {
        Self {
            inner: Mutex::new(Inner {
                state: UpdateState {
                    enabled,
                    status: if enabled { "idle" } else { "disabled" },
                    channel: "latest",
                    current_version,
                    host_arch: ARCH,
                    app_arch: ARCH,
                    running_under_arm64_translation: false,
                    available_version: None,
                    downloaded_version: None,
                    release_notes: Vec::new(),
                    omitted_release_count: 0,
                    download_percent: None,
                    checked_at: None,
                    message: (!enabled)
                        .then(|| "Updates are turned off in development builds.".to_string()),
                    error_context: None,
                    can_retry: false,
                },
                update: None,
                downloaded: None,
            }),
        }
    }

    pub fn state(&self) -> UpdateState {
        self.inner.lock().unwrap().state.clone()
    }

    fn change<R: Runtime>(&self, app: &AppHandle<R>, edit: impl FnOnce(&mut Inner)) -> UpdateState {
        let state = {
            let mut inner = self.inner.lock().unwrap();
            edit(&mut inner);
            inner.state.clone()
        };
        let _ = app.emit(UPDATE_STATE_EVENT, state.clone());
        state
    }

    pub async fn check<R: Runtime>(&self, app: &AppHandle<R>) -> CheckResult {
        {
            let inner = self.inner.lock().unwrap();
            if !inner.state.enabled || matches!(inner.state.status, "checking" | "downloading") {
                return CheckResult {
                    checked: false,
                    state: inner.state.clone(),
                };
            }
        }
        self.change(app, |inner| {
            inner.state.status = "checking";
            inner.state.message = None;
            inner.state.error_context = None;
        });
        let result = match app.updater() {
            Ok(updater) => updater.check().await,
            Err(error) => Err(error),
        };
        let state = self.change(app, |inner| {
            inner.state.checked_at = Some(now_iso());
            match result {
                Ok(Some(update)) => {
                    let already_downloaded =
                        inner.state.downloaded_version.as_deref() == Some(update.version.as_str());
                    inner.state.status = if already_downloaded {
                        "downloaded"
                    } else {
                        "available"
                    };
                    inner.state.available_version = Some(update.version.clone());
                    inner.state.release_notes = release_notes(&update);
                    inner.state.can_retry = false;
                    inner.update = Some(update);
                }
                Ok(None) => {
                    inner.state.status = "up-to-date";
                    inner.state.available_version = None;
                    inner.state.release_notes.clear();
                    inner.update = None;
                }
                Err(error) => {
                    inner.state.status = "error";
                    inner.state.message = Some(error.to_string());
                    inner.state.error_context = Some("check");
                    inner.state.can_retry = true;
                }
            }
        });
        CheckResult {
            checked: true,
            state,
        }
    }

    pub async fn download<R: Runtime>(&self, app: &AppHandle<R>) -> ActionResult {
        let update = {
            let inner = self.inner.lock().unwrap();
            match (&inner.update, inner.state.status) {
                (Some(update), "available" | "error") => update.clone(),
                _ => {
                    return ActionResult {
                        accepted: false,
                        completed: false,
                        state: inner.state.clone(),
                    }
                }
            }
        };
        self.change(app, |inner| {
            inner.state.status = "downloading";
            inner.state.download_percent = Some(0.0);
            inner.state.message = None;
            inner.state.error_context = None;
        });
        let mut received: u64 = 0;
        let mut last_percent = 0.0;
        let progress_app = app.clone();
        let result = update
            .download(
                |chunk, total| {
                    received += chunk as u64;
                    let Some(total) = total.filter(|total| *total > 0) else {
                        return;
                    };
                    let percent = (received as f64 / total as f64 * 100.0).min(100.0).floor();
                    if percent > last_percent {
                        last_percent = percent;
                        if let Some(updates) = progress_app.try_state::<Updates>() {
                            updates.change(&progress_app, |inner| {
                                inner.state.download_percent = Some(percent);
                            });
                        }
                    }
                },
                || {},
            )
            .await;
        let state = self.change(app, |inner| match result {
            Ok(bytes) => {
                inner.state.status = "downloaded";
                inner.state.download_percent = Some(100.0);
                inner.state.downloaded_version = Some(update.version.clone());
                inner.downloaded = Some(bytes);
            }
            Err(error) => {
                inner.state.status = "error";
                inner.state.download_percent = None;
                inner.state.message = Some(error.to_string());
                inner.state.error_context = Some("download");
                inner.state.can_retry = true;
            }
        });
        ActionResult {
            accepted: true,
            completed: state.status == "downloaded",
            state,
        }
    }

    /// Runs the installer; on Windows it closes this app and starts the new version.
    pub async fn install<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        expected: Option<String>,
    ) -> ActionResult {
        let (update, bytes) = {
            let mut inner = self.inner.lock().unwrap();
            let matches = expected.is_none()
                || inner.state.downloaded_version.as_deref() == expected.as_deref();
            let update = inner.update.clone();
            match (update, inner.downloaded.take()) {
                (Some(update), Some(bytes)) if matches => (update, bytes),
                (_, bytes) => {
                    inner.downloaded = bytes;
                    return ActionResult {
                        accepted: false,
                        completed: false,
                        state: inner.state.clone(),
                    };
                }
            }
        };
        if let Some(backend) = app.try_state::<std::sync::Arc<crate::backend::Backend>>() {
            backend.stop().await;
        }
        match update.install(&bytes) {
            Ok(()) => {
                app.restart();
            }
            Err(error) => {
                let state = self.change(app, |inner| {
                    inner.state.status = "error";
                    inner.state.message = Some(error.to_string());
                    inner.state.error_context = Some("install");
                    inner.state.can_retry = false;
                });
                ActionResult {
                    accepted: true,
                    completed: false,
                    state,
                }
            }
        }
    }
}

fn release_notes(update: &Update) -> Vec<ReleaseNote> {
    let items: Vec<String> = update
        .body
        .as_deref()
        .unwrap_or_default()
        .lines()
        .map(|line| {
            line.trim()
                .trim_start_matches(['-', '*'])
                .trim()
                .to_string()
        })
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect();
    if items.is_empty() {
        return Vec::new();
    }
    vec![ReleaseNote {
        version: update.version.clone(),
        total_items: items.len(),
        items,
    }]
}

fn now_iso() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or_default();
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Days since 1970-01-01 to a proleptic Gregorian date (Howard Hinnant's algorithm).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::civil_from_days;

    #[test]
    fn converts_days_to_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_454), (2026, 1, 1));
        assert_eq!(civil_from_days(11_016), (2000, 2, 29));
    }
}
