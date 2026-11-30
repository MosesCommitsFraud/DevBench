//! Usage as the app gets it: the agents' sessions tied to DevBench's repositories, lanes and
//! sessions, so the app can show usage by repository and by session.

use std::collections::HashMap;

use anyhow::Result;
use devbench_proto::{LaneId, SessionId, SessionKind, UsageProvider, UsageSummary, UsageWindow};

use crate::daemon::Daemon;

impl Daemon {
    pub(crate) fn usage_summary(&self, window: &UsageWindow) -> Result<UsageSummary> {
        let mut summary = self.usage.summary(window).map_err(anyhow::Error::msg)?;
        let repos = self.store.repos()?;
        let lanes = self.store.lanes()?;
        // Claude Code's own session id → the DevBench session that ran it
        let ours: HashMap<String, (SessionId, Option<LaneId>)> = self
            .list()
            .into_iter()
            .filter_map(|info| match &info.kind {
                SessionKind::Claude { claude_session } => Some((claude_session.clone(), (info.id, info.lane))),
                SessionKind::Shell { .. } => None,
            })
            .collect();
        let lane_folders: Vec<_> = lanes.iter().map(|l| (l.id, l.repo, folder(&l.path))).collect();
        // a repository's own checkout, and the folder its lanes go in (also once a lane is gone)
        let repo_folders: Vec<_> = repos
            .iter()
            .flat_map(|r| {
                let lanes = self.sandbox_root.join(crate::lanes::safe(&r.name));
                [(r.id, folder(&r.path)), (r.id, folder(&lanes.display().to_string()))]
            })
            .collect();
        for s in &mut summary.sessions {
            if s.provider == UsageProvider::Claude
                && let Some((id, lane)) = ours.get(&s.session)
            {
                s.devbench_session = Some(*id);
                s.lane = *lane;
            }
            let at = folder(&s.folder);
            if s.lane.is_none() {
                s.lane = lane_folders.iter().find(|(_, _, f)| inside(&at, f)).map(|(id, _, _)| *id);
            }
            s.repo = s.lane.and_then(|l| lane_folders.iter().find(|(id, _, _)| *id == l).map(|(_, repo, _)| *repo));
            if s.repo.is_none() {
                // the innermost folder wins: a repository inside another one's folder is its own
                s.repo =
                    repo_folders.iter().filter(|(_, f)| inside(&at, f)).max_by_key(|(_, f)| f.len()).map(|(id, _)| *id);
            }
        }
        Ok(summary)
    }
}

/// A folder as it is compared: forward slashes, no slash at the end, on Windows in lower case.
fn folder(path: &str) -> String {
    let path = path.replace('\\', "/");
    let path = path.trim_end_matches('/');
    if cfg!(windows) { path.to_lowercase() } else { path.to_string() }
}

/// `at` is `root` or lies in it.
fn inside(at: &str, root: &str) -> bool {
    !root.is_empty() && (at == root || at.strip_prefix(root).is_some_and(|rest| rest.starts_with('/')))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_are_inside_their_root_only() {
        assert!(inside(&folder("/work/app/"), &folder("/work/app")));
        assert!(inside(&folder("/work/app/src"), &folder("/work/app")));
        assert!(!inside(&folder("/work/app-two"), &folder("/work/app")), "a longer name is another folder");
        assert!(!inside(&folder("/work/app"), ""));
        if cfg!(windows) {
            assert!(inside(&folder(r"C:\Work\App\src"), &folder("c:/work/app")));
        }
    }
}
