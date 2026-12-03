//! The DevBench desktop shell: starts the local server, shows the web app in one window and
//! gives it `window.desktopBridge`.

mod backend;
mod commands;
mod file_drag;
mod home;
mod host;
mod host_channel;
#[cfg(windows)]
mod job;
mod notifications;
mod power;
mod startup;
mod static_site;
mod storage;
mod updates;
mod webview;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use serde_json::json;
use tauri::ipc::CapabilityBuilder;
use tauri::webview::{NewWindowResponse, PageLoadEvent, PermissionKind, PermissionResponse};
use tauri::window::Color;
use tauri::{
    App, AppHandle, Manager, RunEvent, Theme, Url, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    WindowEvent,
};
use tauri_plugin_deep_link::DeepLinkExt;
use tauri_plugin_opener::OpenerExt;
use tauri_plugin_window_state::{StateFlags, WindowExt};

use backend::{Backend, LaunchSpec, ServerExposure};
use commands::WebLinks;
use host::{Host, HostLaunch};
use host_channel::HostChannel;
use startup::{
    Startup, WslPrimaryMode, RECOVERY_ACTION_ORIGIN, WINDOWS_PRIMARY_ENV,
    WITHOUT_LOCAL_ENVIRONMENT_ENV,
};
use storage::Storage;
use updates::{Channel, Updates};

pub(crate) const MAIN_WINDOW: &str = "main";
/// Windows that show one machine's screen, opened by `open_screen_window`.
pub(crate) const SCREEN_WINDOW_PREFIX: &str = "screen-";

/// What a screen window's page needs: the bridge without the main window's chrome and shortcuts.
pub(crate) struct ScreenWindows {
    pub script: String,
    pub app_origins: Vec<String>,
}
const APP_SCHEME: &str = "devbench";
const SPLASH_PAGE: &str = include_str!("../../splash/index.html");
/// Matches `WSL_RUNTIME_ARCHIVE_NAME` in `@devbench/desktop-core/DesktopWslLaunch`.
const WSL_RUNTIME_ARCHIVE: &str = "wsl-runtime.tar.gz";
const BRIDGE_SCRIPT: &str = include_str!(concat!(env!("OUT_DIR"), "/bridge.js"));
const SPLASH_SCRIPT: &str = include_str!(concat!(env!("OUT_DIR"), "/splash.js"));
const IS_DEV: bool = cfg!(debug_assertions);
/// What the app's own page may call. Granted at startup to exactly the origin the window loads,
/// because the server's port is only known then; see `bridge_capability`.
const BRIDGE_PERMISSIONS: &[&str] = &[
    "core:event:allow-listen",
    "core:event:allow-unlisten",
    "allow-local-bearer-token",
    "allow-migration-progress",
    "allow-client-settings-get",
    "allow-client-settings-set",
    "allow-connection-catalog-get",
    "allow-connection-catalog-set",
    "allow-pick-folder",
    "allow-pick-file",
    "allow-pick-theme-files",
    "allow-open-external",
    "allow-set-theme",
    "allow-reveal-window",
    "allow-window-control",
    "allow-window-state",
    "allow-open-screen-window",
    "allow-set-notification-badge",
    "allow-web-links-set-ready",
    "allow-update-get-state",
    "allow-update-check",
    "allow-update-download",
    "allow-update-install",
    "allow-host-call",
    "allow-read-media",
    "allow-start-file-drag",
    "allow-notification-show",
    "allow-notification-close",
    "allow-app-quit",
    "allow-window-zoom",
    "allow-update-set-channel",
];
/// How long the server waits for the desktop host to say how it listens, when the settings ask
/// for more than loopback. Without an answer it stays on loopback.
const HOST_START_TIMEOUT: Duration = Duration::from_secs(30);
/// Frameless on Windows: the app draws its own title bar.
pub(crate) const FRAMELESS: bool = cfg!(windows);

