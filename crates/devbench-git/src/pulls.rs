//! Pull requests as `gh` gives them: the open ones of a repository with their checks, one with
//! its conversation, and the comments on lines of its changes.

use serde::{Deserialize, Serialize};

use crate::github::{Check, Comment, Label, User};

/// Fields `gh pr list/view --json` gives for the list.
pub const SUMMARY_FIELDS: &str = "number,title,url,author,isDraft,reviewDecision,mergeable,mergeStateStatus,\
headRefName,baseRefName,additions,deletions,updatedAt,reviewRequests,statusCheckRollup,labels,state";

/// An open pull request with its checks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrSummary {
    pub number: u64,
    pub title: String,
    pub url: String,
    #[serde(default)]
    pub author: Option<User>,
    #[serde(rename = "isDraft", default)]
    pub draft: bool,
    /// `APPROVED`, `CHANGES_REQUESTED`, `REVIEW_REQUIRED` or empty.
    #[serde(rename = "reviewDecision", default)]
    pub review_decision: String,
    /// `MERGEABLE`, `CONFLICTING` or `UNKNOWN`.
    #[serde(default)]
    pub mergeable: String,
    /// `BEHIND`, `BLOCKED`, `CLEAN`, `DIRTY`, ...
    #[serde(rename = "mergeStateStatus", default)]
    pub merge_state: String,
    #[serde(rename = "headRefName", default)]
    pub head: String,
    #[serde(rename = "baseRefName", default)]
    pub base: String,
    #[serde(default)]
    pub additions: u32,
    #[serde(default)]
    pub deletions: u32,
    #[serde(rename = "updatedAt", default)]
    pub updated: String,
    #[serde(rename = "reviewRequests", default)]
    pub review_requests: Vec<Reviewer>,
    #[serde(rename = "statusCheckRollup", default)]
    pub checks: Vec<Check>,
    #[serde(default)]
    pub labels: Vec<Label>,
    /// `OPEN`, `MERGED` or `CLOSED`.
    #[serde(default)]
    pub state: String,
}

/// A person (`login`) or a team (`name`) asked to review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reviewer {
    #[serde(default)]
    pub login: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
}

impl Reviewer {
    pub fn label(&self) -> String {
        self.login.clone().or_else(|| self.name.clone()).unwrap_or_default()
    }
}

/// A pull request with its conversation and commits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrThread {
    #[serde(flatten)]
    pub summary: PrSummary,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub comments: Vec<Comment>,
    #[serde(default)]
    pub reviews: Vec<Review>,
    #[serde(default)]
    pub commits: Vec<CommitRef>,
}

pub const THREAD_FIELDS: &str = "body,comments,reviews,commits";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Review {
    #[serde(default)]
    pub author: Option<User>,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub body: String,
    #[serde(rename = "submittedAt", default)]
    pub submitted: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitRef {
    pub oid: String,
    #[serde(rename = "messageHeadline", default)]
    pub headline: String,
}

/// A comment on a line of the changes (`GET /repos/{repo}/pulls/{n}/comments`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineComment {
    pub id: u64,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub line: Option<u32>,
    #[serde(default)]
    pub in_reply_to_id: Option<u64>,
    #[serde(default)]
    pub user: Option<User>,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub html_url: String,
}

/// What the user does with a pull request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrVerb {
    Ready,
    Draft,
    SquashMerge,
    UpdateBranch,
    Close,
}

impl PrVerb {
    /// The `gh pr` arguments after the number.
    pub fn gh_args(self) -> (&'static str, &'static [&'static str]) {
        match self {
            PrVerb::Ready => ("ready", &[]),
            PrVerb::Draft => ("ready", &["--undo"]),
            PrVerb::SquashMerge => ("merge", &["--squash"]),
            PrVerb::UpdateBranch => ("update-branch", &[]),
            PrVerb::Close => ("close", &[]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_gh_pr_json() {
        let json = r#"{"number":39,"title":"t","url":"u","author":{"login":"me","is_bot":false},"isDraft":true,
            "reviewDecision":"","mergeable":"CONFLICTING","mergeStateStatus":"DIRTY","headRefName":"5-x",
            "baseRefName":"master","additions":10,"deletions":2,"updatedAt":"2026-11-30T11:00:00Z",
            "reviewRequests":[{"__typename":"User","login":"them"},{"__typename":"Team","name":"core"}],
            "statusCheckRollup":[{"__typename":"CheckRun","name":"build","status":"COMPLETED","conclusion":"SUCCESS",
              "detailsUrl":"https://github.com/o/r/actions/runs/1/job/2"}],
            "labels":[],"state":"OPEN","body":"b","comments":[],"reviews":[{"author":{"login":"them"},
            "state":"APPROVED","body":"","submittedAt":"2026-11-30T12:00:00Z"}],
            "commits":[{"oid":"abc","messageHeadline":"Do it","authors":[]}]}"#;
        let t: PrThread = serde_json::from_str(json).unwrap();
        assert_eq!((t.summary.number, t.summary.draft, t.summary.mergeable.as_str()), (39, true, "CONFLICTING"));
        let reviewers: Vec<_> = t.summary.review_requests.iter().map(Reviewer::label).collect();
        assert_eq!(reviewers, ["them", "core"]);
        assert_eq!(t.summary.checks[0].url(), "https://github.com/o/r/actions/runs/1/job/2");
        assert_eq!((t.reviews[0].state.as_str(), t.commits[0].headline.as_str()), ("APPROVED", "Do it"));
    }
}
