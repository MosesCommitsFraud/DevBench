//! Maps the Tauri updater onto the `DesktopUpdateState` the web app renders.

use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use semver::Version;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, Runtime, Url};
use tauri_plugin_updater::{Update, UpdaterExt};

pub const UPDATE_STATE_EVENT: &str = "devbench://update-state";
/// GitHub serves the stable feed from the release marked latest. The nightly feed is the
/// `nightly.json` of a fixed prerelease, which every nightly build replaces.
const STABLE_FEED_PATH: &str = "/releases/latest/download/latest.json";
const NIGHTLY_FEED_PATH: &str = "/releases/download/nightly-feed/nightly.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    Latest,
    Nightly,
}

impl Channel {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "latest" => Some(Self::Latest),
            "nightly" => Some(Self::Nightly),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Latest => "latest",
            Self::Nightly => "nightly",
        }
    }

    /// The track a build belongs to, as `desktopUpdateChannelOf` in `@devbench/shared/cliRelease`
    /// reads it: `X.Y.Z-nightly.YYYYMMDD.N` is Nightly, everything else (previews too) Stable.
    pub fn of(version: &Version) -> Self {
        let nightly = version
            .pre
            .as_str()
            .strip_prefix("nightly.")
            .and_then(|rest| rest.split_once('.'))
            .is_some_and(|(date, build)| {
                date.len() == 8
                    && date.bytes().all(|b| b.is_ascii_digit())
                    && !build.is_empty()
                    && build.bytes().all(|b| b.is_ascii_digit())
            });
        if nightly {
            Self::Nightly
        } else {
            Self::Latest
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Latest => "Stable",
            Self::Nightly => "Nightly",
        }
    }
}

/// The nightly feed beside a stable one: the fixed `nightly-feed` release on GitHub, or a
/// `nightly.json` next to the `latest.json` of any other feed (a mirror, a local test feed).
pub fn nightly_endpoint(stable: &Url) -> Option<Url> {
    let text = stable.as_str();
    if let Some(base) = text.strip_suffix(STABLE_FEED_PATH) {
        return Url::parse(&format!("{base}{NIGHTLY_FEED_PATH}")).ok();
    }
    let base = text.strip_suffix("latest.json")?;
    Url::parse(&format!("{base}nightly.json")).ok()
}

/// Whether a release on the feed is offered: only releases of the chosen track, and only newer
/// ones unless a track switch named the oldest release it may install, as in the Electron shell.
pub fn offerable(
    current: &Version,
    remote: &Version,
    channel: Channel,
    floor: Option<&Version>,
) -> bool {
    if Channel::of(remote) != channel {
        return false;
    }
    match floor {
        Some(floor) => remote >= floor && remote != current,
        None => Channel::of(current) == channel && remote > current,
    }
}

// Clients localize `trackMismatch`; this English text serves older pages and remote reports.
fn track_mismatch_message(build: Channel, saved: Channel) -> String {
    let (build, saved) = (build.label(), saved.label());
    format!(
        "This {build} build can't update from the {saved} track on its own. Switch the update track back to {build}, or use Review beside Update track to retry the switch to {saved}."
    )
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackMismatch {
    build_channel: &'static str,
}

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
    #[serde(skip_serializing_if = "Option::is_none")]
    track_mismatch: Option<TrackMismatch>,
}

#[derive(Serialize)]
pub struct CheckResult {
    checked: bool,
    pub state: UpdateState,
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
    channel: Channel,
    /// The release a track switch checked; nothing older is offered after it.
    floor: Option<Version>,
}

pub struct Updates {
    inner: Mutex<Inner>,
    current: Version,
    stable_endpoints: Vec<Url>,
}

const ARCH: &str = if cfg!(target_arch = "aarch64") {
    "arm64"
} else if cfg!(target_arch = "x86_64") {
    "x64"
} else {
    "other"
};

impl Updates {
    pub fn new(
        current_version: String,
        enabled: bool,
        channel: Channel,
        stable_endpoints: Vec<Url>,
    ) -> Self {
        let current = Version::parse(&current_version).unwrap_or_else(|_| Version::new(0, 0, 0));
        Self {
            current,
            stable_endpoints,
            inner: Mutex::new(Inner {
                channel,
                floor: None,
                state: UpdateState {
                    enabled,
                    status: if enabled { "idle" } else { "disabled" },
                    channel: channel.as_str(),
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
                    track_mismatch: None,
                },
                update: None,
                downloaded: None,
            }),
        }
    }

    pub fn enabled(&self) -> bool {
        self.inner.lock().unwrap().state.enabled
    }

    fn endpoints(&self, channel: Channel) -> Vec<Url> {
        match channel {
            Channel::Latest => self.stable_endpoints.clone(),
            Channel::Nightly => self
                .stable_endpoints
                .iter()
                .filter_map(nightly_endpoint)
                .collect(),
        }
    }

