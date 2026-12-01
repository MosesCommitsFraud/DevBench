//! Commands behind `window.desktopBridge`. Each one is listed in `build.rs` and granted to
//! the app's own origins in `capabilities/main.json`.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use base64::Engine;
use serde::Serialize;
use tauri::image::Image;
use tauri::{AppHandle, Emitter, Manager, State, Theme, WebviewWindow};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

use crate::backend::Backend;
use crate::storage::Storage;
use crate::updates::{ActionResult, CheckResult, UpdateState, Updates};

pub const WEB_LINK_EVENT: &str = "devbench://web-link";
pub const BADGE_CLEAR_EVENT: &str = "devbench://notification-badge-clear";

type CommandResult<T> = Result<T, String>;

fn message(error: impl std::fmt::Display) -> String {
    error.to_string()
}

#[tauri::command]
pub async fn local_bearer_token(backend: State<'_, Arc<Backend>>) -> CommandResult<String> {
    backend.bearer_token().await
}

#[derive(Serialize)]
pub struct MigrationProgress {
    current: u32,
    total: u32,
}

#[tauri::command]
pub fn migration_progress(backend: State<'_, Arc<Backend>>) -> Option<MigrationProgress> {
    backend
        .migration_progress()
        .map(|(current, total)| MigrationProgress { current, total })
}

#[tauri::command]
pub fn client_settings_get(storage: State<'_, Storage>) -> CommandResult<Option<String>> {
    storage.read_client_settings().map_err(message)
}

#[tauri::command]
pub fn client_settings_set(storage: State<'_, Storage>, document: String) -> CommandResult<()> {
    storage.write_client_settings(&document).map_err(message)
}

#[tauri::command]
pub fn connection_catalog_get(storage: State<'_, Storage>) -> CommandResult<Option<String>> {
    storage.read_connection_catalog().map_err(message)
}

#[tauri::command]
pub fn connection_catalog_set(storage: State<'_, Storage>, catalog: String) -> CommandResult<bool> {
    storage
        .write_connection_catalog(&catalog)
        .map(|()| true)
        .map_err(message)
}

fn existing_dir(path: Option<String>) -> Option<PathBuf> {
    path.map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
        .map(|path| {
            if path.is_dir() {
                path
            } else {
                path.parent().map(PathBuf::from).unwrap_or(path)
            }
        })
        .filter(|path| path.is_dir())
}

#[tauri::command]
pub async fn pick_folder(
    window: WebviewWindow,
    initial_path: Option<String>,
) -> CommandResult<Option<String>> {
    let mut dialog = window.dialog().file().set_parent(&window);
    if let Some(dir) = existing_dir(initial_path) {
        dialog = dialog.set_directory(dir);
    }
    tauri::async_runtime::spawn_blocking(move || dialog.blocking_pick_folder())
        .await
        .map_err(message)?
        .map(|path| {
            path.into_path()
                .map(|path| path.to_string_lossy().into_owned())
        })
        .transpose()
        .map_err(message)
}

#[tauri::command]
pub async fn pick_file(
    window: WebviewWindow,
    initial_path: Option<String>,
    filter_name: String,
    extensions: Vec<String>,
) -> CommandResult<Option<String>> {
    let extensions: Vec<&str> = extensions.iter().map(String::as_str).collect();
    let mut dialog = window
        .dialog()
        .file()
        .set_parent(&window)
        .add_filter(filter_name, &extensions);
    if let Some(dir) = existing_dir(initial_path) {
        dialog = dialog.set_directory(dir);
    }
    tauri::async_runtime::spawn_blocking(move || dialog.blocking_pick_file())
        .await
        .map_err(message)?
        .map(|path| {
            path.into_path()
                .map(|path| path.to_string_lossy().into_owned())
        })
        .transpose()
        .map_err(message)
}

#[derive(Serialize)]
pub struct PickedThemeFile {
    name: String,
    size: u64,
    text: String,
}

/// Larger files are reported with empty text, as the Electron shell does.
const PICKED_THEME_FILE_MAX_BYTES: u64 = 256 * 1024;

#[tauri::command]
pub async fn pick_theme_files(
    app: AppHandle,
    window: WebviewWindow,
) -> CommandResult<Option<Vec<PickedThemeFile>>> {
    let mut dialog = window
        .dialog()
        .file()
        .set_parent(&window)
        .add_filter("JSON", &["json"]);
    if let Ok(home) = app.path().home_dir() {
        let extensions = home.join(".vscode").join("extensions");
        if extensions.is_dir() {
            dialog = dialog.set_directory(extensions);
        }
    }
    let picked = tauri::async_runtime::spawn_blocking(move || dialog.blocking_pick_files())
        .await
        .map_err(message)?;
    let Some(paths) = picked else {
        return Ok(None);
    };
    let files = paths
        .into_iter()
        .filter_map(|path| path.into_path().ok())
        .map(|path| {
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let size = std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
            let text = if size > PICKED_THEME_FILE_MAX_BYTES {
                String::new()
            } else {
                std::fs::read_to_string(&path).unwrap_or_default()
            };
            PickedThemeFile { name, size, text }
        })
        .collect();
    Ok(Some(files))
}

/// Only web and mail links leave the app; anything else could launch a local program.
pub fn is_external_url(url: &str) -> bool {
    let lower = url.trim_start().to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("mailto:")
}

