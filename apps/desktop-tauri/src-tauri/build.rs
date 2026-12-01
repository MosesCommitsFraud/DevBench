use std::path::PathBuf;

/// Every command the bridge calls. Listing them makes Tauri require a permission for each,
/// which `BRIDGE_PERMISSIONS` in `src/lib.rs` grants to the app's own origin only.
const COMMANDS: &[&str] = &[
    "local_bearer_token",
    "migration_progress",
    "client_settings_get",
    "client_settings_set",
    "connection_catalog_get",
    "connection_catalog_set",
    "pick_folder",
    "pick_file",
    "pick_theme_files",
    "open_external",
    "set_theme",
    "reveal_window",
    "window_control",
    "window_state",
    "set_notification_badge",
    "web_links_set_ready",
    "update_get_state",
    "update_check",
    "update_download",
    "update_install",
    "host_call",
    "read_media",
    "start_file_drag",
    "notification_show",
    "notification_close",
    "app_quit",
    "window_zoom",
];

fn main() {
    // `pnpm --filter @devbench/desktop-tauri build:bridge` writes the bridge the window injects.
    let bridge = PathBuf::from("../dist/bridge.js");
    println!("cargo:rerun-if-changed=../dist/bridge.js");
    let out =
        PathBuf::from(std::env::var("OUT_DIR").expect("cargo sets OUT_DIR")).join("bridge.js");
    let script = std::fs::read_to_string(&bridge).unwrap_or_else(|_| {
        println!("cargo:warning=dist/bridge.js is missing; build it with `pnpm --filter @devbench/desktop-tauri build:bridge`.");
        "console.error('The DevBench desktop bridge was not built.');".to_string()
    });
    std::fs::write(out, script).expect("OUT_DIR is writable");

    tauri_build::try_build(
        tauri_build::Attributes::new()
            .app_manifest(tauri_build::AppManifest::new().commands(COMMANDS)),
    )
    .expect("tauri-build failed");
}
