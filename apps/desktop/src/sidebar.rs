//! What the sidebar lists, in order: each repository with its lanes (newest first) and any
//! further sessions of a lane under it, then the sessions that belong to no lane.

use std::collections::HashMap;

use devbench_proto::lane::LaneInfo;
use devbench_proto::project::RepoInfo;
use devbench_proto::vcs::VcsState;
use devbench_proto::{SessionId, SessionInfo};

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    Repo(RepoInfo),
    /// A lane; its row stands for the lane's agent session, when it has one.
    Lane {
        lane: Box<LaneInfo>,
        session: Option<SessionInfo>,
    },
    /// A further session of the lane above.
    LaneSession(SessionInfo),
    /// The header above the sessions without a lane, shown when there are repositories.
    FreeHeader,
    Session(SessionInfo),
}

pub fn rows(repos: &[RepoInfo], lanes: &[LaneInfo], sessions: &[SessionInfo]) -> Vec<Row> {
    let by_id: HashMap<SessionId, &SessionInfo> = sessions.iter().map(|s| (s.id, s)).collect();
    let mut out = Vec::new();
    let mut repos: Vec<&RepoInfo> = repos.iter().collect();
    repos.sort_by_key(|r| r.name.to_lowercase());
    for repo in &repos {
        out.push(Row::Repo((*repo).clone()));
        let mut own: Vec<&LaneInfo> = lanes.iter().filter(|l| l.repo == repo.id).collect();
        own.sort_by_key(|l| std::cmp::Reverse(l.id));
        for lane in own {
            let main = lane.session.and_then(|id| by_id.get(&id)).map(|s| (*s).clone());
            out.push(Row::Lane { lane: Box::new(lane.clone()), session: main });
            let mut more: Vec<&SessionInfo> =
                sessions.iter().filter(|s| s.lane == Some(lane.id) && Some(s.id) != lane.session).collect();
            more.sort_by_key(|s| std::cmp::Reverse(s.id));
            out.extend(more.into_iter().map(|s| Row::LaneSession(s.clone())));
        }
    }
    // A session whose lane is gone is listed with the free ones rather than lost.
    let known_lane = |s: &SessionInfo| s.lane.is_some_and(|id| lanes.iter().any(|l| l.id == id));
    let lane_sessions: Vec<SessionId> = lanes.iter().filter_map(|l| l.session).collect();
    let mut free: Vec<&SessionInfo> =
        sessions.iter().filter(|s| !known_lane(s) && !lane_sessions.contains(&s.id)).collect();
    free.sort_by_key(|s| std::cmp::Reverse(s.id));
    if !repos.is_empty() && !free.is_empty() {
        out.push(Row::FreeHeader);
    }
    out.extend(free.into_iter().map(|s| Row::Session(s.clone())));
    out
}

/// What a session's row shows on its right: the branch, if the folder has one, and how many
/// files changed.
pub fn git_note(vcs: Option<&VcsState>) -> Option<String> {
    let vcs = vcs?;
    let changed = vcs.files.len();
    match (&vcs.branch, changed) {
        (Some(b), 0) => Some(b.clone()),
        (Some(b), n) => Some(format!("{b} · {n}")),
        (None, 0) => None,
        (None, n) => Some(n.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use devbench_proto::{Runner, SessionKind, Status};

    fn repo(id: u64, name: &str) -> RepoInfo {
        RepoInfo { id, name: name.into(), path: format!("/srv/{name}"), github: None, has_project_file: false }
    }

    fn lane(id: u64, repo: u64, session: Option<u64>) -> LaneInfo {
        LaneInfo {
            id,
            repo,
            branch: format!("{id}-work"),
            path: format!("/srv/lanes/{id}"),
            issue: None,
            title: format!("lane {id}"),
            slot: id as u16,
            ports: Vec::new(),
            session,
            setup_session: None,
            brief: None,
            brief_approved: false,
            pr: None,
            created: 0,
        }
    }

    fn session(id: u64, lane: Option<u64>) -> SessionInfo {
        SessionInfo {
            id,
            title: format!("s{id}"),
            cwd: "/srv/x".into(),
            kind: SessionKind::Shell { argv: Vec::new() },
            runner: Runner::Direct,
            status: Status::Running,
            cols: 80,
            rows: 24,
            created: 0,
            lane,
        }
    }

    fn shape(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|r| match r {
                Row::Repo(r) => format!("repo {}", r.name),
                Row::Lane { lane, session } => format!("lane {} ({:?})", lane.id, session.as_ref().map(|s| s.id)),
                Row::LaneSession(s) => format!("  session {}", s.id),
                Row::FreeHeader => "sessions".into(),
                Row::Session(s) => format!("session {}", s.id),
            })
            .collect()
    }

    #[test]
    fn repositories_hold_their_lanes_and_free_sessions_come_last() {
        let repos = [repo(2, "web"), repo(1, "api")];
        let lanes = [lane(1, 1, Some(10)), lane(2, 1, Some(11)), lane(3, 2, None)];
        let sessions = [session(10, Some(1)), session(11, Some(2)), session(12, Some(2)), session(13, None)];
        assert_eq!(
            shape(&rows(&repos, &lanes, &sessions)),
            [
                "repo api",
                "lane 2 (Some(11))",
                "  session 12",
                "lane 1 (Some(10))",
                "repo web",
                "lane 3 (None)",
                "sessions",
                "session 13",
            ]
        );
    }

    #[test]
    fn without_repositories_the_sessions_stand_alone() {
        let sessions = [session(1, None), session(2, Some(99))];
        assert_eq!(shape(&rows(&[], &[], &sessions)), ["session 2", "session 1"]);
    }

    #[test]
    fn the_git_note_names_branch_and_changes() {
        let mut v = VcsState {
            session: 1,
            root: "/srv/x".into(),
            branch: Some("main".into()),
            upstream: None,
            ahead: 0,
            behind: 0,
            base: None,
            ahead_base: 0,
            behind_base: 0,
            files: Vec::new(),
            pr: None,
            checkpoints: 0,
        };
        assert_eq!(git_note(Some(&v)).as_deref(), Some("main"));
        v.files.push(devbench_proto::vcs::FileChange {
            path: "a".into(),
            old_path: None,
            kind: devbench_proto::vcs::ChangeKind::Modified,
            added: Some(1),
            removed: Some(0),
        });
        assert_eq!(git_note(Some(&v)).as_deref(), Some("main · 1"));
        assert_eq!(git_note(None), None);
    }
}
