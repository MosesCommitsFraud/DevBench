//! Who holds the DevBench home: the ownership lock a running server keeps on it, the server that
//! recorded itself as its owner, and a server an earlier run of this app left behind.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// The server's ownership lock: an exclusive SQLite transaction it holds while it runs.
const OWNER_LOCK_FILE: &str = "server-owner.sqlite";
/// What the owning server writes about itself (`serverRuntimeState.ts`).
const RUNTIME_STATE_FILE: &str = "server-runtime.json";
/// The server this app started, so the next launch can tell a server left by a crashed run.
const BACKEND_RECORD_FILE: &str = "desktop-backend.json";
/// A quitting app's server holds the lock until it exits, which can outlast an update's relaunch.
pub const OWNER_RELEASE_GRACE: Duration = Duration::from_secs(8);

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct HomeOwner {
    pub pid: u32,
    pub port: u16,
    #[serde(default)]
    pub service_managed: bool,
    #[serde(default)]
    pub server_version: Option<String>,
}

/// Whether a running server holds the home's ownership lock.
pub fn owner_lock_held(state_dir: &Path) -> bool {
    platform::exclusively_locked(&state_dir.join(OWNER_LOCK_FILE))
}

/// Waits a little for a server that is shutting down; true once the lock is free.
pub async fn await_owner_release(state_dir: &Path, grace: Duration) -> bool {
    let deadline = Instant::now() + grace;
    loop {
        if !owner_lock_held(state_dir) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// The live server recorded as the owner. Only meaningful while the lock is held: the PID alone
/// may have been reused.
pub fn live_owner(state_dir: &Path) -> Option<HomeOwner> {
    let bytes = std::fs::read(state_dir.join(RUNTIME_STATE_FILE)).ok()?;
    let owner: HomeOwner = serde_json::from_slice(&bytes).ok()?;
    platform::process_identity(owner.pid).map(|_| owner)
}

/// Stops the server that owns the home, after checking it still does.
pub fn stop_owner(state_dir: &Path, owner: &HomeOwner) -> Result<(), String> {
    if !owner_lock_held(state_dir) {
        return Ok(());
    }
    if live_owner(state_dir).as_ref() != Some(owner) || owner.service_managed {
        return Err("That server is no longer the one using this DevBench home.".to_string());
    }
    let identity = platform::process_identity(owner.pid)
        .ok_or_else(|| "That server already stopped.".to_string())?;
    platform::terminate(owner.pid, identity)
}

#[derive(Deserialize, Serialize)]
struct BackendRecord {
    /// PID and creation time: together they name one process, even after the PID is reused.
    shell: (u32, u64),
    /// The process the app started and the server that owns the home, if that is another one.
    backends: Vec<(u32, u64)>,
}

fn record_path(state_dir: &Path) -> PathBuf {
    state_dir.join(BACKEND_RECORD_FILE)
}

/// Remembers the server processes this app started.
pub fn record_backends(state_dir: &Path, pids: &[u32]) {
    let shell_pid = std::process::id();
    let Some(shell) = platform::process_identity(shell_pid) else {
        return;
    };
    let mut backends: Vec<(u32, u64)> = Vec::new();
    for pid in pids {
        if let Some(created) = platform::process_identity(*pid) {
            if !backends.iter().any(|(known, _)| known == pid) {
                backends.push((*pid, created));
            }
        }
    }
    let record = BackendRecord {
        shell: (shell_pid, shell),
        backends,
    };
    if let Ok(text) = serde_json::to_vec(&record) {
        let _ = std::fs::create_dir_all(state_dir);
        let _ = std::fs::write(record_path(state_dir), text);
    }
}

/// The PID the running server recorded for itself.
pub fn owner_pid(state_dir: &Path) -> Option<u32> {
    let bytes = std::fs::read(state_dir.join(RUNTIME_STATE_FILE)).ok()?;
    serde_json::from_slice::<serde_json::Value>(&bytes)
        .ok()?
        .get("pid")?
        .as_u64()
        .and_then(|pid| u32::try_from(pid).ok())
}

/// Forgets the server once it exited.
pub fn forget_backend(state_dir: &Path) {
    let _ = std::fs::remove_file(record_path(state_dir));
}

/// Stops a server an earlier run of this app started and left running when that run ended
/// without stopping it, which would otherwise hold the home's lock and the app's port. A record
/// whose app still runs is left alone; processes that are gone or are now others are skipped.
pub fn recover_previous_backend(state_dir: &Path) -> Vec<u32> {
    let path = record_path(state_dir);
    let Some(record) = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<BackendRecord>(&bytes).ok())
    else {
        return Vec::new();
    };
    let (shell_pid, shell_created) = record.shell;
    if platform::process_identity(shell_pid) == Some(shell_created) {
        return Vec::new();
    }
    let recovered = record
        .backends
        .iter()
        .filter(|(pid, created)| {
            platform::process_identity(*pid) == Some(*created)
                && platform::terminate(*pid, *created).is_ok()
        })
        .map(|(pid, _)| *pid)
        .collect();
    let _ = std::fs::remove_file(path);
    recovered
}

#[cfg(windows)]
mod platform {
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;

    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, STILL_ACTIVE};
    use windows_sys::Win32::Storage::FileSystem::{
        LockFileEx, UnlockFileEx, LOCKFILE_FAIL_IMMEDIATELY,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, GetProcessTimes, OpenProcess, TerminateProcess, WaitForSingleObject,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    };
    use windows_sys::Win32::System::IO::OVERLAPPED;

    /// SQLite's lock bytes on Windows (`os_win.c`): an exclusive lock covers the shared range.
    const SHARED_FIRST: u32 = 0x4000_0002;
    const SHARED_SIZE: u32 = 510;

    /// Takes the shared lock a SQLite reader takes, and lets go at once. It fails only while a
    /// writer holds the file exclusively, as the server's ownership transaction does.
    pub fn exclusively_locked(path: &Path) -> bool {
        let Ok(file) = std::fs::OpenOptions::new().read(true).open(path) else {
            return false;
        };
        let handle = file.as_raw_handle() as HANDLE;
        // SAFETY: the handle belongs to `file`, which outlives both calls; OVERLAPPED is plain data.
        unsafe {
            let mut overlapped: OVERLAPPED = std::mem::zeroed();
            overlapped.Anonymous.Anonymous.Offset = SHARED_FIRST;
            if LockFileEx(
                handle,
                LOCKFILE_FAIL_IMMEDIATELY,
                0,
                SHARED_SIZE,
                0,
                &mut overlapped,
            ) == 0
            {
                return true;
            }
            UnlockFileEx(handle, 0, SHARED_SIZE, 0, &mut overlapped);
        }
        false
    }

    struct Process(HANDLE);

    impl Drop for Process {
        fn drop(&mut self) {
            // SAFETY: the handle was opened by `open` and is closed once.
            unsafe { CloseHandle(self.0) };
        }
    }

    fn open(pid: u32, access: u32) -> Option<Process> {
        // SAFETY: OpenProcess has no preconditions; a null handle means no access.
        let handle = unsafe { OpenProcess(access, 0, pid) };
        (!handle.is_null()).then_some(Process(handle))
    }

    fn creation_time(process: &Process) -> Option<u64> {
        // SAFETY: the handle is open with query access; the out-parameters are local.
        unsafe {
            let mut code = 0u32;
            if GetExitCodeProcess(process.0, &mut code) == 0 || code != STILL_ACTIVE as u32 {
                return None;
            }
            let mut created: FILETIME = std::mem::zeroed();
            let mut unused: [FILETIME; 3] = std::mem::zeroed();
            let [exited, kernel, user] = &mut unused;
            if GetProcessTimes(process.0, &mut created, exited, kernel, user) == 0 {
                return None;
            }
            Some((u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
        }
    }

    /// The creation time of a running process, which tells it apart from a later one with its PID.
    pub fn process_identity(pid: u32) -> Option<u64> {
        if pid == 0 {
            return None;
        }
        creation_time(&open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?)
    }

    pub fn terminate(pid: u32, created: u64) -> Result<(), String> {
        let process = open(
            pid,
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE,
        )
        .ok_or_else(|| format!("Could not open process {pid}."))?;
        if creation_time(&process) != Some(created) {
            return Ok(());
        }
        // SAFETY: the handle is open with terminate and synchronize access.
        unsafe {
            if TerminateProcess(process.0, 1) == 0 {
                return Err(format!("Could not stop process {pid}."));
            }
            WaitForSingleObject(process.0, 5_000);
        }
        Ok(())
    }
}

#[cfg(not(windows))]
mod platform {
    use std::path::Path;

    pub fn exclusively_locked(_path: &Path) -> bool {
        false
    }

    pub fn process_identity(_pid: u32) -> Option<u64> {
        None
    }

    pub fn terminate(_pid: u32, _created: u64) -> Result<(), String> {
        Err("Stopping another server is not supported here.".to_string())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn this_process_has_a_stable_identity() {
        let pid = std::process::id();
        let identity = platform::process_identity(pid);
        assert!(identity.is_some());
        assert_eq!(identity, platform::process_identity(pid));
    }

    #[test]
    fn a_missing_lock_file_is_not_held() {
        let dir = std::env::temp_dir().join(format!("devbench-home-test-{}", std::process::id()));
        assert!(!owner_lock_held(&dir));
    }

    #[test]
    fn a_record_of_a_running_app_is_kept() {
        let dir = std::env::temp_dir().join(format!("devbench-record-test-{}", std::process::id()));
        record_backends(&dir, &[std::process::id()]);
        // The recording app (this test) still runs, so nothing is stopped.
        assert!(recover_previous_backend(&dir).is_empty());
        assert!(record_path(&dir).exists());
        forget_backend(&dir);
        let _ = std::fs::remove_dir_all(dir);
    }
}
