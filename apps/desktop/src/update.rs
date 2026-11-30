//! Updates from GitHub releases, signed.
//!
//! The release workflow attaches `latest.json` to every release: the version, the notes and one
//! download per platform (`windows-x86_64`, `linux-x86_64`, `macos-aarch64`, `macos-x86_64`,
//! and the same for macOS as `darwin-…`, the names the Tauri app looked for), each with a
//! minisign signature. It is the file installed copies of the Tauri app read too, so they update
//! to this app. The app asks for it under `releases/latest/download/`, which only points at a
//! published release, so a draft reaches nobody until it is published by hand.
//!
//! Downloads are checked against the public key in `resources/update-key.pub` (the same key
//! the Tauri app's updates are signed with) and refused if the signature does not match.
//! Installing is done by cargo-packager's updater: on Windows it runs the new NSIS installer,
//! which closes the app and starts it again; on Linux it replaces the AppImage; on macOS the
//! app bundle.
//!
//! Debug builds take `DEVBENCH_UPDATE_URL`, `DEVBENCH_UPDATE_KEY` (a public key) and
//! `DEVBENCH_PRETEND_VERSION`, to try an update against a local server.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Context as _, Result};
use cargo_packager_updater::{Config, Update, UpdaterBuilder, WindowsConfig, WindowsUpdateInstallMode, url::Url};
use gpui_kit::*;
use semver::Version;

const MANIFEST_URL: &str = "https://github.com/MosesCommitsFraud/DevBench/releases/latest/download/latest.json";
/// The public half of the signing key; the private half is the `TAURI_SIGNING_PRIVATE_KEY` secret.
const PUBLIC_KEY: &str = include_str!("../resources/update-key.pub");
/// How often a running app looks for a new version.
const CHECK_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// The first look waits until the app has settled.
const FIRST_CHECK: Duration = Duration::from_secs(10);

fn debug_env(name: &str) -> Option<String> {
    if cfg!(debug_assertions) { std::env::var(name).ok().filter(|v| !v.is_empty()) } else { None }
}

pub fn current_version() -> Version {
    debug_env("DEVBENCH_PRETEND_VERSION")
        .and_then(|v| Version::parse(&v).ok())
        .unwrap_or_else(|| Version::parse(env!("CARGO_PKG_VERSION")).expect("the crate version is valid semver"))
}

#[derive(Default)]
pub struct Progress {
    pub received: AtomicU64,
    pub total: AtomicU64,
}

impl Progress {
    /// 0..=100, or `None` while the size is unknown.
    pub fn percent(&self) -> Option<u64> {
        let total = self.total.load(Ordering::Relaxed);
        (total > 0).then(|| (self.received.load(Ordering::Relaxed) * 100 / total).min(100))
    }
}

/// The newest published release, if it is newer than this build. Blocks.
fn check() -> Result<Option<(Version, Arc<Update>)>> {
    let url = debug_env("DEVBENCH_UPDATE_URL").unwrap_or_else(|| MANIFEST_URL.to_string());
    let pubkey = debug_env("DEVBENCH_UPDATE_KEY").unwrap_or_else(|| PUBLIC_KEY.trim().to_string());
    let config = Config {
        endpoints: vec![Url::parse(&url)?],
        pubkey,
        // A progress bar and no questions; the installer starts the app again when done.
        windows: Some(WindowsConfig { installer_args: None, install_mode: Some(WindowsUpdateInstallMode::Passive) }),
    };
    let updater = UpdaterBuilder::new(current_version(), config)
        .header("User-Agent", concat!("DevBench/", env!("CARGO_PKG_VERSION")))?
        .build()
        .context("setting up the updater")?;
    let Some(update) = updater.check().context("looking for a new version")? else { return Ok(None) };
    let version =
        Version::parse(update.version.trim_start_matches('v')).context("the new version is not a version number")?;
    Ok(Some((version, Arc::new(update))))
}

/// Downloads the update and checks its signature. Blocks.
fn download(update: &Update, progress: &Progress) -> Result<Vec<u8>> {
    update
        .download_extended(
            |chunk, total| {
                if let Some(total) = total {
                    progress.total.store(total, Ordering::Relaxed);
                }
                progress.received.fetch_add(chunk as u64, Ordering::Relaxed);
            },
            || {},
        )
        .context("downloading or verifying the update")
}

