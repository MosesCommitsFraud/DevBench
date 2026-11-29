//! Where the daemon listens: a local socket only the user can reach, never a network port.
//!
//! - Windows: the named pipe `\\.\pipe\devbenchd-<user name>`. The daemon creates it as the
//!   first instance with an access list for the user only; a client checks that the process
//!   behind the pipe runs as the same user before it talks to it, so another user cannot
//!   squat the name.
//! - Linux: `$XDG_RUNTIME_DIR/devbench/devbenchd.sock` (that folder belongs to the user alone),
//!   else the same name under the user's local data folder. The folder is created with mode
//!   0700 and the socket with 0600.
//! - macOS: under `~/Library/Application Support/devbench/`.
//!
//! `DEVBENCHD_ENDPOINT` overrides it, for tests and for running two daemons side by side.

use std::path::PathBuf;

pub const ENV_OVERRIDE: &str = "DEVBENCHD_ENDPOINT";

/// The daemon's address on this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Endpoint {
    /// A Windows named pipe, e.g. `\\.\pipe\devbenchd-alice`.
    Pipe(String),
    /// A Unix domain socket.
    Socket(PathBuf),
}

impl std::fmt::Display for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Endpoint::Pipe(name) => f.write_str(name),
            Endpoint::Socket(path) => write!(f, "{}", path.display()),
        }
    }
}

/// The endpoint of the current user's daemon.
pub fn default() -> Endpoint {
    if let Ok(over) = std::env::var(ENV_OVERRIDE)
        && !over.is_empty()
    {
        return parse(&over);
    }
    if cfg!(windows) {
        let user = std::env::var("USERNAME").unwrap_or_else(|_| "user".into());
        Endpoint::Pipe(pipe_name(&user))
    } else {
        let base = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(dirs::data_local_dir)
            .unwrap_or_else(std::env::temp_dir);
        Endpoint::Socket(base.join("devbench").join("devbenchd.sock"))
    }
}

/// `\\.\pipe\...` names a pipe, anything else a socket path.
pub fn parse(text: &str) -> Endpoint {
    if text.starts_with(r"\\.\pipe\") {
        Endpoint::Pipe(text.to_string())
    } else {
        Endpoint::Socket(PathBuf::from(text))
    }
}

/// A pipe name from a user name: characters a pipe name cannot hold become `_`.
fn pipe_name(user: &str) -> String {
    let safe: String =
        user.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '.' { c } else { '_' }).collect();
    format!(r"\\.\pipe\devbenchd-{safe}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pipe_names_are_safe() {
        assert_eq!(pipe_name("alice"), r"\\.\pipe\devbenchd-alice");
        assert_eq!(pipe_name("Jörg Müller"), r"\\.\pipe\devbenchd-Jörg_Müller");
        assert_eq!(pipe_name(r"DOMAIN\bob"), r"\\.\pipe\devbenchd-DOMAIN_bob");
    }

    #[test]
    fn parses_both_kinds() {
        assert_eq!(parse(r"\\.\pipe\x"), Endpoint::Pipe(r"\\.\pipe\x".into()));
        assert_eq!(
            parse("/run/user/1000/devbench/devbenchd.sock"),
            Endpoint::Socket("/run/user/1000/devbench/devbenchd.sock".into())
        );
    }
}