    /// Follows another track from now on. With `minimum_version` (a track switch's checked
    /// release) it may go back to an older build of that track, never below that release.
    pub async fn set_channel<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        channel: Channel,
        minimum_version: Option<String>,
    ) -> Result<UpdateState, String> {
        let floor = match minimum_version.as_deref() {
            Some(version) => Some(
                Version::parse(version.trim_start_matches('v'))
                    .map_err(|_| format!("{version} is not a release version."))?,
            ),
            None => None,
        };
        if self.inner.lock().unwrap().state.status == "downloading" {
            return Err(format!(
                "Cannot change the desktop update channel to {} while an update download action is in progress.",
                channel.as_str()
            ));
        }
        // The desktop host owns the desktop settings file; the channel is saved with them.
        if let Some(host) = app.try_state::<std::sync::Arc<crate::host::Host>>() {
            host.call("shell.setUpdateChannel", channel.as_str().into())
                .await
                .map_err(|error| {
                    format!(
                        "Failed to persist the {} desktop update channel: {error}",
                        channel.as_str()
                    )
                })?;
        }
        let unchanged = {
            let mut inner = self.inner.lock().unwrap();
            let unchanged = inner.channel == channel
                && Channel::of(&self.current) == channel
                && floor.is_none();
            inner.channel = channel;
            inner.floor = floor;
            inner.state.channel = channel.as_str();
            if !unchanged {
                inner.update = None;
                inner.downloaded = None;
                inner.state.available_version = None;
                inner.state.downloaded_version = None;
                inner.state.release_notes.clear();
                inner.state.download_percent = None;
                inner.state.track_mismatch = None;
                inner.state.message = None;
                inner.state.error_context = None;
                if inner.state.enabled {
                    inner.state.status = "idle";
                }
            }
            unchanged
        };
        if unchanged || !self.enabled() {
            let state = self.state();
            let _ = app.emit(UPDATE_STATE_EVENT, state.clone());
            return Ok(state);
        }
        Ok(self.check(app).await.state)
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
        let (channel, floor) = {
            let inner = self.inner.lock().unwrap();
            (inner.channel, inner.floor.clone())
        };
        let comparator_floor = floor.clone();
        let result = match app
            .updater_builder()
            .endpoints(self.endpoints(channel))
            .map(|builder| {
                builder.version_comparator(move |current, remote| {
                    offerable(
                        &current,
                        &remote.version,
                        channel,
                        comparator_floor.as_ref(),
                    )
                })
            })
            .and_then(|builder| builder.build())
        {
            Ok(updater) => updater.check().await,
            Err(error) => Err(error),
        };
        let build_channel = Channel::of(&self.current);
        let state = self.change(app, |inner| {
            inner.state.checked_at = Some(now_iso());
            inner.state.track_mismatch = None;
            match result {
                // Without a switch's floor, a build on another track than the saved one never
                // updates on its own; say why instead of calling it up to date.
                Ok(None) if floor.is_none() && build_channel != channel => {
                    inner.state.status = "error";
                    inner.state.message = Some(track_mismatch_message(build_channel, channel));
                    inner.state.error_context = Some("check");
                    inner.state.can_retry = false;
                    inner.state.available_version = None;
                    inner.state.release_notes.clear();
                    inner.state.track_mismatch = Some(TrackMismatch {
                        build_channel: build_channel.as_str(),
                    });
                    inner.update = None;
                }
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

pub fn now_iso() -> String {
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
    use super::*;

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    #[test]
    fn reads_the_track_of_a_build() {
        assert_eq!(Channel::of(&v("0.5.0")), Channel::Latest);
        assert_eq!(
            Channel::of(&v("0.6.0-nightly.20261201.3")),
            Channel::Nightly
        );
        assert_eq!(Channel::of(&v("0.6.0-preview.20261201.3")), Channel::Latest);
        assert_eq!(Channel::of(&v("0.6.0-beta.1")), Channel::Latest);
        assert_eq!(Channel::of(&v("0.6.0-nightly.2026120.3")), Channel::Latest);
    }

    #[test]
    fn offers_only_the_chosen_track() {
        let stable = v("0.5.0");
        let nightly = v("0.6.0-nightly.20261201.1");
        // Stable follows newer stable releases only.
        assert!(offerable(&stable, &v("0.5.1"), Channel::Latest, None));
        assert!(!offerable(&stable, &v("0.4.9"), Channel::Latest, None));
        assert!(!offerable(&stable, &nightly, Channel::Latest, None));
        // A stable build that switched to Nightly takes nightlies from the checked one on.
        assert!(offerable(
            &stable,
            &nightly,
            Channel::Nightly,
            Some(&nightly)
        ));
        assert!(!offerable(&stable, &nightly, Channel::Nightly, None));
        // A nightly build going back to Stable may install an older stable, not one below the floor.
        assert!(offerable(
            &nightly,
            &v("0.5.0"),
            Channel::Latest,
            Some(&v("0.5.0"))
        ));
        assert!(!offerable(
            &nightly,
            &v("0.4.9"),
            Channel::Latest,
            Some(&v("0.5.0"))
        ));
        assert!(!offerable(&nightly, &v("0.5.0"), Channel::Latest, None));
        // Nightlies follow newer nightlies.
        assert!(offerable(
            &nightly,
            &v("0.6.0-nightly.20261202.1"),
            Channel::Nightly,
            None
        ));
    }

    #[test]
    fn finds_the_nightly_feed_beside_the_stable_one() {
        let github =
            Url::parse("https://github.com/o/r/releases/latest/download/latest.json").unwrap();
        assert_eq!(
            nightly_endpoint(&github).unwrap().as_str(),
            "https://github.com/o/r/releases/download/nightly-feed/nightly.json"
        );
        let local = Url::parse("http://127.0.0.1:8123/latest.json").unwrap();
        assert_eq!(
            nightly_endpoint(&local).unwrap().as_str(),
            "http://127.0.0.1:8123/nightly.json"
        );
        assert!(nightly_endpoint(&Url::parse("https://example.test/feed").unwrap()).is_none());
    }

    #[test]
    fn converts_days_to_dates() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_454), (2026, 1, 1));
        assert_eq!(civil_from_days(11_016), (2000, 2, 29));
    }
}
