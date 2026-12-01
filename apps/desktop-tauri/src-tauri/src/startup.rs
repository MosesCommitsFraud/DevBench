//! What the window shows until the app's page loads: progress, and the startup recovery screens
//! of the Electron shell when the server cannot start or another server holds the DevBench home.
//! The page is the local splash page with `src/splash.ts` injected; its buttons are links to
//! `RECOVERY_ACTION_ORIGIN`, which the window's navigation handler hands to `handle_action`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use tauri::{AppHandle, Listener, Manager, Url};
use tauri_plugin_opener::OpenerExt;

use crate::backend::{Backend, BackendStatus, StartupFailure};
use crate::home::{self, HomeOwner};
use crate::updates::{Updates, UPDATE_STATE_EVENT};

/// Matches `ACTION_ORIGIN` in `src/splash.ts`.
pub const RECOVERY_ACTION_ORIGIN: &str = "https://startup-recovery.invalid";
const RELEASES_URL: &str = "https://github.com/MosesCommitsFraud/DevBench/releases";
/// The last version whose server started here; a broken update can go back to it.
const LAST_STARTED_VERSION_FILE: &str = "desktop-last-started-version";
/// Set for one launch by "Open without the local environment".
pub const WITHOUT_LOCAL_ENVIRONMENT_ENV: &str = "DEVBENCH_DESKTOP_WITHOUT_LOCAL_ENVIRONMENT";
/// Set for one launch when the WSL primary could not start and the person continues on Windows.
pub const WINDOWS_PRIMARY_ENV: &str = "DEVBENCH_DESKTOP_WINDOWS_PRIMARY";
/// The query parameter that hands the page its WSL primary; the bridge keeps it and strips it.
const WSL_PRIMARY_PARAM: &str = "devbenchWslPrimary";

/// Whether this launch's primary server runs in WSL, under the desktop host.
#[derive(Default)]
pub struct WslPrimaryMode(pub AtomicBool);

enum Shown {
    Starting { wsl: bool },
    Failed(StartupFailure),
    HomeOwned(Option<HomeOwner>),
    WslFailed { reason: String, fatal: bool },
}

pub struct Startup {
    language: String,
    system_locales: Vec<String>,
    app_version: String,
    state_dir: PathBuf,
    last_started_version: Option<String>,
    shown: Mutex<Shown>,
    /// Once the app's page loads, it shows the server's state itself.
    page_loaded: AtomicBool,
    checked_for_update: AtomicBool,
    /// Set while a WSL-only launch waits for its WSL primary: the page to open once it is ready.
    wsl_app_url: Mutex<Option<Url>>,
}

impl Startup {
    pub fn new(
        language: String,
        system_locales: Vec<String>,
        app_version: String,
        state_dir: PathBuf,
        wsl: bool,
    ) -> Arc<Self> {
        let last_started_version =
            std::fs::read_to_string(state_dir.join(LAST_STARTED_VERSION_FILE))
                .ok()
                .map(|text| text.trim().to_string())
                .filter(|text| !text.is_empty());
        Arc::new(Self {
            language,
            system_locales,
            app_version,
            state_dir,
            last_started_version,
            shown: Mutex::new(Shown::Starting { wsl }),
            page_loaded: AtomicBool::new(false),
            checked_for_update: AtomicBool::new(false),
            wsl_app_url: Mutex::new(None),
        })
    }

    fn log_dir(&self) -> PathBuf {
        self.state_dir.join("logs")
    }

    fn update_state(app: &AppHandle) -> Value {
        app.try_state::<Updates>()
            .and_then(|updates| serde_json::to_value(updates.state()).ok())
            .unwrap_or(Value::Null)
    }

