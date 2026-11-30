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
    pub cargo: Cargo,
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Proof {
    /// A role, never a machine: `local`, `windows-desktop`, `linux-desktop` or `none`.
    pub target: String,
    /// Shipping needs a passing proof of the lane's latest commit.
    pub required: bool,
    /// A file in the repository telling an agent how to reach the screens worth showing.
    pub guide: String,
    /// A finished proof is told in the lane's issue (verdict, note, how many pictures; the
    /// pictures stay in DevBench).
    pub post: bool,
    /// How long a lane waits for a target another lane is proving on, in minutes.
    pub wait: u32,
}

impl Default for Proof {
    fn default() -> Self {
        Proof { target: String::new(), required: false, guide: String::new(), post: true, wait: 10 }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Sandbox {
    /// Addresses the project's builds need besides the basic ones (package registries).
    pub network: Vec<String>,
}

/// Builds of a Rust project in lanes. Each lane has its own `target/`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Cargo {
    /// How a new lane gets the main checkout's `target/`.
    pub prewarm: Prewarm,
    /// Lanes' sessions compile through sccache, a cache all lanes share, when it is installed
    /// and the user has no `RUSTC_WRAPPER` of their own.
    pub sccache: bool,
    /// sccache's size limit, like `20G`, unless the user set `SCCACHE_CACHE_SIZE`.
    pub sccache_size: String,
}

impl Default for Cargo {
    fn default() -> Self {
        Cargo { prewarm: Prewarm::Clone, sccache: true, sccache_size: "20G".into() }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Prewarm {
    /// Only where the file system clones files (copy-on-write): no extra space.
    #[default]
    Clone,
    /// Also a real copy, which costs as much space as the main checkout's `target/`.
    Copy,
    Off,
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
    fn cargo_defaults() {
        let p: Project = toml_like(serde_json::json!({ "cargo": { "prewarm": "copy" } }));
        assert_eq!((p.cargo.prewarm, p.cargo.sccache, p.cargo.sccache_size.as_str()), (Prewarm::Copy, true, "20G"));
        assert_eq!(toml_like(serde_json::json!({})).cargo.prewarm, Prewarm::Clone);
    }

    fn toml_like(v: serde_json::Value) -> Project {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn unknown_keys_are_refused() {
        let r: Result<Project, _> = serde_json::from_value(serde_json::json!({ "chekcs": ["x"] }));
        assert!(r.is_err());
    }
}
