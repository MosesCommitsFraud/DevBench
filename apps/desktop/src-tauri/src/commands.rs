//! Commands behind `window.desktopBridge`. Each one is listed in `build.rs` and granted to
//! the app's own origin through `BRIDGE_PERMISSIONS` in `lib.rs`.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use base64::Engine;
use serde::Serialize;
use serde_json::{json, Value};
use tauri::image::Image;
use tauri::webview::NewWindowResponse;
use tauri::{
    AppHandle, Emitter, Manager, State, Theme, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

use crate::backend::Backend;
use crate::file_drag;
use crate::host::{Host, PAGE_METHODS};
use crate::notifications;
use crate::startup::WslPrimaryMode;
use crate::storage::Storage;
use crate::updates::{ActionResult, Channel, CheckResult, UpdateState, Updates};
use crate::webview;

pub const WEB_LINK_EVENT: &str = "devbench://web-link";
pub const BADGE_CLEAR_EVENT: &str = "devbench://notification-badge-clear";

type CommandResult<T> = Result<T, String>;

fn message(error: impl std::fmt::Display) -> String {
    error.to_string()
}

#[tauri::command]
pub async fn local_bearer_token(
    backend: State<'_, Arc<Backend>>,
    host: State<'_, Arc<Host>>,
    wsl_primary: State<'_, WslPrimaryMode>,
) -> CommandResult<String> {
    // In WSL-only mode the desktop host runs the primary and holds its bootstrap secret.
    if wsl_primary.0.load(Ordering::SeqCst) {
        let token = host.call("shell.primaryBearerToken", Value::Null).await?;
        return token
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| "The WSL server sent no session.".to_string());
    }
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

/// A catalog saved with an SSH tunnel claim keeps that tunnel; the host tracks the claim.
#[tauri::command]
pub async fn connection_catalog_set(
    storage: State<'_, Storage>,
    host: State<'_, Arc<Host>>,
    catalog: String,
    ssh_tunnel_claim: Option<String>,
) -> CommandResult<bool> {
    match ssh_tunnel_claim {
        Some(claim) => Ok(host
            .call(
                "connectionCatalog.saveWithClaim",
                json!({ "catalog": catalog, "claim": claim }),
            )
            .await?
            .as_bool()
            .unwrap_or(false)),
        None => storage
            .write_connection_catalog(&catalog)
            .map(|()| true)
            .map_err(message),
    }
}

/// Relays a bridge call to the desktop host; only the methods meant for the page get through.
#[tauri::command]
pub async fn host_call(
    host: State<'_, Arc<Host>>,
    method: String,
    params: Option<Value>,
) -> CommandResult<Value> {
    if !PAGE_METHODS.contains(&method.as_str()) {
        return Err(format!("Unknown desktop method {method}."));
    }
    host.call(&method, params.unwrap_or(Value::Null)).await
}

const READ_MEDIA_MAX_BYTES: usize = 256 * 1024 * 1024;

/// Reads http(s) media outside the page's CORS and CSP, so Save and Copy work for media the page
/// can show but not fetch. The body follows a length-prefixed JSON head with status and type.
#[tauri::command]
pub async fn read_media(url: String) -> CommandResult<tauri::ipc::Response> {
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://")) {
        return Err("Only web media can be read.".to_string());
    }
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(120))
        .build()
        .map_err(message)?;
    let mut response = client.get(&url).send().await.map_err(message)?;
    let status = response.status().as_u16();
    let mime_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let mut body = Vec::new();
    let mut status_out = status;
    if response.status().is_success() {
        while let Some(chunk) = response.chunk().await.map_err(message)? {
            if body.len() + chunk.len() > READ_MEDIA_MAX_BYTES {
                body.clear();
                status_out = 413;
                break;
            }
            body.extend_from_slice(&chunk);
        }
    }
    let head = json!({ "status": status_out, "mimeType": mime_type }).to_string();
    let mut out = Vec::with_capacity(4 + head.len() + body.len());
    out.extend_from_slice(&(head.len() as u32).to_be_bytes());
    out.extend_from_slice(head.as_bytes());
    out.extend_from_slice(&body);
    Ok(tauri::ipc::Response::new(out))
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

/// Larger files are reported with empty text.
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

/// A label Tauri accepts, the same for the same screen so it opens once.
fn screen_label(path: &str) -> String {
    let id: String = path
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    format!("{}{id}", crate::SCREEN_WINDOW_PREFIX)
}

