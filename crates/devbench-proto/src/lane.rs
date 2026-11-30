//! Lanes: one worktree on its own branch per piece of work, with its own ports and its own agent.

use serde::{Deserialize, Serialize};

use crate::{RepoId, Runner, SessionId};

pub type LaneId = u64;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LaneInfo {
    pub id: LaneId,
    pub repo: RepoId,
    /// The branch, which also names the lane's folder.
    pub branch: String,
    /// The worktree, under the sandbox root.
    pub path: String,
    /// The GitHub issue the lane works on, once it has one.
    pub issue: Option<u64>,
    pub title: String,
    /// Lane n runs app `a` on `a.port + 10 * n`; 0 is the main checkout.
    pub slot: u16,
    pub ports: Vec<AppPort>,
    /// The agent's session, if one was started.
    pub session: Option<SessionId>,
    /// The session running the project's setup, if it has any.
    pub setup_session: Option<SessionId>,
    /// The ticket the agent wrote for a lane made from a description, until it is an issue.
    #[serde(default)]
    pub brief: Option<Brief>,
    /// The user accepted the brief (or the project needs no review).
    #[serde(default)]
    pub brief_approved: bool,
    /// Seconds since 1970 (UTC).
    pub created: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppPort {
    pub app: String,
    pub port: u16,
}

/// A lane with what its worktree holds that is not on the base yet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LaneState {
    pub lane: LaneInfo,
    pub changed: usize,
    pub untracked: usize,
    pub ahead: usize,
    pub behind: usize,
    /// Commits on no remote yet.
    pub unpushed: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CreateLane {
    pub repo: RepoId,
    pub from: LaneFrom,
    /// Whether to start Claude in the lane, and how.
    pub agent: Option<Runner>,
    #[serde(default)]
    pub confirmed_direct: bool,
    pub cols: u16,
    pub rows: u16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "from", rename_all = "snake_case")]
pub enum LaneFrom {
    /// An existing GitHub issue: the branch carries its number, the agent gets it as its task.
    Issue { number: u64 },
    /// No ticket: a name for the branch. The agent starts without a task.
    Free { name: String },
    /// What the user wants, in their words. The agent writes the ticket for it
    /// ([`Brief`]); when it becomes a GitHub issue follows the project's ticket rule.
    Describe { text: String },
}

/// A ticket before it is a GitHub issue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Brief {
    pub title: String,
    /// One or two sentences: what should be true afterwards.
    pub goal: String,
    /// What must hold when the work is done.
    pub done_when: Vec<String>,
}

impl Brief {
    /// The issue text on GitHub.
    pub fn body(&self) -> String {
        let mut b = format!(
            "## Goal

{}

## Done when

",
            self.goal.trim()
        );
        for d in &self.done_when {
            b.push_str(&format!(
                "- [ ] {}
",
                d.trim()
            ));
        }
        b
    }
}
