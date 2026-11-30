//! Finding and starting the user's devbenchd, for the apps: connect, and when nothing answers,
//! start the devbenchd shipped next to the app and connect again.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};

use crate::{Connection, Incoming};

/// Connects to the user's devbenchd as `name`, starting it when it does not run yet. Then
/// points devbenchd's login entry, if there is one, at this version's copy.
///
/// With `DEVBENCHD_ENDPOINT` set (a second daemon, for trying things out) it only starts one
/// when `DEVBENCHD_DATA` gives that daemon a folder of its own, and leaves the login entry alone.
pub async fn connect_or_start(name: &str) -> Result<(Arc<Connection>, tokio::sync::mpsc::UnboundedReceiver<Incoming>)> {
    let endpoint = devbench_proto::endpoint::default();
    let overridden = env_set(devbench_proto::endpoint::ENV_OVERRIDE);
    let made = match Connection::connect(&endpoint, name).await {
        Ok(c) => c,
        Err(first) => {
            may_start(overridden, env_set("DEVBENCHD_DATA")).map_err(|why| anyhow!("{first:#}. {why}"))?;
            start().with_context(|| format!("{first:#}"))?;
            let mut last = first;
            let mut made = None;
            for _ in 0..50 {
                tokio::time::sleep(Duration::from_millis(100)).await;
                match Connection::connect(&endpoint, name).await {
                    Ok(c) => {
                        made = Some(c);
                        break;
                    }
                    Err(e) => last = e,
                }
            }
            made.ok_or_else(|| anyhow!("devbenchd did not start: {last:#}"))?
        }
    };
    if !overridden {
        follow_autostart();
    }
    Ok(made)
}

fn env_set(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| !v.is_empty())
}

/// Whether the app may start a devbenchd itself. One for another endpoint without a data
/// folder of its own would use the user's real sessions next to their real daemon.
fn may_start(endpoint_overridden: bool, data_given: bool) -> Result<(), &'static str> {
    if endpoint_overridden && !data_given {
        Err(
            "DEVBENCHD_ENDPOINT is set without DEVBENCHD_DATA: start that devbenchd yourself, or set both so it gets a data folder of its own",
        )
    } else {
        Ok(())
    }
}

/// devbenchd as shipped: next to the app's own program (in the installation and in a build
/// folder).
fn shipped() -> Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let name = if cfg!(windows) { "devbenchd.exe" } else { "devbenchd" };
    let path = exe.parent().context("the app's folder")?.join(name);
    if !path.is_file() {
        bail!("devbenchd is missing: expected it at {}", path.display());
    }
    Ok(path)
}

/// The copy devbenchd runs from, one per version, in its own data folder. A running daemon then
/// never holds the installed file, so an update of the app can replace it while sessions go on.
pub fn program() -> Result<PathBuf> {
    let shipped = shipped()?;
    let dir = dirs::data_local_dir().context("this system has no local data folder")?.join("devbenchd").join("bin");
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let ext = if cfg!(windows) { ".exe" } else { "" };
    let copy = dir.join(format!("devbenchd-{}{ext}", env!("CARGO_PKG_VERSION")));
    let modified = |p: &PathBuf| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    if !copy.is_file() {
        std::fs::copy(&shipped, &copy).with_context(|| format!("copying devbenchd to {}", copy.display()))?;
    } else if modified(&shipped) > modified(&copy) {
        // A rebuilt program of the same version (development) replaces the copy, unless that copy
        // is running: Windows does not let a running program be overwritten. Then the running copy
        // stays in use, and the rebuilt one takes over once devbenchd was stopped.
        if let Err(e) = std::fs::copy(&shipped, &copy) {
            eprintln!("keeping {}, which is in use: {e}", copy.display());
        }
    }
    Ok(copy)
}

/// Whether devbenchd starts at login.
pub fn autostart_enabled() -> bool {
    crate::autostart::installed().is_some()
}

/// Starts devbenchd at login from this version's copy, or stops doing so.
pub fn set_autostart(on: bool) -> Result<()> {
    if on { crate::autostart::install(&program()?) } else { crate::autostart::uninstall() }
}

/// After an update the login entry still names the old version's copy; point it at this one.
fn follow_autostart() {
    let Some(registered) = crate::autostart::installed() else { return };
    match program() {
        Ok(current) if current != registered => {
            if let Err(e) = crate::autostart::install(&current) {
                eprintln!("updating devbenchd's login entry: {e:#}");
            }
        }
        _ => {}
    }
}

/// Starts devbenchd so that it keeps running after the window closes, without a console window.
fn start() -> Result<()> {
    let program = program()?;
    let mut cmd = std::process::Command::new(&program);
    cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // A session of its own, so closing the app's terminal does not take it along.
        cmd.process_group(0);
    }
    cmd.spawn().with_context(|| format!("starting {}", program.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::may_start;

    #[test]
    fn a_second_daemon_is_only_started_with_a_data_folder_of_its_own() {
        assert!(may_start(false, false).is_ok(), "the user's own daemon");
        assert!(may_start(true, true).is_ok(), "a second daemon with its own folder");
        assert!(may_start(true, false).is_err(), "a second daemon on the user's folder");
    }
}
