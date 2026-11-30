//! Source control per session in devbenchd. It keeps each session's git state (see vcs.rs) and
//! sends `vcs.updated` when it changes: after the agent's prompts, tools and turns, and when files
//! in the folder change, at most once a second per session. When a Claude session gets a prompt,
//! a snapshot of the working tree is kept, so "last prompt" shows what the agent changed for it.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use devbench_proto::{Event, Request, Response, SessionId, SessionInfo, VcsState};
use notify::{RecursiveMode, Watcher};

use crate::daemon::Daemon;
use crate::vcs;

/// The shortest time between two computations of one session's state.
const SETTLE: Duration = Duration::from_secs(1);

#[derive(Default)]
pub struct VcsTracker {
    /// The state each client was last sent.
    last: Mutex<HashMap<SessionId, VcsState>>,
    /// Sessions whose state is computed again shortly.
    pending: Mutex<HashSet<SessionId>>,
    /// One watcher per repository, with the sessions working in it.
    watchers: Mutex<HashMap<PathBuf, RootWatch>>,
}

struct RootWatch {
    _watcher: notify::RecommendedWatcher,
    sessions: Arc<Mutex<Vec<SessionId>>>,
}

/// Changes in these folders of the repository say nothing about the work (git's own files,
/// build output).
fn worth_a_look(root: &Path, path: &Path) -> bool {
    let inside = path.strip_prefix(root).unwrap_or(path);
    !inside.components().any(|c| matches!(c.as_os_str().to_str(), Some(".git" | "target" | "node_modules")))
}

impl Daemon {
    /// The source control requests, which wait for git: run them off the async threads.
    pub fn vcs_request(self: &Arc<Self>, request: Request) -> Result<Response> {
        Ok(match request {
            Request::VcsState { session } => Response::Vcs(self.vcs_refresh(session)?.map(Box::new)),
            Request::VcsDiff { session, scope, ignore_whitespace } => {
                let info = self.info(session)?;
                let dir = PathBuf::from(&info.cwd);
                let base = self.vcs_base(&info, &dir);
                Response::Diff(vcs::diff(&dir, session, &scope, base.as_deref(), ignore_whitespace)?)
            }
            Request::VcsCommit(c) => {
                let info = self.info(c.session)?;
                if info.lane.is_some() {
                    bail!("In a lane the agent commits and ship pushes; commit from the app in other sessions.");
                }
                vcs::commit(Path::new(&info.cwd), &c.paths, &c.message, c.push)?;
                log::info!("session {}: committed {} files", c.session, c.paths.len());
                Response::Vcs(self.vcs_refresh(c.session)?.map(Box::new))
            }
            other => bail!("not a source control request: {other:?}"),
        })
    }

    /// The base branch: the lane's, else the remote's default branch.
    fn vcs_base(&self, info: &SessionInfo, dir: &Path) -> Option<String> {
        info.lane
            .and_then(|l| self.store.lanes().ok()?.into_iter().find(|x| x.id == l))
            .and_then(|l| self.repo_project(l.repo).ok())
            .map(|p| p.base)
            .or_else(|| crate::merge_lock::branches(dir).1)
    }

    fn vcs_compute(&self, id: SessionId) -> Result<Option<VcsState>> {
        let info = self.info(id)?;
        let dir = PathBuf::from(&info.cwd);
        let Some(root) = vcs::root(&dir) else { return Ok(None) };
        let st = vcs::status(&dir).context("reading git status")?;
        let base = self.vcs_base(&info, &dir);
        let (ahead_base, behind_base) = base.as_deref().and_then(|b| vcs::ahead_behind(&dir, b)).unwrap_or((0, 0));
        let pr = info.lane.and_then(|l| self.store.lanes().ok()?.into_iter().find(|x| x.id == l)).and_then(|l| l.pr);
        Ok(Some(VcsState {
            session: id,
            root: root.display().to_string(),
            branch: st.branch,
            upstream: st.upstream,
            ahead: st.ahead,
            behind: st.behind,
            base,
            ahead_base,
            behind_base,
            files: st.files,
            pr,
            checkpoints: vcs::checkpoints(&dir, id).len() as u32,
        }))
    }

