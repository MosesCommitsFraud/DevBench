//! Finding and starting the user's devbenchd, for the apps: connect, and when nothing answers,
//! start the devbenchd shipped next to the app and connect again.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};

use crate::{Connection, Incoming, ProtocolMismatch};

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
        // A devbenchd runs but speaks another protocol: starting one more cannot help, as the
        // pipe or socket is taken. The caller offers `restart` instead.
        Err(first) if first.is::<ProtocolMismatch>() => return Err(first),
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
                    // An older devbenchd answers after all (one that was busy a moment ago).
                    Err(e) if e.is::<ProtocolMismatch>() => return Err(e),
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

/// Ends the devbenchd that serves the endpoint, then starts this version's and connects as
/// `name`. For a devbenchd that is older than the app ([`ProtocolMismatch`]): such a daemon does
/// not understand a request to stop, so its process is ended. The sessions running in it end
/// with it; Claude sessions can be resumed in the new one.
///
/// More than one old daemon can serve the same pipe (versions before the endpoint check), so
/// this goes on until nothing answers.
pub async fn restart(name: &str) -> Result<(Arc<Connection>, tokio::sync::mpsc::UnboundedReceiver<Incoming>)> {
    let endpoint = devbench_proto::endpoint::default();
    may_start(env_set(devbench_proto::endpoint::ENV_OVERRIDE), env_set("DEVBENCHD_DATA"))
        .map_err(|why| anyhow!(why))?;
    let mut stopped = 0;
    while let Some(pid) = crate::server_pid(&endpoint).await? {
        if stopped == 5 {
            bail!("devbenchd still answers after ending it {stopped} times (process {pid})");
        }
        stop(pid)?;
        stopped += 1;
    }
    connect_or_start(name).await
}

/// Ends devbenchd's process `pid` and waits up to 5 s for it to be gone. Refuses a process
/// whose name does not start with `devbenchd`, so a wrong id never ends something else.
#[cfg(windows)]
pub fn stop(pid: u32) -> Result<()> {
    crate::winsec::stop_devbenchd(pid, Duration::from_secs(5))
}

/// Asks devbenchd's process `pid` to end (SIGTERM) and waits up to 5 s for it to be gone.
/// Refuses a process whose name does not start with `devbenchd`.
#[cfg(unix)]
pub fn stop(pid: u32) -> Result<()> {
    let out = std::process::Command::new("ps").args(["-p", &pid.to_string(), "-o", "comm="]).output()?;
    let comm = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let file = std::path::Path::new(&comm).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if !file.starts_with("devbenchd") {
        bail!("process {pid} is not devbenchd ({comm}); not ending it");
    }
    let killed = std::process::Command::new("kill").arg(pid.to_string()).status()?;
    if !killed.success() {
        bail!("ending devbenchd (process {pid}) failed");
    }
    for _ in 0..50 {
        // An ended child of this process stays a zombie until reaped; it is gone all the same.
        let out = std::process::Command::new("ps").args(["-p", &pid.to_string(), "-o", "stat="]).output()?;
        let stat = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if stat.is_empty() || stat.starts_with('Z') {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    bail!("devbenchd (process {pid}) did not end within 5 s")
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

/// The copy devbenchd runs from, one per build, in its own data folder. A running daemon then
/// never holds the installed file, so an update of the app can replace it while sessions go on.
///
/// The name carries the version and a stamp of the shipped file, so a rebuilt program of the
/// same version (development) gets a copy of its own. Reusing one name ran the old program
/// whenever its copy was still running: Windows does not let a running program be overwritten.
/// Copies of other builds are removed where they no longer run.
pub fn program() -> Result<PathBuf> {
    let shipped = shipped()?;
    let dir = dirs::data_local_dir().context("this system has no local data folder")?.join("devbenchd").join("bin");
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let meta = std::fs::metadata(&shipped).with_context(|| format!("reading {}", shipped.display()))?;
    let modified = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).unwrap_or_default();
    let copy = dir.join(copy_name(env!("CARGO_PKG_VERSION"), modified.as_secs(), meta.len()));
    if !copy.is_file() {
        // Written under a temporary name first, so a copy cut short is never taken for whole.
        let part = copy.with_extension("part");
        std::fs::copy(&shipped, &part).with_context(|| format!("copying devbenchd to {}", part.display()))?;
        std::fs::rename(&part, &copy).with_context(|| format!("naming {}", copy.display()))?;
    }
    remove_other_copies(&dir, &copy);
    Ok(copy)
}

/// `devbenchd-<version>-<time>-<size>` of the shipped file, in hex.
fn copy_name(version: &str, modified_secs: u64, len: u64) -> String {
    let ext = if cfg!(windows) { ".exe" } else { "" };
    format!("devbenchd-{version}-{modified_secs:x}-{len:x}{ext}")
}

/// Removes the copies of other builds, except the one devbenchd's login entry names. One that
/// still runs cannot be removed on Windows; it goes the next time.
fn remove_other_copies(dir: &std::path::Path, keep: &std::path::Path) {
    let autostart = crate::autostart::installed();
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let ours = path.file_name().is_some_and(|n| n.to_string_lossy().starts_with("devbenchd-"));
        if ours && path != keep && Some(&path) != autostart.as_ref() {
            let _ = std::fs::remove_file(&path);
        }
    }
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
    use super::{copy_name, may_start};

    #[test]
    fn each_build_gets_a_copy_of_its_own() {
        let a = copy_name("0.4.2", 1_796_000_000, 7_763_968);
        assert!(a.starts_with("devbenchd-0.4.2-"), "{a}");
        assert_eq!(a, copy_name("0.4.2", 1_796_000_000, 7_763_968), "the same build, the same copy");
        assert_ne!(a, copy_name("0.4.2", 1_796_000_060, 7_763_968), "rebuilt a minute later");
        assert_ne!(a, copy_name("0.4.2", 1_796_000_000, 7_764_480), "rebuilt with another size");
    }

    #[test]
    fn a_second_daemon_is_only_started_with_a_data_folder_of_its_own() {
        assert!(may_start(false, false).is_ok(), "the user's own daemon");
        assert!(may_start(true, true).is_ok(), "a second daemon with its own folder");
        assert!(may_start(true, false).is_err(), "a second daemon on the user's folder");
    }
}
