//! An isolated session's door to devbenchd: a socket of its own in the session's folder, the
//! only one the sandbox lets it reach. Through it the session reports its hooks and uses its
//! lane's tools (check, ship, ticket, watching its pull request), for itself alone: it cannot
//! start, see or type into other sessions, which the daemon's main endpoint would allow.

use std::path::Path;
use std::sync::Arc;

use anyhow::{Result, bail};
use devbench_proto::{Request, SessionId};

use crate::daemon::Daemon;

impl Daemon {
    /// Whether a request through `session`'s door may pass.
    pub(crate) fn door_permits(&self, session: SessionId, request: &Request) -> Result<()> {
        let info = self.info(session)?;
        let lane = info.lane;
        let lane_repo = lane.and_then(|l| self.lane(l).ok()).map(|l| l.repo);
        let ok = match request {
            Request::Hook { session: s, .. }
            | Request::LaneOfSession { session: s }
            | Request::LaneTicket { session: s, .. }
            | Request::PrWatch { session: s, .. } => *s == session,
            Request::RepoProject { repo } => Some(*repo) == lane_repo,
            Request::LaneCheck { lane: l } | Request::LaneShip { lane: l } => Some(*l) == lane,
            _ => false,
        };
        if !ok {
            bail!(
                "Not from inside the sandbox: a session reports its own hooks and uses its lane's tools, nothing else."
            );
        }
        Ok(())
    }

    /// Opens `session`'s door at `path`, replacing one left from before.
    #[cfg(unix)]
    pub(crate) fn open_door(self: &Arc<Self>, session: SessionId, path: &Path) -> Result<()> {
        use std::os::unix::fs::PermissionsExt;

        use anyhow::Context;

        self.close_door(session);
        let _ = std::fs::remove_file(path);
        let std_listener = std::os::unix::net::UnixListener::bind(path)
            .with_context(|| format!("opening the session's door {}", path.display()))?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        std_listener.set_nonblocking(true)?;
        let runtime = tokio::runtime::Handle::try_current().context("devbenchd's runtime")?;
        let daemon = self.clone();
        let task = runtime.spawn(async move {
            let listener = match tokio::net::UnixListener::from_std(std_listener) {
                Ok(l) => l,
                Err(e) => return log::warn!("session {session}: door: {e}"),
            };
            loop {
                match listener.accept().await {
                    Ok((stream, _)) => {
                        tokio::spawn(crate::conn::handle_door(daemon.clone(), stream, session));
                    }
                    Err(e) => return log::warn!("session {session}: door: {e}"),
                }
            }
        });
        self.doors.lock().unwrap().insert(session, (task.abort_handle(), path.to_path_buf()));
        Ok(())
    }

    #[cfg(not(unix))]
    pub(crate) fn open_door(self: &Arc<Self>, _session: SessionId, _path: &Path) -> Result<()> {
        bail!("Isolated sessions need Linux.")
    }

    /// Closes the door when the session ended.
    pub(crate) fn close_door(&self, session: SessionId) {
        if let Some((task, path)) = self.doors.lock().unwrap().remove(&session) {
            task.abort();
            let _ = std::fs::remove_file(path);
        }
    }
}