    /// Computes the session's state now; clients hear of it when it changed.
    pub fn vcs_refresh(&self, id: SessionId) -> Result<Option<VcsState>> {
        let state = self.vcs_compute(id)?;
        if let Some(s) = &state {
            let mut last = self.vcs.last.lock().unwrap();
            if last.get(&id) != Some(s) {
                last.insert(id, s.clone());
                let _ = self.events.send(Event::VcsUpdated(Box::new(s.clone())));
            }
        }
        Ok(state)
    }

    /// Computes the session's state again shortly, once for everything that happens meanwhile.
    pub fn vcs_soon(self: &Arc<Self>, id: SessionId) {
        if !self.vcs.pending.lock().unwrap().insert(id) {
            return;
        }
        let d = Arc::downgrade(self);
        std::thread::spawn(move || {
            std::thread::sleep(SETTLE);
            let Some(d) = d.upgrade() else { return };
            d.vcs.pending.lock().unwrap().remove(&id);
            if let Err(e) = d.vcs_refresh(id) {
                log::debug!("session {id}: git state: {e:#}");
            }
        });
    }

    /// A prompt was sent: keep a snapshot to compare the agent's changes with.
    pub fn vcs_prompt(&self, info: &SessionInfo) {
        let dir = Path::new(&info.cwd);
        if vcs::root(dir).is_some()
            && let Err(e) = vcs::checkpoint(dir, info.id)
        {
            log::warn!("session {}: snapshot: {e:#}", info.id);
        }
    }

    /// Watches the session's repository for file changes while it runs.
    pub fn vcs_watch(self: &Arc<Self>, id: SessionId, cwd: &str) {
        let Some(root) = vcs::root(Path::new(cwd)) else { return };
        let mut watchers = self.vcs.watchers.lock().unwrap();
        if let Some(w) = watchers.get(&root) {
            w.sessions.lock().unwrap().push(id);
            return;
        }
        let sessions = Arc::new(Mutex::new(vec![id]));
        let (d, s): (Weak<Daemon>, _) = (Arc::downgrade(self), sessions.clone());
        let top = root.clone();
        let handler = move |event: notify::Result<notify::Event>| {
            let Ok(event) = event else { return };
            if matches!(event.kind, notify::EventKind::Access(_)) || !event.paths.iter().any(|p| worth_a_look(&top, p))
            {
                return;
            }
            let Some(d) = d.upgrade() else { return };
            for id in s.lock().unwrap().clone() {
                d.vcs_soon(id);
            }
        };
        match notify::recommended_watcher(handler) {
            Ok(mut w) => match w.watch(&root, RecursiveMode::Recursive) {
                Ok(()) => {
                    watchers.insert(root, RootWatch { _watcher: w, sessions });
                }
                Err(e) => log::debug!("watching {}: {e}", root.display()),
            },
            Err(e) => log::debug!("watching {}: {e}", root.display()),
        }
    }

    /// The session ended: no more watching for it.
    pub fn vcs_unwatch(&self, id: SessionId) {
        let mut watchers = self.vcs.watchers.lock().unwrap();
        watchers.retain(|_, w| {
            let mut s = w.sessions.lock().unwrap();
            s.retain(|x| *x != id);
            !s.is_empty()
        });
    }

    /// The session was removed: its snapshots and state go too.
    pub fn vcs_forget(&self, info: &SessionInfo) {
        vcs::drop_checkpoints(Path::new(&info.cwd), info.id);
        self.vcs.last.lock().unwrap().remove(&info.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_output_and_git_files_are_not_worth_a_look() {
        let root = Path::new("/home/me/target/w");
        assert!(worth_a_look(root, Path::new("/home/me/target/w/src/main.rs")), "only inside the repository");
        assert!(!worth_a_look(root, Path::new("/home/me/target/w/target/debug/x")));
        assert!(!worth_a_look(root, Path::new("/home/me/target/w/.git/index")));
        assert!(!worth_a_look(root, Path::new("/home/me/target/w/web/node_modules/a/b.js")));
    }
}
