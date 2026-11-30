//! Starting devbenchd when the user logs in, for the current user only and without admin rights:
//!
//! - Windows: the value `devbenchd` under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
//! - Linux: the systemd user unit `~/.config/systemd/user/devbenchd.service`, enabled.
//! - macOS: the LaunchAgent `~/Library/LaunchAgents/io.github.devbench.devbenchd.plist`.
//!
//! The entry names one program. The app re-registers it when it runs devbenchd from a new copy
//! (after an update), so the login start follows the installed version.

use std::path::{Path, PathBuf};

use anyhow::Result;

/// The program devbenchd is started from at login, if the entry exists.
pub fn installed() -> Option<PathBuf> {
    imp::installed()
}

/// Starts `program` at every login of this user (replacing an older entry).
pub fn install(program: &Path) -> Result<()> {
    imp::install(program)
}

/// Removes the entry; nothing happens when there is none.
pub fn uninstall() -> Result<()> {
    imp::uninstall()
}

/// The systemd user unit for `program`. `Restart=on-failure` brings it back after a crash, not
/// after `devbenchd` stopped itself.
pub fn systemd_unit(program: &Path) -> String {
    format!(
        "[Unit]\nDescription=DevBench daemon (devbenchd): terminals and agent sessions that keep running\n\n\
         [Service]\nExecStart=\"{}\"\nRestart=on-failure\n\n[Install]\nWantedBy=default.target\n",
        program.display()
    )
}

/// The LaunchAgent for `program`.
pub fn launch_agent(program: &Path) -> String {
    let p = program.display().to_string().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n\
         \t<key>Label</key><string>io.github.devbench.devbenchd</string>\n\
         \t<key>ProgramArguments</key><array><string>{p}</string></array>\n\
         \t<key>RunAtLoad</key><true/>\n\
         </dict>\n</plist>\n"
    )
}

/// The program named in a unit or plist written by this module.
#[cfg(any(not(windows), test))]
fn program_in(text: &str) -> Option<PathBuf> {
    if let Some(line) = text.lines().find_map(|l| l.strip_prefix("ExecStart=")) {
        return Some(PathBuf::from(line.trim().trim_matches('"')));
    }
    let start = text.find("<array><string>")? + "<array><string>".len();
    let end = text[start..].find("</string>")? + start;
    Some(PathBuf::from(text[start..end].replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")))
}

#[cfg(windows)]
mod imp {
    use std::path::{Path, PathBuf};
    use std::ptr::null_mut;

    use anyhow::{Result, bail};
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
    };

    const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const VALUE: &str = "devbenchd";

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    pub fn installed() -> Option<PathBuf> {
        let (key, value) = (wide(KEY), wide(VALUE));
        let mut buf = vec![0u16; 1024];
        let mut bytes = (buf.len() * 2) as u32;
        // SAFETY: the buffer and its size in bytes are passed together; strings are terminated.
        let err = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_SZ,
                null_mut(),
                buf.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        if err != ERROR_SUCCESS {
            return None;
        }
        let text = String::from_utf16_lossy(&buf[..(bytes as usize / 2)]);
        Some(PathBuf::from(text.trim_end_matches('\0').trim().trim_matches('"')))
    }

    pub fn install(program: &Path) -> Result<()> {
        let (key, value) = (wide(KEY), wide(VALUE));
        let data = wide(&format!("\"{}\"", program.display()));
        // SAFETY: as above; the data size includes the terminating NUL.
        let err = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                value.as_ptr(),
                REG_SZ,
                data.as_ptr().cast(),
                (data.len() * 2) as u32,
            )
        };
        if err != ERROR_SUCCESS {
            bail!("writing the login entry: {}", std::io::Error::from_raw_os_error(err as i32));
        }
        Ok(())
    }

    pub fn uninstall() -> Result<()> {
        let (key, value) = (wide(KEY), wide(VALUE));
        // SAFETY: terminated strings.
        let err = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr()) };
        if err != ERROR_SUCCESS && err != ERROR_FILE_NOT_FOUND {
            bail!("removing the login entry: {}", std::io::Error::from_raw_os_error(err as i32));
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use anyhow::{Context, Result, bail};

    fn unit_path() -> Result<PathBuf> {
        Ok(dirs::config_dir().context("this system has no config folder")?.join("systemd/user/devbenchd.service"))
    }

    fn systemctl(args: &[&str]) -> Result<()> {
        let out = Command::new("systemctl").arg("--user").args(args).output().context("running systemctl --user")?;
        if !out.status.success() {
            bail!("systemctl --user {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim());
        }
        Ok(())
    }

    pub fn installed() -> Option<PathBuf> {
        super::program_in(&std::fs::read_to_string(unit_path().ok()?).ok()?)
    }

    pub fn install(program: &Path) -> Result<()> {
        let path = unit_path()?;
        std::fs::create_dir_all(path.parent().expect("has a parent"))?;
        std::fs::write(&path, super::systemd_unit(program))?;
        systemctl(&["daemon-reload"])?;
        // Enabled for the next login, not started now: the running daemon would refuse a second.
        systemctl(&["enable", "devbenchd.service"])
    }

    pub fn uninstall() -> Result<()> {
        let path = unit_path()?;
        if path.exists() {
            let _ = systemctl(&["disable", "devbenchd.service"]);
            std::fs::remove_file(&path)?;
            let _ = systemctl(&["daemon-reload"]);
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::path::{Path, PathBuf};

    use anyhow::{Context, Result};

    fn plist_path() -> Result<PathBuf> {
        Ok(dirs::home_dir().context("no home folder")?.join("Library/LaunchAgents/io.github.devbench.devbenchd.plist"))
    }

    pub fn installed() -> Option<PathBuf> {
        super::program_in(&std::fs::read_to_string(plist_path().ok()?).ok()?)
    }

    pub fn install(program: &Path) -> Result<()> {
        let path = plist_path()?;
        std::fs::create_dir_all(path.parent().expect("has a parent"))?;
        std::fs::write(&path, super::launch_agent(program))?;
        Ok(())
    }

    pub fn uninstall() -> Result<()> {
        let path = plist_path()?;
        if path.exists() {
            std::fs::remove_file(&path)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unit_names_the_program_and_reads_back() {
        let p = Path::new("/home/user/.local/share/devbenchd/bin/devbenchd-1.2.3");
        let unit = systemd_unit(p);
        assert!(unit.contains("ExecStart=\"/home/user/.local/share/devbenchd/bin/devbenchd-1.2.3\""));
        assert!(unit.contains("WantedBy=default.target"));
        assert_eq!(program_in(&unit).as_deref(), Some(p));
    }

    #[test]
    fn the_launch_agent_names_the_program_and_reads_back() {
        let p = Path::new("/Users/user/Library/Application Support/devbenchd/bin/devbenchd-1.2.3");
        let plist = launch_agent(p);
        assert!(plist.contains("<key>RunAtLoad</key><true/>"));
        assert_eq!(program_in(&plist).as_deref(), Some(p));
    }
}