    /// The Electron shell's `resolveStartupRecoveryOffer`: a newer build, then the last build that
    /// started here, then the releases page.
    fn offer(&self, update: &Value, managed_policy: bool) -> Value {
        let text = |key: &str| update[key].as_str().map(str::to_string);
        let status = update["status"].as_str().unwrap_or_default();
        if status == "downloading" {
            if let Some(version) = text("availableVersion") {
                return json!({ "tag": "Downloading", "version": version, "percent": update["downloadPercent"] });
            }
        }
        let version = text("downloadedVersion").or_else(|| {
            (status == "available")
                .then(|| text("availableVersion"))
                .flatten()
        });
        if let Some(version) = version {
            return json!({ "tag": "Update", "version": version });
        }
        if managed_policy {
            return json!({ "tag": "ManagedPolicy" });
        }
        if update["enabled"] == true && matches!(status, "idle" | "checking") {
            return json!({ "tag": "Checking" });
        }
        match &self.last_started_version {
            Some(version) if *version != self.app_version => {
                json!({ "tag": "Reinstall", "version": version })
            }
            _ => json!({ "tag": "Releases" }),
        }
    }

    fn message(&self, app: &AppHandle) -> Value {
        let state = match &*self.shown.lock().unwrap() {
            Shown::Starting { wsl } => json!({ "kind": "starting", "wsl": wsl }),
            Shown::Failed(failure) => json!({
                "kind": "failed",
                "reason": failure.reason,
                "output": failure.output,
                "offer": self.offer(&Self::update_state(app), failure.managed_policy),
                "appVersion": self.app_version,
                "logDir": self.log_dir().to_string_lossy(),
            }),
            Shown::HomeOwned(owner) => json!({
                "kind": "homeOwned",
                "owner": owner,
                "canStop": owner.as_ref().is_some_and(|owner| !owner.service_managed),
            }),
            Shown::WslFailed { reason, fatal } => {
                json!({ "kind": "wslFailed", "reason": reason, "fatal": fatal })
            }
        };
        json!({ "language": self.language, "systemLocales": self.system_locales, "state": state })
    }

    /// Draws the current state into the splash page; does nothing once the app's page is up.
    pub fn render(&self, app: &AppHandle) {
        if self.page_loaded.load(Ordering::SeqCst) {
            return;
        }
        if let Some(window) = app.get_webview_window(crate::MAIN_WINDOW) {
            let _ = window.eval(format!(
                "window.__devbenchSplash?.render({})",
                self.message(app)
            ));
        }
    }

    fn show(&self, app: &AppHandle, shown: Shown) {
        *self.shown.lock().unwrap() = shown;
        self.render(app);
    }

    pub fn show_starting(&self, app: &AppHandle, wsl: bool) {
        self.show(app, Shown::Starting { wsl });
    }

    /// Follows the WSL primary of a WSL-only launch until the app's page loads: the page opens
    /// once the server is ready, with its address, which the bridge reads before anything else.
    pub fn follow_wsl_primary(&self, app: &AppHandle, app_url: Url) {
        *self.wsl_app_url.lock().unwrap() = Some(app_url);
        self.show(app, Shown::Starting { wsl: true });
    }

    pub fn wsl_primary_changed(&self, app: &AppHandle, state: &Value) {
        let Some(app_url) = self.wsl_app_url.lock().unwrap().clone() else {
            return;
        };
        if self.page_loaded.load(Ordering::SeqCst) {
            return;
        }
        match state["status"].as_str() {
            Some("ready") => {
                let bootstrap = &state["bootstrap"];
                let primary = json!({
                    "id": bootstrap["id"],
                    "label": bootstrap["label"],
                    "runningDistro": bootstrap["runningDistro"],
                    "httpBaseUrl": bootstrap["httpBaseUrl"],
                    "wsBaseUrl": bootstrap["wsBaseUrl"],
                });
                let mut url = app_url.clone();
                url.query_pairs_mut()
                    .append_pair(WSL_PRIMARY_PARAM, &primary.to_string());
                self.open_app(app, url);
            }
            Some("failed") => {
                let reason = state["reason"].as_str().unwrap_or_default().to_string();
                eprintln!("[desktop] The WSL server could not start: {reason}");
                self.show(
                    app,
                    Shown::WslFailed {
                        reason,
                        fatal: state["fatal"] == true,
                    },
                );
            }
            _ => self.show(app, Shown::Starting { wsl: true }),
        }
    }

