//! Files the desktop shell keeps in DevBench's state directory.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub struct Storage {
    state_dir: PathBuf,
}

/// The connection catalog holds credentials for remote environments, so it is encrypted
/// for the signed-in user where the OS offers that.
const CATALOG_FILE: &str = "desktop-connection-catalog.bin";
/// Shared with the Electron shell, which reads and writes the same document.
const CLIENT_SETTINGS_FILE: &str = "client-settings.json";
const PORT_FILE: &str = "desktop-port";
/// The page's zoom factor, which the Electron shell kept in its browser profile.
const WINDOW_ZOOM_FILE: &str = "desktop-window-zoom";
/// Written by the desktop host (and the Electron shell); the shell only peeks at it at startup.
const DESKTOP_SETTINGS_FILE: &str = "desktop-settings.json";

/// What the shell needs from the desktop settings before the desktop host answers.
#[derive(Debug, PartialEq)]
pub struct StartupSettings {
    pub local_environment_enabled: bool,
    /// Network access or Tailscale Serve is on; the host decides how the server listens.
    pub wider_than_loopback: bool,
    /// The update track the person chose; without one, the build's own track.
    pub update_channel: Option<String>,
    /// The primary server runs inside WSL instead of on Windows.
    pub wsl_only: bool,
}

impl Storage {
    pub fn new(state_dir: PathBuf) -> Self {
        Self { state_dir }
    }

    pub fn state_dir(&self) -> &Path {
        &self.state_dir
    }

    pub fn read_client_settings(&self) -> io::Result<Option<String>> {
        read_optional(&self.state_dir.join(CLIENT_SETTINGS_FILE))
            .map(|bytes| bytes.map(|bytes| String::from_utf8_lossy(&bytes).into_owned()))
    }

    pub fn write_client_settings(&self, document: &str) -> io::Result<()> {
        write_atomic(
            &self.state_dir.join(CLIENT_SETTINGS_FILE),
            format!("{document}\n").as_bytes(),
        )
    }

    pub fn read_connection_catalog(&self) -> io::Result<Option<String>> {
        let Some(bytes) = read_optional(&self.state_dir.join(CATALOG_FILE))? else {
            return Ok(None);
        };
        let plain = protect::unprotect(&bytes)?;
        String::from_utf8(plain)
            .map(Some)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }

    pub fn write_connection_catalog(&self, catalog: &str) -> io::Result<()> {
        let sealed = protect::protect(catalog.as_bytes())?;
        write_atomic(&self.state_dir.join(CATALOG_FILE), &sealed)
    }

    pub fn read_startup_settings(&self) -> StartupSettings {
        let document = fs::read(self.state_dir.join(DESKTOP_SETTINGS_FILE))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            .unwrap_or_default();
        startup_settings(&document)
    }

    /// The saved UI language for pages the shell shows before the app's page ("system" when unset).
    pub fn read_language(&self) -> String {
        let document = self
            .read_client_settings()
            .ok()
            .flatten()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .unwrap_or_default();
        // Older documents wrap the settings.
        let settings = document.get("settings").unwrap_or(&document);
        settings
            .get("language")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("system")
            .to_string()
    }

    pub fn read_port(&self) -> Option<u16> {
        fs::read_to_string(self.state_dir.join(PORT_FILE))
            .ok()
            .and_then(|text| text.trim().parse().ok())
    }

    pub fn read_window_zoom(&self) -> f64 {
        fs::read_to_string(self.state_dir.join(WINDOW_ZOOM_FILE))
            .ok()
            .and_then(|text| text.trim().parse().ok())
            .and_then(crate::webview::restorable_zoom)
            .unwrap_or(1.0)
    }

    pub fn write_window_zoom(&self, factor: f64) {
        if let Err(error) = write_atomic(
            &self.state_dir.join(WINDOW_ZOOM_FILE),
            factor.to_string().as_bytes(),
        ) {
            eprintln!("[desktop] Could not remember the window zoom: {error}");
        }
    }

    pub fn write_port(&self, port: u16) {
        if let Err(error) =
            write_atomic(&self.state_dir.join(PORT_FILE), port.to_string().as_bytes())
        {
            eprintln!("[desktop] Could not remember the server port: {error}");
        }
    }
}

