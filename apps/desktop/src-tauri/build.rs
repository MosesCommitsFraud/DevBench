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
    "open_screen_window",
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
    "update_set_channel",
];

fn main() {
    // `pnpm --filter @devbench/desktop build:bridge` writes the scripts the window injects.
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("cargo sets OUT_DIR"));
    for (name, fallback) in [
        (
            "bridge.js",
            "console.error('The DevBench desktop bridge was not built.');",
        ),
        (
            "splash.js",
            "console.error('The DevBench startup page was not built.');",
        ),
    ] {
        let source = PathBuf::from("../dist").join(name);
        println!("cargo:rerun-if-changed=../dist/{name}");
        let script = std::fs::read_to_string(&source).unwrap_or_else(|_| {
            println!("cargo:warning=dist/{name} is missing; build it with `pnpm --filter @devbench/desktop build:bridge`.");
            fallback.to_string()
        });
        std::fs::write(out_dir.join(name), script).expect("OUT_DIR is writable");
    }

    tauri_build::try_build(
        tauri_build::Attributes::new()
            .app_manifest(tauri_build::AppManifest::new().commands(COMMANDS)),
    )
    .expect("tauri-build failed");
}
