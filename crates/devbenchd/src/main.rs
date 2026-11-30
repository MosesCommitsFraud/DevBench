//! `devbenchd`: DevBench's daemon. It keeps terminals and agent sessions running when no window
//! is open; the desktop app (and later the iPhone app) connect to it and show them.
//!
//! It listens only on a local socket the user alone can open (see `devbench_proto::endpoint`),
//! never on a network port. Machines reach it over SSH.
//!
//! Environment:
//! - `DEVBENCHD_ENDPOINT`: another pipe or socket (tests, a second daemon).
//! - `DEVBENCHD_DATA`: another folder for the database and the log. One daemon per folder: a
//!   second one on the same folder refuses to start, whatever its endpoint.
//! - `DEVBENCHD_LOG`: `error`, `warn`, `info` (default), `debug`.
//! - `DEVBENCHD_SANDBOX`: the sandbox root, where lanes' worktrees and repositories cloned for
//!   DevBench go (default: `sandbox` in the data folder).
//! - `DEVBENCHD_FAKE_GITHUB`: issues and pull requests in memory instead of GitHub (tests); the
//!   value may name a JSON file of issues and pull requests to start with (see run).
//! - `DEVBENCHD_OFFLINE=1`: no `git fetch` before a lane is made, no lookup of the agent
//!   programs' newest releases (tests).
//! - `DEVBENCHD_AGENT_HOME`: another home folder whose agent transcripts count for usage (tests).
//! - `DEVBENCHD_PROVIDERS_PATH`: the folders agent programs are looked for in, instead of the
//!   PATH (tests).
//!
//! On Windows it is a program without a console window, so starting it at login or from the app
//! opens none. Run from a terminal, it attaches to that terminal's console to print there.
//! PowerShell does not wait for such programs; pipe it to wait: `devbenchd --install | Out-Host`.
//! Claude Code's hooks are not affected: the shells and Node it runs them with always wait.

// No console window of its own on Windows (see attach_console for running it in a terminal).
#![cfg_attr(windows, windows_subsystem = "windows")]

mod agents;
mod capture;
mod changes;
mod claude;
mod cli;
mod conn;
mod daemon;
mod data_lock;
mod door;
mod egress;
mod environment;
mod guard;
mod handoff;
mod hook;
mod issues;
mod lanes;
mod lease;
mod listen;
mod log_file;
mod mcp;
mod merge_lock;
mod prewarm;
mod project;
mod proofs;
mod prs;
mod pulls;
mod remote;
mod repos;
mod sandbox;
mod screen;
mod session;
mod ship;
mod statusline;
mod store;
mod tickets;
mod usage;
mod vcs;
mod watch;

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::{Context, Result};

/// Lines of scrollback each terminal keeps.
const SCROLLBACK: usize = 10_000;

fn main() -> ExitCode {
    attach_console();
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--install") => autostart(true),
        Some("--uninstall") => autostart(false),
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
        Some("mcp") => match mcp::run() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("devbenchd mcp: {e:#}");
                ExitCode::FAILURE
            }
        },
        Some("lanes") => match cli::lanes(&args[1..]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("devbenchd lanes: {e:#}");
                ExitCode::FAILURE
            }
        },
        Some("hook") => hook::run(args.get(1).map(String::as_str).unwrap_or("")),
        Some("statusline") => statusline::run(),
        Some("--endpoint") => {
            println!("{}", devbench_proto::endpoint::default());
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprintln!(
                "devbenchd: unknown argument {other:?}\n\nUsage:\n  devbenchd                run the daemon\n  devbenchd --install      start this program at every login of this user\n  devbenchd --uninstall    stop starting it at login\n  devbenchd lanes          list the lanes (rm --merged, rm <id> [--force])\n  devbenchd hook <event>   report an agent hook (Claude Code runs this)\n  devbenchd statusline     a session's status line: reports the plan's limits\n  devbenchd --endpoint     print where it listens\n  devbenchd --version"
            );
            ExitCode::from(2)
        }
    }
}

