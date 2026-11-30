//! Pull requests of the known repositories: what devbenchd fetches through `gh`, keeps, and sends
//! on as it changes, and what the user can do with them from the app. devbenchd asks GitHub for
//! a repository's open pull requests every minute while one has checks running, else every five
//! minutes, and waits longer (up to 15 minutes) after errors.

use serde::{Deserialize, Serialize};

use crate::{Checks, FileDiff, LaneId, RepoId};

/// A pull request of a known repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PrRef {
    pub repo: RepoId,
    pub number: u64,
}

/// An open pull request, for the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrInfo {
    pub repo: RepoId,
    pub number: u64,
    pub title: String,
    pub url: String,
    pub author: String,
    pub draft: bool,
    /// `None` while no review is required or given.
    pub review: Option<ReviewDecision>,
    pub checks: Checks,
    pub mergeable: Mergeable,
    /// The base moved on since the branch left it.
    pub behind: bool,
    pub additions: u32,
    pub deletions: u32,
    pub head: String,
    pub base: String,
    pub labels: Vec<String>,
    /// Who is asked to review it.
    pub review_requests: Vec<String>,
    /// ISO 8601, as GitHub gives it.
    pub updated: String,
    /// The lane working on its branch, if any.
    pub lane: Option<LaneId>,
    /// Sessions that are woken when its checks fail, it conflicts, or comments come in.
    #[serde(default)]
    pub watchers: Vec<crate::SessionId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewDecision {
    Approved,
    ChangesRequested,
    ReviewRequired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mergeable {
    Mergeable,
    Conflicting,
    /// GitHub has not worked it out yet.
    Unknown,
}

/// Open pull requests of one repository or of all, last changed first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrList {
    pub prs: Vec<PrInfo>,
    /// The signed-in user, for "mine" and "review requested from me".
    pub login: Option<String>,
    /// Repositories whose pull requests could not be fetched, with the reason.
    pub failed: Vec<(RepoId, String)>,
}

/// A pull request with its conversation, checks, commits and changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrDetail {
    pub pr: PrInfo,
    pub body: String,
    pub comments: Vec<PrComment>,
    pub reviews: Vec<PrReview>,
    /// Comments on lines of the changes, with the answers to them.
    pub review_comments: Vec<ReviewComment>,
    pub checks: Vec<PrCheck>,
    pub commits: Vec<PrCommit>,
    pub files: Vec<FileDiff>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrComment {
    pub author: String,
    pub body: String,
    pub created: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrReview {
    pub author: String,
    /// `APPROVED`, `CHANGES_REQUESTED`, `COMMENTED`, ...
    pub state: String,
    pub body: String,
    pub submitted: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewComment {
    pub id: u64,
    pub author: String,
    pub body: String,
    pub path: String,
    /// The line in the changed file; `None` when the code moved on since.
    pub line: Option<u32>,
    /// The comment this one answers.
    pub reply_to: Option<u64>,
    pub created: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrCheck {
    pub name: String,
    pub result: CheckState,
    /// Where its log is.
    pub url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckState {
    Passed,
    Failed,
    Running,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrCommit {
    pub sha: String,
    pub subject: String,
}

/// Work on a pull request the user hands to an agent. devbenchd finds or makes the lane on its
/// branch, takes the lane's agent (or starts one), and writes a prepared task into the session's
/// input; the user reads it and sends it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrTask {
    /// A lane on the pull request's branch, also for pull requests made elsewhere.
    Checkout,
    /// The failing checks with the end of their logs.
    FixCi,
    /// The comments of others, with file and line.
    AddressComments,
    /// Merge the base in and resolve the conflicts. Without conflicts devbenchd updates the
    /// branch itself.
    ResolveConflicts,
    /// A new session in the pull request's worktree, with its title, description and files as
    /// context, for a question.
    Question,
}

/// What handing work to an agent did.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HandOff {
    pub lane: Option<crate::LaneInfo>,
    pub session: Option<crate::SessionId>,
    /// The task written into the session's input, not sent.
    pub text: Option<String>,
    /// What happened, in a sentence for the user.
    pub message: String,
}

/// What the user does with a pull request from the app. Agents get none of these.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrAction {
    /// Ready for review.
    Ready,
    /// Back to draft.
    Draft,
    /// Squash and merge; only with every check passed and no conflict.
    SquashMerge,
    /// Merges the base into the branch on GitHub.
    UpdateBranch,
    Close,
}
