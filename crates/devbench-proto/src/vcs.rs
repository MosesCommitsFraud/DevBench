//! Source control per session: what devbenchd knows about the git folder a session works in
//! (branch, changed files, commits ahead and behind, the pull request), the diffs it shows, and
//! commits from the app for sessions outside lanes. Clients never run git themselves.

use serde::{Deserialize, Serialize};

use crate::{LanePr, SessionId};

/// A session's git folder as it is now. devbenchd sends it as `vcs.updated` when it changes:
/// after the agent's turns and tools, and when files change (at most once a second).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VcsState {
    pub session: SessionId,
    /// The repository's top folder.
    pub root: String,
    /// `None` when no branch is checked out (detached).
    pub branch: Option<String>,
    pub upstream: Option<String>,
    /// Commits ahead of and behind the upstream.
    pub ahead: u32,
    pub behind: u32,
    /// The branch pull requests go to, and commits ahead of and behind it.
    pub base: Option<String>,
    pub ahead_base: u32,
    pub behind_base: u32,
    /// Changed, new and deleted files against the last commit.
    pub files: Vec<FileChange>,
    /// The branch's pull request, for a lane.
    pub pr: Option<LanePr>,
    /// How many prompts have a snapshot to compare with ("last prompt").
    pub checkpoints: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChange {
    pub path: String,
    /// Where a renamed or copied file came from.
    pub old_path: Option<String>,
    pub kind: ChangeKind,
    /// Lines added and removed; `None` for a binary file.
    pub added: Option<u32>,
    pub removed: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Modified,
    Added,
    Deleted,
    Renamed,
    Copied,
    TypeChanged,
    /// New and not added to git yet.
    Untracked,
    /// Both sides of a merge changed it.
    Conflicted,
}

/// What a diff compares.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "scope", rename_all = "snake_case")]
pub enum DiffScope {
    /// The working tree, new files included, against the last commit.
    Uncommitted,
    /// The working tree against where the branch left its base: everything the branch changes.
    Branch,
    /// One commit against its parent.
    Commit { sha: String },
    /// The working tree against the snapshot taken when the last prompt was sent: what the agent
    /// changed for it.
    LastPrompt,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diff {
    pub scope: DiffScope,
    pub files: Vec<FileDiff>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileDiff {
    pub path: String,
    pub old_path: Option<String>,
    pub kind: ChangeKind,
    pub added: u32,
    pub removed: u32,
    pub binary: bool,
    /// The file's part of a unified diff, from its first `@@` on.
    pub patch: String,
    /// The patch was cut because it was too long.
    pub truncated: bool,
}

/// A commit from the app, for a session outside a lane.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitRequest {
    pub session: SessionId,
    /// The files to commit, as `VcsState` names them; other changes stay as they are.
    pub paths: Vec<String>,
    pub message: String,
    /// Push the branch afterwards (`git push -u origin HEAD`).
    #[serde(default)]
    pub push: bool,
}