/// `--install` / `--uninstall`: the login entry for this very program.
fn autostart(on: bool) -> ExitCode {
    let result = if on {
        std::env::current_exe().map_err(Into::into).and_then(|exe| {
            devbench_client::autostart::install(&exe)?;
            println!("devbenchd starts at login from {}", exe.display());
            Ok(())
        })
    } else {
        devbench_client::autostart::uninstall().map(|()| println!("devbenchd no longer starts at login"))
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("devbenchd: {e:#}");
            ExitCode::FAILURE
        }
    }
}

/// Windows: a program without a console window has no output when run from a terminal. If
/// nothing was handed to it (no pipe, no file), it borrows the console of the terminal it was
/// started from. Started at login or from the app there is none, and nothing appears.
#[cfg(windows)]
fn attach_console() {
    use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE};
    // SAFETY: plain calls without pointers.
    unsafe {
        if GetStdHandle(STD_OUTPUT_HANDLE).is_null() {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

#[cfg(not(windows))]
fn attach_console() {}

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
    // Before anything touches the folder: a second daemon on it stops here, without writing
    // to the first one's log or database.
    let _lock = data_lock::acquire(&data)?;
    log_file::init(&data.join("devbenchd.log"));
    let endpoint = devbench_proto::endpoint::default();
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    rt.block_on(async {
        let listener = listen::bind(&endpoint).await?;
        let store = store::Store::open(&data.join("sessions.db"))?;
        let github: std::sync::Arc<dyn devbench_git::github::GitHub> = match std::env::var_os("DEVBENCHD_FAKE_GITHUB") {
            Some(fake_path) => {
                // A JSON file to start with: `{"issues": [...], "prs": [{"branch": ..., "pr": {...}}]}`.
                #[derive(serde::Deserialize, Default)]
                struct Seed {
                    #[serde(default)]
                    issues: Vec<devbench_git::github::Issue>,
                    #[serde(default)]
                    prs: Vec<SeedPr>,
                    /// Pull requests as `gh pr view --json` gives them.
                    #[serde(default)]
                    pulls: Vec<devbench_git::pulls::PrThread>,
                    #[serde(default)]
                    line_comments: Vec<SeedLine>,
                }
                #[derive(serde::Deserialize)]
                struct SeedLine {
                    pr: u64,
                    comment: devbench_git::pulls::LineComment,
                }
                #[derive(serde::Deserialize)]
                struct SeedPr {
                    branch: String,
                    pr: devbench_git::github::PullRequest,
                }
                let seed: Seed = std::fs::read_to_string(&fake_path)
                    .ok()
                    .and_then(|t| serde_json::from_str(&t).ok())
                    .unwrap_or_default();
                let mut fake = devbench_git::github::Fake::default();
                // Pull requests can change while devbenchd runs: read again when the file does.
                fake.pulls_file = Some(PathBuf::from(&fake_path));
                *fake.issues.lock().unwrap() = seed.issues;
                *fake.prs.lock().unwrap() = seed.prs.into_iter().map(|p| (p.branch, p.pr)).collect();
                *fake.pulls.lock().unwrap() = seed.pulls;
                *fake.line_comments.lock().unwrap() =
                    seed.line_comments.into_iter().map(|l| (l.pr, l.comment)).collect();
                std::sync::Arc::new(fake)
            }
            None => std::sync::Arc::new(devbench_git::github::Gh),
        };
        let sandbox_root = match std::env::var_os("DEVBENCHD_SANDBOX") {
            Some(d) if !d.is_empty() => PathBuf::from(d),
            _ => data.join("sandbox"),
        };
        let options = daemon::Options { data: data.clone(), scrollback: SCROLLBACK, github, sandbox_root };
        let daemon = daemon::Daemon::open(store, options)?;
        daemon.watch_prs();
        daemon.watch_pull_requests();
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
