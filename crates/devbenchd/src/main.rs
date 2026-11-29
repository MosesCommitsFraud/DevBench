//! `devbenchd`: DevBench's daemon. It keeps terminals and agent sessions running when no window
//! is open; the desktop app (and later the iPhone app) connect to it and show them.
//!
//! It listens only on a local socket the user alone can open (see `devbench_proto::endpoint`),
//! never on a network port. Machines reach it over SSH.
//!
//! Environment:
//! - `DEVBENCHD_ENDPOINT`: another pipe or socket (tests, a second daemon).
//! - `DEVBENCHD_DATA`: another folder for the database and the log.
//! - `DEVBENCHD_LOG`: `error`, `warn`, `info` (default), `debug`.

mod claude;
mod conn;
mod daemon;
mod guard;
mod hook;
mod listen;
mod log_file;
mod screen;
mod session;
mod store;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result};

/// Lines of scrollback each terminal keeps.
const SCROLLBACK: usize = 10_000;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None => match run() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("devbenchd: {e:#}");
                log::error!("{e:#}");
                ExitCode::FAILURE
            }
        },
        Some("--version") => {
            println!("devbenchd {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some("hook") => hook::run(args.get(1).map(String::as_str).unwrap_or("")),
        Some("--endpoint") => {
            println!("{}", devbench_proto::endpoint::default());
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprintln!(
                "devbenchd: unknown argument {other:?}\n\nUsage:\n  devbenchd                run the daemon\n  devbenchd hook <event>   report an agent hook (Claude Code runs this)\n  devbenchd --endpoint     print where it listens\n  devbenchd --version"
            );
            ExitCode::from(2)
        }
    }
}

fn data_dir() -> Result<PathBuf> {
    let dir = match std::env::var_os("DEVBENCHD_DATA") {
        Some(d) if !d.is_empty() => PathBuf::from(d),
        _ => dirs::data_local_dir().context("this system has no local data folder")?.join("devbenchd"),
    };
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    Ok(dir)
}

fn run() -> Result<()> {
    let data = data_dir()?;
    log_file::init(&data.join("devbenchd.log"));
    let endpoint = devbench_proto::endpoint::default();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    rt.block_on(async {
        let listener = listen::bind(&endpoint).await?;
        let store = store::Store::open(&data.join("sessions.db"))?;
        let daemon = daemon::Daemon::open(store, &data, SCROLLBACK)?;
        log::info!("devbenchd {} listening on {endpoint}", env!("CARGO_PKG_VERSION"));
        let result = tokio::select! {
            r = listener.serve(daemon.clone()) => r,
            _ = tokio::signal::ctrl_c() => {
                log::info!("stopping");
                Ok(())
            }
        };
        daemon.shutdown();
        result
    })
}