fn startup_settings(document: &serde_json::Value) -> StartupSettings {
    let channel = document
        .get("updateChannel")
        .and_then(serde_json::Value::as_str);
    // As `DesktopAppSettings` reads it: older files that saved Nightly chose it themselves.
    let chosen = match document.get("updateChannelConfiguredByUser") {
        Some(serde_json::Value::Bool(chosen)) => *chosen,
        None => channel == Some("nightly"),
        Some(_) => false,
    };
    let enabled = |key: &str| document.get(key) == Some(&serde_json::Value::Bool(true));
    StartupSettings {
        update_channel: chosen.then(|| channel.map(str::to_string)).flatten(),
        wsl_only: enabled("wslOnly") && enabled("wslBackendEnabled"),
        local_environment_enabled: document.get("localEnvironmentEnabled")
            != Some(&serde_json::Value::Bool(false)),
        wider_than_loopback: document.get("serverExposureMode")
            == Some(&serde_json::Value::from("network-accessible"))
            || document.get("tailscaleServeEnabled") == Some(&serde_json::Value::Bool(true)),
    }
}

fn read_optional(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Writes beside the target and renames over it, so a crash never leaves half a file.
fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no parent directory"))?;
    fs::create_dir_all(parent)?;
    let temp = path.with_extension(format!("{}.tmp", crate::backend::random_hex(8)));
    fs::write(&temp, bytes)?;
    fs::rename(&temp, path).inspect_err(|_| {
        let _ = fs::remove_file(&temp);
    })
}

#[cfg(windows)]
mod protect {
    use std::io;

    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    fn blob(bytes: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB {
            cbData: bytes.len() as u32,
            pbData: bytes.as_ptr() as *mut u8,
        }
    }

    fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
        // SAFETY: DPAPI allocated `out` with LocalAlloc and handed ownership to the caller.
        unsafe {
            let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            LocalFree(out.pbData.cast());
            bytes
        }
    }

    /// DPAPI scoped to the signed-in Windows user.
    pub fn protect(plain: &[u8]) -> io::Result<Vec<u8>> {
        let input = blob(plain);
        let mut out = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        // SAFETY: the input blob borrows `plain` for the duration of the call.
        let ok = unsafe {
            CryptProtectData(
                &input,
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(take(out))
    }

    pub fn unprotect(sealed: &[u8]) -> io::Result<Vec<u8>> {
        let input = blob(sealed);
        let mut out = CRYPT_INTEGER_BLOB {
            cbData: 0,
            pbData: std::ptr::null_mut(),
        };
        // SAFETY: the input blob borrows `sealed` for the duration of the call.
        let ok = unsafe {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(take(out))
    }
}

#[cfg(not(windows))]
mod protect {
    use std::io;

    // Other platforms get a keychain-backed store when the shell supports them.
    pub fn protect(plain: &[u8]) -> io::Result<Vec<u8>> {
        Ok(plain.to_vec())
    }

    pub fn unprotect(sealed: &[u8]) -> io::Result<Vec<u8>> {
        Ok(sealed.to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_settings_default_to_a_local_loopback_server() {
        assert_eq!(
            startup_settings(&serde_json::Value::Null),
            StartupSettings {
                local_environment_enabled: true,
                wider_than_loopback: false,
                update_channel: None,
                wsl_only: false,
            }
        );
        assert_eq!(
            startup_settings(&serde_json::json!({
                "localEnvironmentEnabled": false,
                "serverExposureMode": "network-accessible"
            })),
            StartupSettings {
                local_environment_enabled: false,
                wider_than_loopback: true,
                update_channel: None,
                wsl_only: false,
            }
        );
    }

    #[test]
    fn startup_settings_read_the_chosen_track_and_wsl_only() {
        let read = |document: serde_json::Value| startup_settings(&document);
        assert_eq!(
            read(serde_json::json!({ "updateChannel": "nightly", "updateChannelConfiguredByUser": true }))
                .update_channel
                .as_deref(),
            Some("nightly")
        );
        // A track saved without being chosen follows the build.
        assert_eq!(
            read(serde_json::json!({ "updateChannel": "latest", "updateChannelConfiguredByUser": false }))
                .update_channel,
            None
        );
        // Files from before the flag chose Nightly only on purpose.
        assert_eq!(
            read(serde_json::json!({ "updateChannel": "nightly" }))
                .update_channel
                .as_deref(),
            Some("nightly")
        );
        assert!(read(serde_json::json!({ "wslOnly": true, "wslBackendEnabled": true })).wsl_only);
        assert!(!read(serde_json::json!({ "wslOnly": true, "wslBackendEnabled": false })).wsl_only);
    }

    #[test]
    fn catalog_round_trips_through_protection() {
        let dir = std::env::temp_dir().join(format!(
            "devbench-desktop-storage-{}",
            crate::backend::random_hex(6)
        ));
        let storage = Storage::new(dir.clone());
        assert_eq!(storage.read_connection_catalog().unwrap(), None);
        storage.write_connection_catalog("{\"version\":1}").unwrap();
        assert_eq!(
            storage.read_connection_catalog().unwrap().as_deref(),
            Some("{\"version\":1}")
        );
        let _ = fs::remove_dir_all(dir);
    }
}