    /// Navigates to the app's page and stops drawing the splash.
    pub fn open_app(&self, app: &AppHandle, url: Url) {
        if self.page_loaded.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Some(window) = app.get_webview_window(crate::MAIN_WINDOW) {
            let _ = window.navigate(url);
        }
    }

    fn remember_started_version(&self) {
        if self.last_started_version.as_deref() == Some(self.app_version.as_str()) {
            return;
        }
        if let Err(error) = std::fs::write(
            self.state_dir.join(LAST_STARTED_VERSION_FILE),
            &self.app_version,
        ) {
            eprintln!("[desktop] Could not record the started version: {error}");
        }
    }

    /// Follows the server until the app's page loads: progress, recovery, then the page.
    pub fn watch(self: Arc<Self>, app: AppHandle, backend: Arc<Backend>, app_url: Url) {
        let startup = self.clone();
        let listener_app = app.clone();
        // A newer build found while a failure is on screen is offered at once.
        app.listen_any(UPDATE_STATE_EVENT, move |_| {
            if matches!(*startup.shown.lock().unwrap(), Shown::Failed(_)) {
                startup.render(&listener_app);
            }
        });
        tauri::async_runtime::spawn(async move {
            let mut status = backend.status();
            loop {
                let current = status.borrow_and_update().clone();
                match current {
                    BackendStatus::Ready { .. } => {
                        self.remember_started_version();
                        self.open_app(&app, app_url.clone());
                    }
                    BackendStatus::Failing(failure) => {
                        eprintln!("[desktop] {}", failure.reason);
                        if !self.page_loaded.load(Ordering::SeqCst) {
                            self.show(&app, Shown::Failed(failure));
                            if !self.checked_for_update.swap(true, Ordering::SeqCst) {
                                let app = app.clone();
                                tauri::async_runtime::spawn(async move {
                                    if let Some(updates) = app.try_state::<Updates>() {
                                        let _ = updates.check(&app).await;
                                    }
                                });
                            }
                        }
                    }
                    BackendStatus::HomeOwned(owner) => {
                        if !self.page_loaded.load(Ordering::SeqCst) {
                            self.show(&app, Shown::HomeOwned(owner));
                        }
                    }
                    BackendStatus::Starting { .. } => {}
                    BackendStatus::Stopped => break,
                }
                if status.changed().await.is_err() {
                    break;
                }
            }
        });
    }

    /// Runs a button of the recovery screens. Only the splash page draws those buttons, so a
    /// link to the action origin from any other page (a chat message, the app itself) is ignored.
    pub fn handle_action(self: &Arc<Self>, app: &AppHandle, url: &Url) {
        let on_splash = app
            .get_webview_window(crate::MAIN_WINDOW)
            .and_then(|window| window.url().ok())
            .is_some_and(|current| is_splash_url(&current));
        if !accepts_action(self.page_loaded.load(Ordering::SeqCst), on_splash) {
            eprintln!("[desktop] Ignored a recovery action outside the splash page.");
            return;
        }
        let action = url.path().trim_start_matches('/').to_string();
        let startup = self.clone();
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            if let Err(error) = startup.run_action(&app, &action).await {
                eprintln!("[desktop] {action}: {error}");
            }
        });
    }

    async fn run_action(&self, app: &AppHandle, action: &str) -> Result<(), String> {
        let backend = app.state::<Arc<Backend>>().inner().clone();
        match action {
            "retry" => {
                self.show_starting(app, false);
                backend.retry();
            }
            "logs" => {
                let dir = self.log_dir();
                let _ = std::fs::create_dir_all(&dir);
                app.opener()
                    .open_path(dir.to_string_lossy(), None::<&str>)
                    .map_err(|error| error.to_string())?;
            }
            "quit" => app.exit(0),
            "releases" => open_url(app, RELEASES_URL)?,
            "reinstall" => {
                if let Some(version) = &self.last_started_version {
                    open_url(app, &format!("{RELEASES_URL}/tag/v{version}"))?;
                }
            }
            "update" => {
                let updates = app.state::<Updates>();
                let mut state = Self::update_state(app);
                if state["downloadedVersion"].is_null() {
                    let result =
                        serde_json::to_value(updates.download(app).await).unwrap_or_default();
                    if result["completed"] != true {
                        return Err("The update did not download.".to_string());
                    }
                    state = Self::update_state(app);
                }
                let version = state["downloadedVersion"].as_str().map(str::to_string);
                // Success stops the server and restarts the app into the new version.
                updates.install(app, version).await;
            }
            "stop-owner" => {
                let owner = match &*self.shown.lock().unwrap() {
                    Shown::HomeOwned(Some(owner)) => owner.clone(),
                    _ => return Ok(()),
                };
                home::stop_owner(&self.state_dir, &owner)?;
                self.show_starting(app, false);
                backend.retry();
            }
            "without-local" => {
                std::env::set_var(WITHOUT_LOCAL_ENVIRONMENT_ENV, "1");
                app.request_restart();
            }
            // A distro that cannot run the server already turned WSL-only mode off; one that is only
            // unavailable now keeps it for the next launch.
            "windows" => {
                std::env::set_var(WINDOWS_PRIMARY_ENV, "1");
                app.request_restart();
            }
            _ => {}
        }
        Ok(())
    }
}