/// Whether a window has a frame is the app's choice, not something to restore.
fn restored_window_state() -> StateFlags {
    StateFlags::all() - StateFlags::DECORATIONS
}

fn explicit_home() -> Option<PathBuf> {
    std::env::var("DEVBENCH_HOME")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// Development runs the server from source; packaged builds run the bundled CLI runtime.
fn launch_spec(app: &App, state_dir: &Path, dev_url: Option<&Url>) -> LaunchSpec {
    let mut env = Vec::new();
    if IS_DEV {
        let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let repo_root = dunce_canonicalize(repo_root);
        let node = std::env::var("DEVBENCH_TAURI_NODE").unwrap_or_else(|_| "node".to_string());
        let entry = std::env::var("DEVBENCH_TAURI_SERVER_ENTRY")
            .map(PathBuf::from)
            .unwrap_or_else(|_| repo_root.join("apps/server/src/bin.ts"));
        if let Some(url) = dev_url {
            // The server then allows the Vite origin and keeps dev state apart.
            env.push(("VITE_DEV_SERVER_URL".to_string(), url.to_string()));
        }
        return LaunchSpec {
            program: PathBuf::from(node),
            args: vec![
                entry.to_string_lossy().into_owned(),
                "--bootstrap-fd".to_string(),
                "0".to_string(),
            ],
            cwd: repo_root,
            env,
            log_file: None,
        };
    }
    let resources = app
        .path()
        .resource_dir()
        .unwrap_or_else(|_| PathBuf::from("."));
    let executable = if cfg!(windows) {
        "devbench.exe"
    } else {
        "devbench"
    };
    LaunchSpec {
        program: resources.join("server").join(executable),
        args: vec!["--bootstrap-fd".to_string(), "0".to_string()],
        cwd: app.path().home_dir().unwrap_or_else(|_| PathBuf::from(".")),
        env,
        log_file: Some(state_dir.join("logs").join("desktop-server.log")),
    }
}

/// The Linux runtime the WSL backend installs into the distro: bundled with packaged builds, and
/// staged by `pnpm build:tauri` for development, which otherwise runs the mounted server tree.
fn wsl_runtime_archive(resources: &Path) -> Option<PathBuf> {
    let archive = resources.join(WSL_RUNTIME_ARCHIVE);
    archive.is_file().then_some(archive)
}

/// The desktop host is the server executable's `__desktop-host` command, from source in development.
fn host_launch(app: &App, state_dir: &Path, dev_url: Option<&Url>) -> HostLaunch {
    let version = app.package_info().version.to_string();
    let mut env = vec![("DEVBENCH_DESKTOP_HOST_APP_VERSION".to_string(), version)];
    let remove_env = vec![
        "VITE_DEV_SERVER_URL".to_string(),
        "DEVBENCH_DESKTOP_HOST_PACKAGED".to_string(),
        "DEVBENCH_DESKTOP_HOST_WSL_RUNTIME".to_string(),
    ];
    if IS_DEV {
        let repo_root =
            dunce_canonicalize(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.."));
        if let Some(archive) = wsl_runtime_archive(&repo_root.join("apps/desktop/resources")) {
            env.push((
                "DEVBENCH_DESKTOP_HOST_WSL_RUNTIME".to_string(),
                archive.to_string_lossy().into_owned(),
            ));
        }
        let node = std::env::var("DEVBENCH_TAURI_NODE").unwrap_or_else(|_| "node".to_string());
        let entry = std::env::var("DEVBENCH_TAURI_SERVER_ENTRY")
            .map(PathBuf::from)
            .unwrap_or_else(|_| repo_root.join("apps/server/src/bin.ts"));
        if let Some(url) = dev_url {
            // Development state lives apart, as it does for the server.
            env.push(("VITE_DEV_SERVER_URL".to_string(), url.to_string()));
        }
        return HostLaunch {
            program: PathBuf::from(node),
            args: vec![
                entry.to_string_lossy().into_owned(),
                "__desktop-host".to_string(),
            ],
            cwd: repo_root,
            env,
            remove_env,
            log_file: None,
        };
    }
    env.push((
        "DEVBENCH_DESKTOP_HOST_PACKAGED".to_string(),
        "1".to_string(),
    ));
    let resources = app
        .path()
        .resource_dir()
        .unwrap_or_else(|_| PathBuf::from("."));
    if let Some(archive) = wsl_runtime_archive(&resources) {
        env.push((
            "DEVBENCH_DESKTOP_HOST_WSL_RUNTIME".to_string(),
            archive.to_string_lossy().into_owned(),
        ));
    }
    let executable = if cfg!(windows) {
        "devbench.exe"
    } else {
        "devbench"
    };
    HostLaunch {
        program: resources.join("server").join(executable),
        args: vec!["__desktop-host".to_string()],
        cwd: app.path().home_dir().unwrap_or_else(|_| PathBuf::from(".")),
        env,
        remove_env,
        log_file: Some(state_dir.join("logs").join("desktop-host.log")),
    }
}

/// `canonicalize` on Windows returns a `\\?\` path, which Node does not accept as an entry.
fn dunce_canonicalize(path: PathBuf) -> PathBuf {
    let Ok(canonical) = path.canonicalize() else {
        return path;
    };
    let text = canonical.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC") => PathBuf::from(rest),
        _ => canonical,
    }
}

fn origin_of(url: &Url) -> String {
    url.origin().ascii_serialization()
}

/// Tauri checks each call against the Origin of the calling frame, and on Windows its scripts
/// also run in subframes. A wildcard loopback grant would let a page from any other local port,
/// framed inside the app (a project's dev server, an MCP app), read the session token. So the
/// commands are granted to the one origin the window loads: the Vite server in development (Tauri
/// treats the dev URL as local) or the server's own origin in packaged builds. The server keeps
/// its port across restarts; if the port is lost, the server fails and no new origin is granted.
fn bridge_capability(server_origin: &str) -> CapabilityBuilder {
    let capability = CapabilityBuilder::new("main")
        .window(MAIN_WINDOW)
        .window(format!("{SCREEN_WINDOW_PREFIX}*"));
    let capability = if IS_DEV {
        capability.local(true)
    } else {
        capability.local(false).remote(server_origin.to_string())
    };
    BRIDGE_PERMISSIONS
        .iter()
        .fold(capability, |capability, permission| {
            capability.permission(*permission)
        })
}

/// WebView2 asks the person before a page reads the clipboard, and the app reads it for its own
/// paste actions (the terminal, the edit menu). The handler is not told which frame asks, but
/// Chromium keeps clipboard reads from cross-origin frames unless the parent delegates them,
/// which the app never does; so a read while the window shows the app's origin is the app's.
fn clipboard_read_permission(
    app_origins: &[String],
    page: Option<&Url>,
    kind: PermissionKind,
) -> PermissionResponse {
    match (kind, page) {
        (PermissionKind::ClipboardRead, Some(page)) if app_origins.contains(&origin_of(page)) => {
            PermissionResponse::Allow
        }
        _ => PermissionResponse::Default,
    }
}

fn bridge_script(
    app: &App,
    backend: &Backend,
    app_origins: &[String],
    local_environment_enabled: bool,
    wsl_primary: bool,
    zoom_factor: f64,
    screen_window: bool,
) -> String {
    let version = app.package_info().version.to_string();
    let stage = if IS_DEV {
        "Dev"
    } else if version.contains("-nightly.") {
        "Nightly"
    } else {
        "Beta"
    };
    let languages: Vec<String> = sys_locale::get_locales().collect();
    let locale = sys_locale::get_locale().or_else(|| languages.first().cloned());
    let platform = match std::env::consts::OS {
        "windows" => "win32",
        "macos" => "darwin",
        other => other,
    };
    let config = json!({
        "platform": platform,
        "appOrigins": app_origins,
        "branding": {
            "baseName": "DevBench",
            "stageLabel": stage,
            "displayName": format!("DevBench ({stage})"),
        },
        "systemLocale": locale,
        "preferredLanguages": languages,
        "localEnvironment": {
            "id": "primary",
            "label": if cfg!(windows) { "Windows" } else { "Local environment" },
            "httpBaseUrl": backend.http_base_url(),
            "wsBaseUrl": backend.ws_base_url(),
        },
        "frameless": FRAMELESS,
        "screenWindow": screen_window,
        "localEnvironmentEnabled": local_environment_enabled,
        "wslPrimaryRequested": wsl_primary,
        "zoomFactor": zoom_factor,
    });
    let origins = serde_json::to_string(app_origins).unwrap_or_else(|_| "[]".to_string());
    // Windows runs initialization scripts in subframes too; only the app's own top-level page
    // gets the configuration and the bridge.
    format!(
        "if (window.top === window && {origins}.includes(window.location.origin)) {{\n\
         window.__DEVBENCH_DESKTOP__ = {config};\n{BRIDGE_SCRIPT}\n}}"
    )
}

pub(crate) fn reveal(window: &WebviewWindow) {
    let _ = window.show();
    let _ = window.unminimize();
    let _ = window.set_focus();
}

fn route_link(app: &AppHandle, url: &str) {
    let lower = url.to_ascii_lowercase();
    if lower.starts_with(&format!("{APP_SCHEME}:")) || commands::is_external_url(url) {
        app.state::<WebLinks>().receive(app, url.to_string());
    }
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        reveal(&window);
    }
}

