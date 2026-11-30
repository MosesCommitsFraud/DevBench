//! The issue tracker: issues of the known repositories, as devbenchd fetches them through `gh`
//! and keeps them for a while (lists 60 s, an issue with its comments 30 s). Clients filter by
//! label, assignee and text themselves, without asking again. Changes go to GitHub through
//! devbenchd only, under the user's own account.

use serde::{Deserialize, Serialize};

use crate::{LaneId, RepoId, SessionId};

/// An issue, for lists and the backlog.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IssueInfo {
    #[serde(default)]
    pub repo: RepoId,
    pub number: u64,
    pub title: String,
    pub body: String,
    pub url: String,
    #[serde(default)]
    pub open: bool,
    pub labels: Vec<String>,
    pub assignees: Vec<String>,
    #[serde(default)]
    pub author: String,
    /// ISO 8601 times, as GitHub gives them.
    #[serde(default)]
    pub created: String,
    #[serde(default)]
    pub updated: String,
    /// The lanes working on it.
    #[serde(default)]
    pub lanes: Vec<LaneId>,
    /// The sessions working on it: its lanes' agents and sessions it was attached to.
    #[serde(default)]
    pub sessions: Vec<SessionId>,
}

/// Which issues a list holds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueStates {
    #[default]
    Open,
    Closed,
    All,
}

impl IssueStates {
    /// The word `gh issue list --state` takes.
    pub fn gh(self) -> &'static str {
        match self {
            IssueStates::Open => "open",
            IssueStates::Closed => "closed",
            IssueStates::All => "all",
        }
    }
}

/// Issues of one repository or of all, last changed first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IssueList {
    pub issues: Vec<IssueInfo>,
    /// The signed-in user, for "assigned to me" and "opened by me".
    pub login: Option<String>,
    /// Repositories whose issues could not be fetched, with the reason.
    #[serde(default)]
    pub failed: Vec<(RepoId, String)>,
}

/// An issue with its comments and the pull requests that belong to it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IssueDetail {
    pub issue: IssueInfo,
    pub comments: Vec<IssueComment>,
    /// Pull requests that close it, and those of its lanes.
    pub prs: Vec<IssuePr>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueComment {
    pub author: String,
    pub body: String,
    pub created: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssuePr {
    pub number: u64,
    pub url: String,
}

/// An issue the user writes in the app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewIssue {
    pub repo: RepoId,
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub assignees: Vec<String>,
}

/// Labels and assignees to add or take off.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct IssueEdit {
    pub add_labels: Vec<String>,
    pub remove_labels: Vec<String>,
    pub add_assignees: Vec<String>,
    pub remove_assignees: Vec<String>,
}

/// An issue of a known repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct IssueRef {
    pub repo: RepoId,
    pub number: u64,
}
