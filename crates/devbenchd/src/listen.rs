//! The daemon's endpoint: a named pipe or a Unix socket only the user can open. Opening it is
//! also the check that no other devbenchd of this user runs.

use std::sync::Arc;

use anyhow::{Result, bail};
use devbench_proto::endpoint::Endpoint;

use crate::daemon::Daemon;

/// Fails at once, before anything is served, when the endpoint is taken.
pub async fn bind(endpoint: &Endpoint) -> Result<Listener> {
    match endpoint {
        #[cfg(windows)]
        Endpoint::Pipe(name) => windows::bind(name),
        #[cfg(unix)]
        Endpoint::Socket(path) => unix::bind(path).await,
        other => bail!("{other} is not an endpoint this system supports"),
    }
}

pub enum Listener {
    #[cfg(windows)]
    Pipe(windows::PipeListener),
    #[cfg(unix)]
    Socket(tokio::net::UnixListener, std::path::PathBuf),
}

impl Listener {
    pub async fn serve(self, daemon: Arc<Daemon>) -> Result<()> {
        match self {
            #[cfg(windows)]
            Listener::Pipe(p) => p.serve(daemon).await,
            #[cfg(unix)]
            Listener::Socket(ref l, _) => loop {
                let (stream, _) = anyhow::Context::context(l.accept().await, "accepting a connection")?;
                tokio::spawn(crate::conn::handle(daemon.clone(), stream));
            },
        }
    }
}

#[cfg(unix)]
impl Drop for Listener {
    fn drop(&mut self) {
        let Listener::Socket(_, path) = self;
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(unix)]
mod unix {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    use std::path::Path;

    use anyhow::{Context, Result, bail};
    use tokio::net::{UnixListener, UnixStream};

    use super::Listener;

    pub async fn bind(path: &Path) -> Result<Listener> {
        if let Some(dir) = path.parent() {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .with_context(|| format!("creating {}", dir.display()))?;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
        if path.exists() {
            if UnixStream::connect(path).await.is_ok() {
                bail!("devbenchd is already running ({}).", path.display());
            }
            std::fs::remove_file(path).with_context(|| format!("removing the stale {}", path.display()))?;
        }
        let listener = UnixListener::bind(path).with_context(|| format!("listening on {}", path.display()))?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        Ok(Listener::Socket(listener, path.to_path_buf()))
    }
}

#[cfg(windows)]
mod windows {
    use std::sync::Arc;

    use anyhow::{Result, bail};
    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};

    use super::Listener;
    use crate::conn;
    use crate::daemon::Daemon;
    use devbench_client::winsec::UserOnly;

    pub struct PipeListener {
        name: String,
        security: UserOnly,
        first: NamedPipeServer,
    }

    const ERROR_ACCESS_DENIED: i32 = 5;

    pub fn bind(name: &str) -> Result<Listener> {
        let security = UserOnly::new()?;
        // The first instance fails when the pipe exists: another devbenchd of this user, or a
        // pipe of that name someone else created.
        let first = match create(name, &security, true) {
            Ok(p) => p,
            Err(e) if e.raw_os_error() == Some(ERROR_ACCESS_DENIED) => {
                bail!("devbenchd is already running ({name}), or another program holds that pipe.")
            }
            Err(e) => return Err(e.into()),
        };
        Ok(Listener::Pipe(PipeListener { name: name.to_string(), security, first }))
    }

    fn create(name: &str, security: &UserOnly, first: bool) -> std::io::Result<NamedPipeServer> {
        // SAFETY: the security attributes live in `security`, which outlives the call.
        unsafe {
            ServerOptions::new()
                .first_pipe_instance(first)
                .reject_remote_clients(true)
                .create_with_security_attributes_raw(name, security.as_ptr())
        }
    }

    impl PipeListener {
        pub async fn serve(self, daemon: Arc<Daemon>) -> Result<()> {
            let mut server = self.first;
            loop {
                server.connect().await?;
                let connected = server;
                // The next instance exists before this one is handed off, so a client never
                // finds the pipe missing.
                server = create(&self.name, &self.security, false)?;
                tokio::spawn(conn::handle(daemon.clone(), connected));
            }
        }
    }
}
