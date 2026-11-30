//! The environment a session's program starts with: the user's own, as a new terminal would have
//! it, not whatever devbenchd happened to inherit.
//!
//! devbenchd may be started by the app, at login, or from a terminal in which a Claude Code
//! session runs. In the last case its environment carries that host session's variables
//! (`CLAUDECODE`, `CLAUDE_CODE_SESSION_ID`, `CLAUDE_CODE_CHILD_SESSION`, a desktop app's
//! `ANTHROPIC_BASE_URL`, ...). Passed on, every Claude in devbenchd would take itself for a part
//! of that host: it keeps no conversation of its own (so it cannot be resumed) and follows the
//! host's permission mode.
//!
//! - Windows: the user's login environment (`CreateEnvironmentBlock`): system and user variables
//!   from the registry, as Explorer gives a newly started program.
//! - Elsewhere: devbenchd's environment without the variables a running Claude Code sets.

/// Variables only a running Claude Code (or its desktop app) sets for its children.
#[cfg_attr(windows, allow(dead_code))]
fn from_running_claude(name: &str) -> bool {
    const EXACT: &[&str] = &[
        "CLAUDECODE",
        "CLAUDE_PID",
        "CLAUDE_EFFORT",
        "CLAUDE_CODE_ENTRYPOINT",
        "CLAUDE_CODE_SESSION_ID",
        "CLAUDE_CODE_HOST_SESSION_ID",
        "CLAUDE_CODE_CHILD_SESSION",
        "CLAUDE_CODE_CHILD_NOTES_DIR",
        "CLAUDE_CODE_SESSION_ATTENDED",
        "CLAUDE_CODE_SSE_PORT",
        "CLAUDE_CODE_EXECPATH",
        "CLAUDE_CODE_MESSAGING_SOCKET",
        "CLAUDE_CODE_MESSAGING_TOKEN",
        "CLAUDE_CODE_DESKTOP_APP_VERSION",
        "CLAUDE_CODE_SIMPLE",
    ];
    EXACT.contains(&name) || name.starts_with("CLAUDE_AGENT_SDK_")
}

/// The variables a session starts with, before devbenchd adds its own.
pub fn for_session() -> Vec<(String, String)> {
    imp::for_session()
}

#[cfg(not(windows))]
mod imp {
    pub fn for_session() -> Vec<(String, String)> {
        std::env::vars().filter(|(k, _)| !super::from_running_claude(k)).collect()
    }
}

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::ptr::null_mut;

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::TOKEN_QUERY;
    use windows_sys::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    pub fn for_session() -> Vec<(String, String)> {
        match login_environment() {
            Some(vars) if !vars.is_empty() => vars,
            // Without it (a service account, a broken profile): the inherited one, cleaned.
            _ => std::env::vars().filter(|(k, _)| !super::from_running_claude(k)).collect(),
        }
    }

    /// The user's login environment, without anything inherited from devbenchd's parent.
    fn login_environment() -> Option<Vec<(String, String)>> {
        // SAFETY: the token is closed and the block destroyed before returning; the block is a
        // series of NUL-terminated UTF-16 strings ending with an empty one, read only up to that.
        unsafe {
            let mut token: HANDLE = null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY | 0x0002 /* TOKEN_DUPLICATE */, &mut token) == 0 {
                return None;
            }
            let mut block: *mut c_void = null_mut();
            let ok = CreateEnvironmentBlock(&mut block, token, 0);
            CloseHandle(token);
            if ok == 0 || block.is_null() {
                return None;
            }
            let mut vars = Vec::new();
            let mut p = block as *const u16;
            loop {
                let len = (0..).take_while(|&i| *p.add(i) != 0).count();
                if len == 0 {
                    break;
                }
                let entry = String::from_utf16_lossy(std::slice::from_raw_parts(p, len));
                // Names may start with '=' (per-drive folders such as "=C:"); split after it.
                if let Some(eq) = entry[1..].find('=').map(|i| i + 1) {
                    vars.push((entry[..eq].to_string(), entry[eq + 1..].to_string()));
                }
                p = p.add(len + 1);
            }
            DestroyEnvironmentBlock(block);
            Some(vars)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_running_claude_is_recognised() {
        assert!(from_running_claude("CLAUDECODE"));
        assert!(from_running_claude("CLAUDE_CODE_SESSION_ID"));
        assert!(from_running_claude("CLAUDE_AGENT_SDK_VERSION"));
        // The user's own settings stay.
        assert!(!from_running_claude("CLAUDE_CODE_USE_BEDROCK"));
        assert!(!from_running_claude("ANTHROPIC_API_KEY"));
        assert!(!from_running_claude("PATH"));
    }

    #[test]
    fn a_session_gets_the_users_variables_and_none_of_a_host_claude() {
        let vars = for_session();
        let has = |k: &str| vars.iter().any(|(n, _)| n.eq_ignore_ascii_case(k));
        assert!(has("PATH"), "{vars:?}");
        if cfg!(windows) {
            assert!(has("USERPROFILE") && has("SystemRoot"));
        }
        assert!(!has("CLAUDECODE") && !has("CLAUDE_CODE_SESSION_ID"));
    }
}