fn open_url(app: &AppHandle, url: &str) -> Result<(), String> {
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|error| error.to_string())
}

/// The splash page: a `data:` page in development, the bundled page in packaged builds. Any
/// other web page (the app's origin, a page it navigated to) is not the splash.
fn is_splash_url(url: &Url) -> bool {
    !matches!(url.scheme(), "http" | "https") || url.host_str() == Some("tauri.localhost")
}

fn accepts_action(page_loaded: bool, on_splash: bool) -> bool {
    !page_loaded && on_splash
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_actions_run_only_from_the_splash_page() {
        let dev = Url::parse("data:text/html;base64,PGh0bWw+").unwrap();
        let bundled = Url::parse("http://tauri.localhost/index.html").unwrap();
        let app = Url::parse("http://127.0.0.1:3773/").unwrap();
        assert!(is_splash_url(&dev));
        assert!(is_splash_url(&bundled));
        assert!(!is_splash_url(&app));
        assert!(accepts_action(false, true));
        assert!(!accepts_action(true, true));
        assert!(!accepts_action(false, false));
    }

    fn startup(last_started: Option<&str>) -> Arc<Startup> {
        let startup = Startup::new(
            "system".to_string(),
            Vec::new(),
            "0.5.1".to_string(),
            std::env::temp_dir(),
            false,
        );
        let mut startup = Arc::try_unwrap(startup).ok().unwrap();
        startup.last_started_version = last_started.map(str::to_string);
        Arc::new(startup)
    }

    #[test]
    fn offers_a_newer_build_then_the_last_started_one_then_the_releases() {
        let available = json!({ "enabled": true, "status": "available", "availableVersion": "0.5.2", "downloadedVersion": null });
        assert_eq!(startup(None).offer(&available, false)["tag"], "Update");
        let downloading = json!({ "enabled": true, "status": "downloading", "availableVersion": "0.5.2", "downloadPercent": 40.0 });
        assert_eq!(
            startup(None).offer(&downloading, false)["tag"],
            "Downloading"
        );
        let checking = json!({ "enabled": true, "status": "checking", "downloadedVersion": null });
        assert_eq!(startup(None).offer(&checking, false)["tag"], "Checking");
        let current = json!({ "enabled": true, "status": "up-to-date", "downloadedVersion": null });
        assert_eq!(
            startup(Some("0.5.0")).offer(&current, false)["tag"],
            "Reinstall"
        );
        assert_eq!(
            startup(Some("0.5.1")).offer(&current, false)["tag"],
            "Releases"
        );
        assert_eq!(startup(None).offer(&current, true)["tag"], "ManagedPolicy");
    }
}
