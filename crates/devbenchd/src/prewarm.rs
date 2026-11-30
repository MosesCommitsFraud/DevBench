//! A new lane of a Rust project starts with a copy of the main checkout's `target/`, so its first
//! build does not start from nothing: dependencies are reused, and only the workspace's own
//! crates build again (cargo's fingerprints hold their paths, which differ per worktree).
//!
//! Each lane keeps its own `target/`: a shared one would make lanes wait for each other's cargo
//! lock. The copy is cheap where the file system clones files instead of copying them:
//! - Windows: ReFS (a Dev Drive), with Windows 11 24H2 or later, where copying clones blocks;
//! - Linux: btrfs, XFS and others that `cp --reflink` works on;
//! - macOS: APFS (`cp -c`).
//!
//! Elsewhere it is a real copy, which costs as much space as the original: only when the project
//! asks for it (`[cargo] prewarm = "copy"`).

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use devbench_proto::Prewarm;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    Cloned,
    Copied,
}

/// Copies `<main>/target` to `<lane>/target` as the project's setting says. `None` when there is
/// nothing to copy, the lane has one already, or it would cost real space without being asked to.
pub fn target(main: &Path, lane: &Path, mode: Prewarm) -> Result<Option<(How, Duration)>> {
    let (from, to) = (main.join("target"), lane.join("target"));
    if mode == Prewarm::Off || !from.is_dir() || to.exists() || !main.join("Cargo.toml").is_file() {
        return Ok(None);
    }
    let started = Instant::now();
    if clone_tree(&from, &to)? {
        return Ok(Some((How::Cloned, started.elapsed())));
    }
    if mode == Prewarm::Copy {
        copy_tree(&from, &to).with_context(|| format!("copying {}", from.display()))?;
        return Ok(Some((How::Copied, started.elapsed())));
    }
    Ok(None)
}

/// Clones the tree if the file system can; `false` (and nothing left behind) if it cannot.
#[cfg(windows)]
fn clone_tree(from: &Path, to: &Path) -> Result<bool> {
    // Copying a file clones its blocks on ReFS since Windows 11 24H2 (build 26100), when both
    // ends are on the same volume.
    if !(windows_build() >= 26100 && is_refs(from) && same_volume(from, to.parent().unwrap_or(to))) {
        return Ok(false);
    }
    copy_tree(from, to).with_context(|| format!("cloning {}", from.display()))?;
    Ok(true)
}

#[cfg(not(windows))]
fn clone_tree(from: &Path, to: &Path) -> Result<bool> {
    let flag = if cfg!(target_os = "macos") { "-cRp" } else { "-a" };
    let mut cmd = std::process::Command::new("cp");
    if !cfg!(target_os = "macos") {
        cmd.arg("--reflink=always");
    }
    let ok = cmd.arg(flag).arg(from).arg(to).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
    if !ok {
        let _ = std::fs::remove_dir_all(to);
    }
    Ok(ok)
}

/// A plain copy of a folder tree; links are left out (cargo makes none it needs back).
pub fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let dest = to.join(entry.file_name());
        if kind.is_dir() {
            copy_tree(&entry.path(), &dest)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &dest)?;
        }
    }
    Ok(())
}

#[cfg(windows)]
fn wide(p: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    p.as_os_str().encode_wide().chain([0]).collect()
}

/// The root of the volume a path is on, like `D:\`.
#[cfg(windows)]
fn volume(p: &Path) -> Option<Vec<u16>> {
    use windows_sys::Win32::Storage::FileSystem::GetVolumePathNameW;
    let mut buf = [0u16; 512];
    // SAFETY: a NUL-terminated path and a buffer of the length given.
    let ok = unsafe { GetVolumePathNameW(wide(p).as_ptr(), buf.as_mut_ptr(), buf.len() as u32) };
    (ok != 0).then(|| buf[..=buf.iter().position(|&c| c == 0).unwrap_or(0)].to_vec())
}

#[cfg(windows)]
fn same_volume(a: &Path, b: &Path) -> bool {
    match (volume(a), volume(b)) {
        (Some(x), Some(y)) => String::from_utf16_lossy(&x).eq_ignore_ascii_case(&String::from_utf16_lossy(&y)),
        _ => false,
    }
}

#[cfg(windows)]
fn is_refs(p: &Path) -> bool {
    use windows_sys::Win32::Storage::FileSystem::GetVolumeInformationW;
    let Some(root) = volume(p) else { return false };
    let mut fs = [0u16; 32];
    // SAFETY: a NUL-terminated root, optional outputs left out, and a buffer of the length given.
    let ok = unsafe {
        GetVolumeInformationW(
            root.as_ptr(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            fs.as_mut_ptr(),
            fs.len() as u32,
        )
    };
    ok != 0 && String::from_utf16_lossy(&fs).trim_end_matches('\0') == "ReFS"
}

#[cfg(windows)]
fn windows_build() -> u32 {
    use windows_sys::Wdk::System::SystemServices::RtlGetVersion;
    use windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW;
    // SAFETY: a zeroed structure with its size set, as RtlGetVersion expects.
    unsafe {
        let mut v: OSVERSIONINFOW = std::mem::zeroed();
        v.dwOSVersionInfoSize = std::mem::size_of::<OSVERSIONINFOW>() as u32;
        if RtlGetVersion(&mut v) == 0 { v.dwBuildNumber } else { 0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("devbench-prewarm-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("main/target/debug/deps")).unwrap();
        std::fs::write(dir.join("main/Cargo.toml"), "[package]\n").unwrap();
        std::fs::write(dir.join("main/target/debug/deps/libx.rlib"), "built").unwrap();
        std::fs::create_dir_all(dir.join("lane")).unwrap();
        dir
    }

    #[test]
    fn copies_when_asked_and_never_over_an_existing_target() {
        let dir = project("copy");
        let (main, lane) = (dir.join("main"), dir.join("lane"));
        assert_eq!(target(&main, &lane, Prewarm::Off).unwrap(), None);
        let (how, _) = target(&main, &lane, Prewarm::Copy).unwrap().unwrap();
        assert!(matches!(how, How::Copied | How::Cloned));
        assert_eq!(std::fs::read_to_string(lane.join("target/debug/deps/libx.rlib")).unwrap(), "built");
        assert_eq!(target(&main, &lane, Prewarm::Copy).unwrap(), None, "the lane has one already");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clones_only_where_it_is_cheap() {
        let dir = project("clone");
        let (main, lane) = (dir.join("main"), dir.join("lane"));
        match target(&main, &lane, Prewarm::Clone).unwrap() {
            Some((How::Cloned, _)) => assert!(lane.join("target/debug/deps/libx.rlib").is_file()),
            Some((How::Copied, _)) => panic!("a real copy without being asked"),
            None => assert!(!lane.join("target").exists(), "nothing left behind"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_rust_projects() {
        let dir = project("rust");
        std::fs::remove_file(dir.join("main/Cargo.toml")).unwrap();
        assert_eq!(target(&dir.join("main"), &dir.join("lane"), Prewarm::Copy).unwrap(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