#[tauri::command]
pub fn open_external(app: AppHandle, url: String) -> bool {
    is_external_url(&url) && app.opener().open_url(url, None::<&str>).is_ok()
}

#[tauri::command]
pub fn set_theme(window: WebviewWindow, theme: String) -> CommandResult<()> {
    let theme = match theme.as_str() {
        "light" => Some(Theme::Light),
        "dark" => Some(Theme::Dark),
        _ => None,
    };
    window.set_theme(theme).map_err(message)
}

#[tauri::command]
pub fn reveal_window(window: WebviewWindow) -> CommandResult<()> {
    window.show().map_err(message)?;
    window.unminimize().map_err(message)?;
    window.set_focus().map_err(message)
}

#[tauri::command]
pub fn window_control(window: WebviewWindow, action: String) -> CommandResult<()> {
    match action.as_str() {
        "minimize" => window.minimize(),
        "toggle-maximize" => {
            if window.is_maximized().unwrap_or(false) {
                window.unmaximize()
            } else {
                window.maximize()
            }
        }
        "close" => window.close(),
        "start-drag" => window.start_dragging(),
        "toggle-fullscreen" => window.set_fullscreen(!window.is_fullscreen().unwrap_or(false)),
        _ => return Err(format!("Unknown window action: {action}")),
    }
    .map_err(message)
}

#[derive(Serialize)]
pub struct WindowState {
    maximized: bool,
    fullscreen: bool,
}

#[tauri::command]
pub fn window_state(window: WebviewWindow) -> WindowState {
    WindowState {
        maximized: window.is_maximized().unwrap_or(false),
        fullscreen: window.is_fullscreen().unwrap_or(false),
    }
}

/// Windows shows the count as an overlay on the taskbar button; the renderer draws the image.
#[tauri::command]
pub fn set_notification_badge(
    app: AppHandle,
    window: WebviewWindow,
    count: u32,
    image: Option<String>,
) -> CommandResult<()> {
    if count > 0 && window.is_focused().unwrap_or(false) {
        clear_notification_badge(&app, &window);
        return Ok(());
    }
    apply_badge(&window, count, image.as_deref());
    Ok(())
}

pub fn clear_notification_badge(app: &AppHandle, window: &WebviewWindow) {
    apply_badge(window, 0, None);
    let _ = app.emit(BADGE_CLEAR_EVENT, ());
}

fn apply_badge(window: &WebviewWindow, count: u32, image: Option<&str>) {
    #[cfg(windows)]
    {
        let overlay = image
            .filter(|_| count > 0)
            .and_then(|image| image.strip_prefix("data:image/png;base64,"))
            .and_then(|data| base64::engine::general_purpose::STANDARD.decode(data).ok())
            .and_then(|bytes| Image::from_bytes(&bytes).ok());
        let _ = window.set_overlay_icon(overlay);
    }
    #[cfg(not(windows))]
    {
        let _ = image;
        let _ = window.set_badge_count((count > 0).then_some(i64::from(count)));
    }
}

/// App links queue until the renderer says it listens, as in the Electron shell.
#[derive(Default)]
pub struct WebLinks {
    inner: Mutex<WebLinksInner>,
}

#[derive(Default)]
struct WebLinksInner {
    ready: bool,
    pending: Vec<String>,
}

impl WebLinks {
    pub fn receive(&self, app: &AppHandle, url: String) {
        let mut inner = self.inner.lock().unwrap();
        if inner.ready {
            let _ = app.emit(WEB_LINK_EVENT, url);
        } else {
            inner.pending.push(url);
        }
    }

    fn set_ready(&self, app: &AppHandle, ready: bool) {
        let mut inner = self.inner.lock().unwrap();
        inner.ready = ready;
        if ready {
            for url in inner.pending.drain(..) {
                let _ = app.emit(WEB_LINK_EVENT, url);
            }
        }
    }
}

#[tauri::command]
pub fn web_links_set_ready(app: AppHandle, links: State<'_, WebLinks>, ready: bool) {
    links.set_ready(&app, ready);
}

#[tauri::command]
pub fn update_get_state(updates: State<'_, Updates>) -> UpdateState {
    updates.state()
}

#[tauri::command]
pub async fn update_check(
    app: AppHandle,
    updates: State<'_, Updates>,
) -> CommandResult<CheckResult> {
    Ok(updates.check(&app).await)
}

#[tauri::command]
pub async fn update_download(
    app: AppHandle,
    updates: State<'_, Updates>,
) -> CommandResult<ActionResult> {
    Ok(updates.download(&app).await)
}

#[tauri::command]
pub async fn update_install(
    app: AppHandle,
    updates: State<'_, Updates>,
    expected_version: Option<String>,
) -> CommandResult<ActionResult> {
    Ok(updates.install(&app, expected_version).await)
}

#[cfg(test)]
mod tests {
    use super::is_external_url;

    #[test]
    fn only_web_and_mail_links_open_externally() {
        assert!(is_external_url("https://example.com"));
        assert!(is_external_url("HTTP://example.com"));
        assert!(is_external_url("mailto:someone@example.com"));
        assert!(!is_external_url("file:///C:/Windows/System32/calc.exe"));
        assert!(!is_external_url("javascript:alert(1)"));
        assert!(!is_external_url("devbench://pair"));
    }
}
