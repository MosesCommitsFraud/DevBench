//! One devbenchd per data folder. The endpoint check in `listen` stops a second daemon on the
//! same pipe or socket; this stops one on another endpoint that would work on the same
//! database and session folders (`DEVBENCHD_ENDPOINT` set, `DEVBENCHD_DATA` not).
//!
//! The daemon holds an exclusive lock on `devbenchd.lock` in its data folder for as long as it
//! runs. The operating system drops the lock with the process, also after a crash, so a stale
//! lock file never keeps the next daemon from starting.

use std::fs::{File, OpenOptions, TryLockError};
use std::path::Path;

use anyhow::{Context, Result, bail};

pub const FILE_NAME: &str = "devbenchd.lock";

/// Keeps the data folder locked until dropped.
#[derive(Debug)]
pub struct DataLock {
    _file: File,
}

/// Locks `data` for this process, or says which folder another devbenchd holds.
pub fn acquire(data: &Path) -> Result<DataLock> {
    let path = data.join(FILE_NAME);
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&path)
        .with_context(|| format!("opening {}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(DataLock { _file: file }),
        Err(TryLockError::WouldBlock) => bail!(
            "another devbenchd already uses the data folder {}. Stop that one first, or give this one a folder of its own with DEVBENCHD_DATA.",
            data.display()
        ),
        Err(TryLockError::Error(e)) => Err(e).with_context(|| format!("locking {}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_locked_once_and_free_again_after() {
        let dir = std::env::temp_dir().join(format!("devbenchd-lock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let first = acquire(&dir).expect("the first lock");
        let err = acquire(&dir).expect_err("a second lock on the same folder");
        assert!(format!("{err:#}").contains("already uses the data folder"), "{err:#}");
        drop(first);
        let again = acquire(&dir).expect("free once the first is gone");
        drop(again);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