/// Installs the update and starts the new version. On Windows the installer takes over and
/// this process ends inside `install`.
fn install_and_restart(update: &Update, bytes: Vec<u8>) -> Result<()> {
    update.install(bytes).context("installing the update")?;
    // An AppImage runs from a temporary mount of the old image; start the image itself.
    let exe = std::env::var_os("APPIMAGE").map(std::path::PathBuf::from).map_or_else(std::env::current_exe, Ok)?;
    std::process::Command::new(exe).spawn()?;
    Ok(())
}

#[derive(Clone)]
pub enum State {
    /// Nothing to offer.
    Idle,
    Available(Version, Arc<Update>),
    Downloading(Version, Arc<Progress>),
    Installing(Version),
    Failed(String),
}

/// Looks for updates now and then and installs one when asked.
pub struct Updates {
    pub state: State,
}

impl Updates {
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FIRST_CHECK).await;
            loop {
                let found = cx.background_executor().spawn(async { check() }).await;
                let keep_going = this
                    .update(cx, |this, cx| {
                        match found {
                            Ok(Some((version, update))) => {
                                if !matches!(this.state, State::Downloading(..) | State::Installing(_)) {
                                    this.state = State::Available(version, update);
                                }
                            }
                            Ok(None) => {}
                            // A failed look stays quiet: the next one comes in a few hours.
                            Err(e) => log::warn!("looking for updates: {e:#}"),
                        }
                        cx.notify();
                    })
                    .is_ok();
                if !keep_going {
                    break;
                }
                cx.background_executor().timer(CHECK_EVERY).await;
            }
        })
        .detach();
        Updates { state: State::Idle }
    }

    /// Downloads, verifies and installs the offered update, then the app quits for the new one.
    pub fn install(&mut self, cx: &mut Context<Self>) {
        let State::Available(version, update) = self.state.clone() else { return };
        let progress = Arc::new(Progress::default());
        self.state = State::Downloading(version.clone(), progress.clone());
        cx.notify();
        // Redraw while the download runs, for the percentage.
        let ticker = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(250)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        cx.spawn(async move |this, cx| {
            let downloaded = {
                let (update, progress) = (update.clone(), progress.clone());
                cx.background_executor().spawn(async move { download(&update, &progress) }).await
            };
            drop(ticker);
            let bytes = match downloaded {
                Ok(bytes) => bytes,
                Err(e) => {
                    return this.update(cx, |this, cx| {
                        this.state = State::Failed(format!("{e:#}"));
                        cx.notify();
                    });
                }
            };
            this.update(cx, |this, cx| {
                this.state = State::Installing(version);
                cx.notify();
            })?;
            let installed = cx.background_executor().spawn(async move { install_and_restart(&update, bytes) }).await;
            this.update(cx, |this, cx| match installed {
                Ok(()) => cx.quit(),
                Err(e) => {
                    this.state = State::Failed(format!("{e:#}"));
                    cx.notify();
                }
            })
        })
        .detach();
    }
}

/// What the sidebar says about updates, if anything.
pub fn status_text(state: &State) -> Option<String> {
    match state {
        State::Idle => None,
        State::Available(v, _) => Some(format!("Version {v} is available")),
        State::Downloading(v, progress) => Some(match progress.percent() {
            Some(p) => format!("Downloading {v} … {p} %"),
            None => format!("Downloading {v} …"),
        }),
        State::Installing(v) => Some(format!("Installing {v} …")),
        State::Failed(e) => Some(format!("Update failed: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::{PUBLIC_KEY, Progress, State, status_text};
    use std::sync::atomic::Ordering;

    #[test]
    fn the_key_is_the_one_the_tauri_app_trusts() {
        // Both apps are signed with one key until the Tauri app goes (phase 8).
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../../../src-tauri/tauri.conf.json")).expect("tauri.conf.json");
        assert_eq!(conf["plugins"]["updater"]["pubkey"].as_str(), Some(PUBLIC_KEY.trim()));
    }

    #[test]
    fn this_platform_has_an_update_target() {
        let target = cargo_packager_updater::target().expect("a supported platform");
        assert!(["windows-x86_64", "linux-x86_64", "macos-aarch64", "macos-x86_64"].contains(&target.as_str()));
    }

    #[test]
    fn progress_and_texts() {
        let p = Progress::default();
        assert_eq!(p.percent(), None);
        p.total.store(200, Ordering::Relaxed);
        p.received.store(50, Ordering::Relaxed);
        assert_eq!(p.percent(), Some(25));
        assert_eq!(status_text(&State::Idle), None);
        assert_eq!(status_text(&State::Failed("x".into())).as_deref(), Some("Update failed: x"));
    }
}
