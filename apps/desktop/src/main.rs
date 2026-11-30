//! DevBench's native desktop app: agent sessions that run in devbenchd, shown in GPUI.

// Release builds start without a console window.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod activity;
mod app;
mod assets;
mod brief;
mod changes;
mod daemon;
mod files;
mod identity;
mod issues;
mod lanes;
mod limits;
mod machines;
mod new_session;
mod palette;
mod ports;
mod providers;
mod pulls;
mod screen;
mod servers;
mod settings;
mod sidebar;
mod terminal;
mod theme;
mod timing;
mod update;
mod usage;

use gpui_kit::component::TitleBar;
use gpui_kit::*;

/// The app's identity towards the system (on Windows its AppUserModelID).
const APP_ID: &str = "io.github.devbench.app";

fn main() {
    // `devbench-app mcp`: the MCP server on stdio. Agents set up with the app's own path (the
    // Linux AppImage runs only this program) keep working.
    if std::env::args().nth(1).as_deref() == Some("mcp") {
        if let Err(e) = devbench_mcp::run() {
            eprintln!("devbench mcp: {e:#}");
            std::process::exit(1);
        }
        return;
    }
    timing::start();
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("devbench_app=info,warn")).init();

    // devbench-client runs on tokio; a small runtime of its own, alive as long as the app.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("devbench-io")
        .enable_all()
        .build()
        .expect("failed to start the I/O runtime");
    let handle = runtime.handle().clone();

    gpui_kit::application().with_assets(assets::Assets).run(move |cx| {
        // Before any window: the system shows notifications and the taskbar entry as DevBench.
        cx.set_app_identity(APP_ID, "DevBench");
        gpui_kit::init(cx);
        palette::bind_keys(cx);
        theme::load_fonts(cx);
        theme::apply(cx.window_appearance(), cx);

        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1200.), px(780.)), cx))),
            window_min_size: Some(size(px(640.), px(400.))),
            // The app draws its own title bar (see `app::Workspace::title_bar`); the title is
            // what the taskbar and Alt+Tab show.
            titlebar: Some(TitlebarOptions { title: Some("DevBench".into()), ..TitleBar::title_bar_options() }),
            ..TitleBar::window_options()
        };
        let daemon = cx.new(|cx| daemon::Daemon::new(handle.clone(), cx));
        let machines = cx.new(|cx| machines::Machines::new(handle.clone(), cx));
        gpui_kit::open_window(options, cx, |window, cx| {
            if timing::enabled() {
                // Runs once the first frame is on screen.
                window.on_next_frame(|_, _| {
                    log::info!(
                        "first frame {:.0} ms after the process started",
                        timing::since_launch().as_secs_f64() * 1000.
                    )
                });
            }
            cx.new(|cx| app::Workspace::new(daemon, machines, window, cx))
        })
        .expect("failed to open the main window");
        // The app is its window: closing it quits. Sessions go on in devbenchd.
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        cx.activate(true);
    });
    drop(runtime);
}
