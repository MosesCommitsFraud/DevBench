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
    /// The lane's pull request as devbenchd last saw it on GitHub.
    #[serde(default)]
    pub pr: Option<LanePr>,
    /// Seconds since 1970 (UTC).
    pub created: u64,
}

/// A lane's pull request and its checks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanePr {
    pub number: u64,
    pub url: String,
    pub state: PrState,
    pub draft: bool,
    pub checks: Checks,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrState {
    Open,
    Merged,
    Closed,
}

/// How many of a pull request's checks passed, failed, or are still running (skipped ones
/// are not counted).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checks {
    pub passed: u32,
    pub failed: u32,
    pub pending: u32,
}

/// What running a lane's checks gave: each line of the project's `checks`, in order, until the
/// first that fails.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CheckReport {
    pub checks: Vec<CheckRun>,
    pub passed: bool,
}

impl CheckReport {
    /// The first line that did not pass.
    pub fn failed(&self) -> Option<&CheckRun> {
        self.checks.iter().find(|c| !matches!(c.result, CheckResult::Passed))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CheckRun {
    pub command: String,
    pub result: CheckResult,
    pub seconds: f32,
    /// The end of what it printed.
    pub output: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum CheckResult {
    Passed,
    Failed {
        code: Option<i32>,
    },
    TimedOut,
    /// An earlier line failed.
    NotRun,
}

/// What shipping a lane did.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShipReport {
    pub checks: CheckReport,
    /// The branch went to GitHub.
    pub pushed: bool,
    /// Its pull request, new or the one it had.
    pub pr: Option<LanePr>,
    /// The pull request was opened now.
    pub created: bool,
    /// What happened, in a sentence for the user or the agent.
    pub message: String,
}

/// What `lane.remove_merged` did with one lane whose pull request is merged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cleanup {
    pub lane: LaneId,
    pub branch: String,
    /// Why it stayed; `None` when it was removed.
    pub kept: Option<String>,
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
    /// A pull request's branch, also one made elsewhere: the lane works on that pull request.
    PullRequest { number: u64 },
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
