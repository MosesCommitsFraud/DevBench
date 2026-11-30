//! Repositories devbenchd knows, their issues, and a project's settings.
//!
//! A project's settings come from `.devbench/project.toml` in the repository, which the team
//! shares and which names no machine, address or person. The same structure, deserialized from
//! TOML, is what [`crate::Response::Project`] carries: the settings in effect after the user's
//! own overrides and what devbenchd detected where the file says nothing.

use serde::{Deserialize, Serialize};

pub type RepoId = u64;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RepoInfo {
    pub id: RepoId,
    /// Shown in lists: the project's name, else the folder's.
    pub name: String,
    /// The main checkout; lanes are worktrees of it.
    pub path: String,
    /// `owner/name` on GitHub, when `origin` is there.
    pub github: Option<String>,
    /// Whether the repository has a `.devbench/project.toml`.
    pub has_project_file: bool,
}

/// An open issue, for the backlog.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IssueInfo {
    pub number: u64,
    pub title: String,
    pub body: String,
    pub url: String,
    pub labels: Vec<String>,
    pub assignees: Vec<String>,
}

/// When a lane started from a description gets its GitHub issue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TicketWhen {
    /// Before the first step, so the team sees who works on what.
    #[default]
    #[serde(alias = "sofort")]
    Now,
    /// Before the first push.
    Push,
    /// Before the pull request.
    Pr,
}

/// A project's settings. Every field has a default, so an empty file is a valid one.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Project {
    pub name: String,
    /// The branch lanes start from and pull requests go to; empty: the repository's default.
    pub base: String,
    /// Git-ignored files of the main checkout (secrets, local settings) every lane links to.
    pub link: Vec<String>,
    /// Run in a new lane, from its root (installing dependencies).
    pub setup: Vec<String>,
    /// What must pass before a lane may open a pull request; the same as CI.
    pub checks: Vec<String>,
    pub ticket: Ticket,
    pub proof: Proof,
    pub sandbox: Sandbox,
    #[serde(rename = "app")]
    pub apps: Vec<App>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Ticket {
    pub create: TicketWhen,
    /// Show the issue to the user before it is created.
    pub review: bool,
    pub labels: Vec<String>,
}

impl Default for Ticket {
    fn default() -> Self {
        Ticket { create: TicketWhen::Now, review: true, labels: vec![] }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Proof {
    /// A role, never a machine: `local`, `windows-desktop`, `linux-desktop` or `none`.
    pub target: String,
    pub required: bool,
    /// A file in the repository telling an agent how to reach the screens worth showing.
    pub guide: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Sandbox {
    /// Addresses the project's builds need besides the basic ones (package registries).
    pub network: Vec<String>,
}

/// A program a lane can run, on a port of its own: lane n gets `port + 10 * n`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct App {
    pub name: String,
    /// Folder of the app, from the repository's root.
    pub dir: String,
    pub port: u16,
    /// The command that starts it; `{port}` is replaced by the lane's port.
    pub dev: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticket_defaults_and_the_german_spelling() {
        let t: Ticket = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(t.create, TicketWhen::Now);
        assert!(t.review);
        let t: Ticket = serde_json::from_value(serde_json::json!({ "create": "sofort" })).unwrap();
        assert_eq!(t.create, TicketWhen::Now);
        let t: Ticket = serde_json::from_value(serde_json::json!({ "create": "pr", "review": false })).unwrap();
        assert_eq!((t.create, t.review), (TicketWhen::Pr, false));
    }

    #[test]
    fn unknown_keys_are_refused() {
        let r: Result<Project, _> = serde_json::from_value(serde_json::json!({ "chekcs": ["x"] }));
        assert!(r.is_err());
    }
}