/// Shows a machine's screen in a window of its own. `path` is the app's route for it. Async,
/// because building a window in a synchronous command deadlocks on Windows.
#[tauri::command]
pub async fn open_screen_window(
    window: WebviewWindow,
    screens: State<'_, crate::ScreenWindows>,
    path: String,
    title: String,
) -> CommandResult<()> {
    if !path.starts_with("/screen/") {
        return Err(format!("Not a screen: {path}"));
    }
    let app = window.app_handle();
    let label = screen_label(&path);
    if let Some(open) = app.get_webview_window(&label) {
        crate::reveal(&open);
        return Ok(());
    }
    let mut url = window.url().map_err(message)?;
    url.set_fragment(Some(&path));
    let origins = screens.app_origins.clone();
    let screen = WebviewWindowBuilder::new(app, &label, WebviewUrl::External(url))
        .title(title)
        .inner_size(1280.0, 800.0)
        .min_inner_size(480.0, 320.0)
        .decorations(!crate::FRAMELESS)
        .shadow(true)
        .zoom_hotkeys_enabled(false)
        .initialization_script(screens.script.clone())
        .on_navigation(move |url| origins.contains(&url.origin().ascii_serialization()))
        .on_new_window(|_, _| NewWindowResponse::Deny)
        .build()
        .map_err(message)?;
    screen.set_focus().map_err(message)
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
        "conceal" => {
            conceal(&window);
            Ok(())
        }
        _ => return Err(format!("Unknown window action: {action}")),
    }
    .map_err(message)
}

/// Makes the window invisible while it keeps the keyboard focus, so a held quit shortcut's key
/// repeats cannot reach the program behind it before the app exits.
fn conceal(window: &WebviewWindow) {
    let _ = window.set_fullscreen(false);
    #[cfg(windows)]
    if let Ok(hwnd) = window.hwnd() {
        use windows::Win32::Foundation::{COLORREF, HWND};
        use windows::Win32::UI::WindowsAndMessaging::{
            GetWindowLongPtrW, SetLayeredWindowAttributes, SetWindowLongPtrW, GWL_EXSTYLE,
            LWA_ALPHA, WS_EX_LAYERED,
        };
        let hwnd = HWND(hwnd.0);
        // SAFETY: the window belongs to this process and outlives the calls.
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | WS_EX_LAYERED.0 as isize);
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 0, LWA_ALPHA);
        }
    }
}

/// Zooms the page in, out or back to its actual size, and keeps the factor for the next launch.
#[tauri::command]
pub fn window_zoom(
    app: AppHandle,
    window: WebviewWindow,
    storage: State<'_, Storage>,
    direction: String,
) -> CommandResult<f64> {
    let current = storage.read_window_zoom();
    let next = webview::zoom_step(current, &direction)
        .ok_or_else(|| format!("Unknown zoom direction: {direction}"))?;
    window.set_zoom(next).map_err(message)?;
    storage.write_window_zoom(next);
    let _ = app.emit_to(crate::MAIN_WINDOW, webview::ZOOM_EVENT, next);
    Ok(next)
}

#[tauri::command]
pub fn app_quit(app: AppHandle) {
    app.exit(0);
}

/// Starts an OS drag of a file on this computer, only for an
/// absolute path that exists and can be read, in the environment the local server reports as
/// this computer's.
#[tauri::command]
pub async fn start_file_drag(
    window: WebviewWindow,
    host: State<'_, Arc<Host>>,
    environment_id: String,
    path: String,
) -> CommandResult<bool> {
    let host_environment_id = host
        .call("localEnvironments.hostEnvironmentId", Value::Null)
        .await
        .ok()
        .and_then(|id| id.as_str().map(str::to_string));
    if host_environment_id.as_deref() != Some(environment_id.as_str()) {
        return Ok(false);
    }
    let path = PathBuf::from(path);
    if !file_drag::draggable(&path) {
        return Ok(false);
    }
    file_drag::start(window, path).await
}

#[tauri::command]
pub fn notification_show(
    app: AppHandle,
    id: String,
    title: String,
    body: String,
    silent: bool,
    require_interaction: bool,
) -> CommandResult<()> {
    notifications::show(
        &app,
        &notifications::Toast {
            id: &id,
            title: &title,
            body: &body,
            silent,
            require_interaction,
        },
    )
}

#[tauri::command]
pub fn notification_close(app: AppHandle, id: String) {
    notifications::close(&app, &id);
}

#[derive(Serialize)]
pub struct WindowState {
    maximized: bool,
    fullscreen: bool,
    /// The page's zoom; the bridge's injected one is out of date after a reload.
    zoom: f64,
}

#[tauri::command]
pub fn window_state(window: WebviewWindow, storage: State<'_, Storage>) -> WindowState {
    WindowState {
        maximized: window.is_maximized().unwrap_or(false),
        fullscreen: window.is_fullscreen().unwrap_or(false),
        zoom: storage.read_window_zoom(),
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

/// App links queue until the page says it listens.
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

/// `minimum_version` is a track switch's checked release; nothing older is offered after it.
#[tauri::command]
pub async fn update_set_channel(
    app: AppHandle,
    updates: State<'_, Updates>,
    channel: String,
    minimum_version: Option<String>,
) -> CommandResult<UpdateState> {
    let channel = Channel::parse(&channel).ok_or("Unknown update channel.")?;
    updates.set_channel(&app, channel, minimum_version).await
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