fn updater_configured(app: &App) -> bool {
    app.config()
        .plugins
        .0
        .get("updater")
        .and_then(|updater| updater.get("pubkey"))
        .and_then(|key| key.as_str())
        .is_some_and(|key| !key.is_empty())
}

/// The stable feed from the configuration; the nightly feed is found beside it.
fn updater_endpoints(app: &App) -> Vec<Url> {
    app.config()
        .plugins
        .0
        .get("updater")
        .and_then(|updater| updater.get("endpoints"))
        .and_then(|endpoints| endpoints.as_array())
        .map(|endpoints| {
            endpoints
                .iter()
                .filter_map(|endpoint| endpoint.as_str())
                .filter_map(|endpoint| Url::parse(endpoint).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// The splash page's own script: only in the top-level page, never in the app's origins.
fn splash_script(app_origins: &[String]) -> String {
    let origins = serde_json::to_string(app_origins).unwrap_or_else(|_| "[]".to_string());
    format!(
        "if (window.top === window && !{origins}.includes(window.location.origin)) {{\n{SPLASH_SCRIPT}\n}}"
    )
}

fn setup(app: &mut App) -> Result<(), Box<dyn std::error::Error>> {
    let explicit_home = explicit_home();
    let home = explicit_home.clone().unwrap_or_else(|| {
        app.path()
            .home_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(".devbench")
    });
    // Same layout as the server: dev state stays out of `userdata`.
    let state_dir = home.join(if IS_DEV && explicit_home.is_none() {
        "dev"
    } else {
        "userdata"
    });
    let storage = Storage::new(state_dir);
    let mut startup = storage.read_startup_settings();
    // Choices on the recovery screens hold for one launch.
    if take_flag(WITHOUT_LOCAL_ENVIRONMENT_ENV) {
        startup.local_environment_enabled = false;
    }
    let wsl_primary =
        startup.local_environment_enabled && startup.wsl_only && !take_flag(WINDOWS_PRIMARY_ENV);
    if startup.local_environment_enabled {
        // Before the port is chosen: a server a crashed run left behind holds the app's port.
        for pid in home::recover_previous_backend(storage.state_dir()) {
            eprintln!(
                "[desktop] Stopped the DevBench server a previous run left running (PID {pid})."
            );
        }
    }
    let zoom_factor = storage.read_window_zoom();
    let port = backend::choose_port(storage.read_port())
        .ok_or("No free port is left for the DevBench server.")?;
    storage.write_port(port);

    let dev_url = if IS_DEV {
        app.config().build.dev_url.clone()
    } else {
        None
    };
    let spec = launch_spec(app, storage.state_dir(), dev_url.as_ref());
    let desktop_host = Host::new(
        host_launch(app, storage.state_dir(), dev_url.as_ref()),
        port,
    );
    let host_channel = HostChannel::new(app.handle().clone());
    let backend = Backend::new(
        spec,
        port,
        home,
        storage.state_dir().to_path_buf(),
        Some(host_channel),
    );
    let server_url = Url::parse(&backend.http_base_url())?;
    let mut app_origins = vec![origin_of(&server_url)];
    if let Some(url) = dev_url.as_ref() {
        app_origins.push(origin_of(url));
    }

    let updater_enabled = !IS_DEV && updater_configured(app);
    let version = app.package_info().version.clone();
    let update_channel = startup
        .update_channel
        .as_deref()
        .and_then(Channel::parse)
        .unwrap_or_else(|| Channel::of(&version));
    let system_locales: Vec<String> = sys_locale::get_locales().collect();
    let startup_screens = Startup::new(
        storage.read_language(),
        system_locales,
        version.to_string(),
        storage.state_dir().to_path_buf(),
        wsl_primary,
    );
    app.manage(startup_screens.clone());
    app.manage(WslPrimaryMode::default());
    app.manage(desktop_host.clone());
    tauri::async_runtime::spawn(desktop_host.clone().supervise(app.handle().clone()));
    app.manage(storage);
    app.manage(Updates::new(
        version.to_string(),
        updater_enabled,
        update_channel,
        updater_endpoints(app),
    ));
    app.manage(WebLinks::default());
    app.manage(backend.clone());
    let static_site = if wsl_primary {
        // The desktop host decides once it answers; see `start_wsl_primary`.
        None
    } else if startup.local_environment_enabled {
        start_backend(&backend, &desktop_host, port, startup.wider_than_loopback);
        None
    } else {
        backend.disable();
        tauri::async_runtime::spawn(desktop_host_start(desktop_host.clone(), port));
        // Without a server, packaged builds serve the web app themselves on the same origin.
        (!IS_DEV)
            .then(|| static_site::bind(port).map(|listener| (listener, bundled_client(app))))
            .transpose()?
    };

    app.add_capability(bridge_capability(&origin_of(&server_url)))?;
    let window_script = |screen_window| {
        bridge_script(
            app,
            &backend,
            &app_origins,
            startup.local_environment_enabled,
            wsl_primary,
            zoom_factor,
            screen_window,
        )
    };
    let script = window_script(false);
    app.manage(ScreenWindows {
        script: window_script(true),
        app_origins: app_origins.clone(),
    });
    let splash = splash_script(&app_origins);
    let clipboard_origins = app_origins.clone();
    let message_origins = app_origins.clone();
    let allowed_origins = app_origins;
    let opener = app.handle().clone();
    let recovery = startup_screens.clone();
    let popup_opener = app.handle().clone();
    // The app's first requests need a ready server, so the window waits on a local page first.
    // Development has no bundled pages (the dev URL replaces them), so it inlines the same one.
    let start_url = if IS_DEV {
        WebviewUrl::External(Url::parse(&format!(
            "data:text/html;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(SPLASH_PAGE)
        ))?)
    } else {
        WebviewUrl::App("index.html".into())
    };
    let app_url = dev_url.clone().unwrap_or_else(|| server_url.clone());
    let window = WebviewWindowBuilder::new(app, MAIN_WINDOW, start_url)
        .title("DevBench")
        .inner_size(1280.0, 820.0)
        .min_inner_size(760.0, 520.0)
        .decorations(!FRAMELESS)
        .shadow(true)
        .visible(false)
        .disable_drag_drop_handler()
        // The bridge zooms in half Chromium zoom levels and keeps the factor; WebView2's own zoom keys
        // change a temporary zoom that a reload drops.
        .zoom_hotkeys_enabled(false)
        .initialization_script(script)
        .initialization_script(splash)
        .on_navigation(move |url| {
            if origin_of(url) == RECOVERY_ACTION_ORIGIN {
                recovery.handle_action(&opener, url);
                return false;
            }
            if allowed_origins.contains(&origin_of(url))
                || matches!(url.scheme(), "tauri" | "about" | "data" | "blob")
                || url.host_str() == Some("tauri.localhost")
            {
                return true;
            }
            if commands::is_external_url(url.as_str()) {
                let _ = opener.opener().open_url(url.as_str(), None::<&str>);
            }
            false
        })
        .on_permission_request(move |webview, kind| {
            clipboard_read_permission(&clipboard_origins, webview.url().ok().as_ref(), kind)
        })
        .on_new_window(move |url, _features| {
            if commands::is_external_url(url.as_str()) {
                let _ = popup_opener.opener().open_url(url.as_str(), None::<&str>);
            }
            NewWindowResponse::Deny
        })
        .build()?;
    let dark = window
        .theme()
        .map(|theme| theme == Theme::Dark)
        .unwrap_or(true);
    let background = if dark {
        Color(0, 0, 0, 255)
    } else {
        Color(255, 255, 255, 255)
    };
    let _ = window.set_background_color(Some(background));
    if zoom_factor != 1.0 {
        let _ = window.set_zoom(zoom_factor);
    }
    webview::install(app.handle(), &window, message_origins)?;
    let _ = window.restore_state(restored_window_state());
    window.show()?;

    if !startup.local_environment_enabled {
        if let Some((listener, client)) = static_site {
            tauri::async_runtime::spawn(async move {
                if let Err(error) = static_site::serve(listener, client).await {
                    eprintln!("[desktop] Could not serve the app: {error}");
                }
            });
        }
        startup_screens.open_app(app.handle(), app_url);
        return finish_setup(app, updater_enabled);
    }

    if wsl_primary {
        let client = (!IS_DEV).then(|| bundled_client(app));
        tauri::async_runtime::spawn(start_wsl_primary(
            app.handle().clone(),
            desktop_host,
            backend,
            port,
            app_url,
            client,
        ));
        return finish_setup(app, updater_enabled);
    }

    startup_screens.watch(app.handle().clone(), backend, app_url);

    finish_setup(app, updater_enabled)
}

/// Reads and clears a one-launch flag the recovery screens set before a relaunch.
fn take_flag(name: &str) -> bool {
    let set = std::env::var(name).as_deref() == Ok("1");
    if set {
        std::env::remove_var(name);
    }
    set
}

/// The web app the server executable carries, which the shell serves when no Windows server runs.
fn bundled_client(app: &App) -> PathBuf {
    app.path()
        .resource_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("server")
        .join("client")
}

/// WSL-only mode: the desktop host runs the primary server inside WSL, and the page keeps the
/// shell's origin, served by the shell itself in packaged builds, so its grant and storage stay.
/// When WSL is gone or the setting changed, the Windows server starts as usual.
async fn start_wsl_primary(
    app: AppHandle,
    desktop_host: Arc<Host>,
    backend: Arc<Backend>,
    port: u16,
    app_url: Url,
    client: Option<PathBuf>,
) {
    let startup = app.state::<Arc<Startup>>().inner().clone();
    let started = tokio::time::timeout(
        HOST_START_TIMEOUT,
        desktop_host.call("shell.start", json!({ "port": port, "wslPrimary": true })),
    )
    .await;
    let config = match started {
        Ok(Ok(config)) => config,
        Ok(Err(error)) => {
            eprintln!("[desktop] The desktop helper did not start: {error}");
            serde_json::Value::Null
        }
        Err(_) => {
            eprintln!("[desktop] The desktop helper did not answer in time.");
            serde_json::Value::Null
        }
    };
    if config["wslPrimary"] == true {
        app.state::<WslPrimaryMode>()
            .0
            .store(true, std::sync::atomic::Ordering::SeqCst);
        backend.disable();
        if let Some(client) = client {
            match static_site::bind(port) {
                Ok(listener) => {
                    tauri::async_runtime::spawn(async move {
                        if let Err(error) = static_site::serve(listener, client).await {
                            eprintln!("[desktop] Could not serve the app: {error}");
                        }
                    });
                }
                Err(error) => eprintln!("[desktop] Could not serve the app: {error}"),
            }
        }
        startup.follow_wsl_primary(&app, app_url);
        // It may have reported before the shell followed it.
        if let Ok(state) = desktop_host
            .call("shell.wslPrimaryState", serde_json::Value::Null)
            .await
        {
            startup.wsl_primary_changed(&app, &state);
        }
        return;
    }
    eprintln!("[desktop] WSL is not available; the server runs on Windows for this launch.");
    startup.show_starting(&app, false);
    backend.set_exposure(serde_json::from_value(config).unwrap_or_default());
    startup.watch(app.clone(), backend.clone(), app_url);
    backend.supervise().await;
}

/// Hands the desktop host the server's port and returns how the server should listen.
async fn desktop_host_start(desktop_host: Arc<Host>, port: u16) -> Option<ServerExposure> {
    let started = tokio::time::timeout(
        HOST_START_TIMEOUT,
        desktop_host.call("shell.start", json!({ "port": port })),
    )
    .await;
    match started {
        Ok(Ok(config)) => serde_json::from_value(config).ok(),
        Ok(Err(error)) => {
            eprintln!("[desktop] The desktop helper did not start: {error}");
            None
        }
        Err(_) => {
            eprintln!("[desktop] The desktop helper did not answer in time.");
            None
        }
    }
}

/// A loopback server starts at once; network access or Tailscale Serve waits for the host,
/// which applies the managed policy and finds a network address before anything listens wider.
fn start_backend(backend: &Arc<Backend>, desktop_host: &Arc<Host>, port: u16, wider: bool) {
    if !wider {
        tauri::async_runtime::spawn(backend.clone().supervise());
    }
    let backend = backend.clone();
    let desktop_host = desktop_host.clone();
    tauri::async_runtime::spawn(async move {
        let exposure = desktop_host_start(desktop_host, port).await;
        if wider {
            backend.set_exposure(exposure.unwrap_or_default());
            backend.supervise().await;
        } else if let Some(exposure) = exposure.filter(|e| *e != ServerExposure::default()) {
            backend.restart_with(exposure);
        }
    });
}

fn finish_setup(app: &mut App, updater_enabled: bool) -> Result<(), Box<dyn std::error::Error>> {
    if updater_enabled {
        let handle = app.handle().clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_secs(15)).await;
            let _ = handle.state::<Updates>().check(&handle).await;
        });
    }

    let link_handle = app.handle().clone();
    app.deep_link().on_open_url(move |event| {
        for url in event.urls() {
            route_link(&link_handle, url.as_str());
        }
    });
    if let Ok(Some(urls)) = app.deep_link().get_current() {
        for url in urls {
            route_link(app.handle(), url.as_str());
        }
    }
    Ok(())
}

pub fn run() {
    // reqwest is built without a TLS provider (the updater picks ring); install it before any client.
    let _ = rustls::crypto::ring::default_provider().install_default();
    let app = tauri::Builder::default()
        // Registered first so a second launch hands over before anything else starts.
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            let links: Vec<&String> = argv
                .iter()
                .skip(1)
                .filter(|arg| {
                    arg.to_ascii_lowercase()
                        .starts_with(&format!("{APP_SCHEME}:"))
                })
                .collect();
            for link in &links {
                route_link(app, link);
            }
            if links.is_empty() {
                if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
                    reveal(&window);
                }
            }
        }))
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(
            tauri_plugin_window_state::Builder::new()
                .with_state_flags(restored_window_state())
                .skip_initial_state(MAIN_WINDOW)
                .build(),
        )
        .invoke_handler(tauri::generate_handler![
            commands::local_bearer_token,
            commands::migration_progress,
            commands::client_settings_get,
            commands::client_settings_set,
            commands::connection_catalog_get,
            commands::connection_catalog_set,
            commands::pick_folder,
            commands::pick_file,
            commands::pick_theme_files,
            commands::open_external,
            commands::set_theme,
            commands::reveal_window,
            commands::window_control,
            commands::window_state,
            commands::open_screen_window,
            commands::set_notification_badge,
            commands::web_links_set_ready,
            commands::update_get_state,
            commands::update_check,
            commands::update_download,
            commands::update_install,
            commands::host_call,
            commands::read_media,
            commands::start_file_drag,
            commands::notification_show,
            commands::notification_close,
            commands::app_quit,
            commands::window_zoom,
            commands::update_set_channel,
        ])
        .on_page_load(|webview, payload| {
            if webview.label() != MAIN_WINDOW {
                return;
            }
            match payload.event() {
                // A reload or navigation ends the page's unsaved SSH tunnel claims.
                PageLoadEvent::Started => {
                    if let Some(desktop_host) = webview.app_handle().try_state::<Arc<Host>>() {
                        desktop_host.notify("shell.pageLoaded");
                    }
                }
                // The splash page draws what the shell last told it, which it may have missed.
                PageLoadEvent::Finished => {
                    if let Some(startup) = webview.app_handle().try_state::<Arc<Startup>>() {
                        startup.render(webview.app_handle());
                    }
                }
            }
        })
        .on_window_event(|window, event| {
            // The app ends with its main window, so the screens it opened go with it.
            if let (MAIN_WINDOW, WindowEvent::Destroyed) = (window.label(), event) {
                for (label, screen) in window.app_handle().webview_windows() {
                    if label.starts_with(SCREEN_WINDOW_PREFIX) {
                        let _ = screen.close();
                    }
                }
            }
            if let WindowEvent::Focused(true) = event {
                if let Some(webview) = window.app_handle().get_webview_window(window.label()) {
                    commands::clear_notification_badge(window.app_handle(), &webview);
                }
            }
        })
        .setup(setup)
        .build(tauri::generate_context!())
        .expect("the DevBench desktop shell could not start");

    app.run(|app, event| {
        if let RunEvent::Exit = event {
            let backend = app
                .try_state::<Arc<Backend>>()
                .map(|state| state.inner().clone());
            let desktop_host = app
                .try_state::<Arc<Host>>()
                .map(|state| state.inner().clone());
            tauri::async_runtime::block_on(async move {
                let stop_backend = async {
                    if let Some(backend) = backend {
                        backend.stop().await;
                    }
                };
                let stop_host = async {
                    if let Some(desktop_host) = desktop_host {
                        desktop_host.stop().await;
                    }
                };
                tokio::join!(stop_backend, stop_host);
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_app_origin_reads_the_clipboard_without_a_prompt() {
        let origins = vec!["http://127.0.0.1:3773".to_string()];
        let app = Url::parse("http://127.0.0.1:3773/#/thread").unwrap();
        let other = Url::parse("http://127.0.0.1:5173/").unwrap();
        assert_eq!(
            clipboard_read_permission(&origins, Some(&app), PermissionKind::ClipboardRead),
            PermissionResponse::Allow
        );
        assert_eq!(
            clipboard_read_permission(&origins, Some(&other), PermissionKind::ClipboardRead),
            PermissionResponse::Default
        );
        assert_eq!(
            clipboard_read_permission(&origins, Some(&app), PermissionKind::Camera),
            PermissionResponse::Default
        );
        assert_eq!(
            clipboard_read_permission(&origins, None, PermissionKind::ClipboardRead),
            PermissionResponse::Default
        );
    }
}
