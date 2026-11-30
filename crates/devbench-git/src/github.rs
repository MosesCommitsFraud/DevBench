//! Issues and pull requests on GitHub, through the `gh` program and the user's own sign-in.
//! devbenchd is the only one that writes to GitHub; agents in a sandbox ask it to.

use std::sync::Mutex;

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

use crate::command;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Issue {
    pub number: u64,
    pub title: String,
    #[serde(default)]
    pub body: String,
    pub url: String,
    /// "OPEN" or "CLOSED".
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub labels: Vec<Label>,
    #[serde(default)]
    pub assignees: Vec<User>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Label {
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct User {
    pub login: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequest {
    pub number: u64,
    pub url: String,
    pub title: String,
    /// "OPEN", "MERGED" or "CLOSED".
    pub state: String,
    #[serde(rename = "isDraft", default)]
    pub draft: bool,
    #[serde(rename = "statusCheckRollup", default)]
    pub checks: Vec<Check>,
    /// The commit the pull request's branch pointed at last.
    #[serde(rename = "headRefOid", default)]
    pub head: String,
}

/// One CI check of a pull request. GitHub reports check runs and commit statuses with
/// different fields; [`Check::outcome`] reads either.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub context: String,
    /// Check runs: "COMPLETED", "IN_PROGRESS", "QUEUED".
    #[serde(default)]
    pub status: String,
    /// Check runs: "SUCCESS", "FAILURE", "CANCELLED", "SKIPPED", ...
    #[serde(default)]
    pub conclusion: String,
    /// Commit statuses: "SUCCESS", "FAILURE", "PENDING", "ERROR".
    #[serde(default)]
    pub state: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Pass,
    Fail,
    Pending,
    Skipped,
}

impl Check {
    pub fn label(&self) -> &str {
        if self.name.is_empty() { &self.context } else { &self.name }
    }

    pub fn outcome(&self) -> Outcome {
        let v = if !self.conclusion.is_empty() { &self.conclusion } else { &self.state };
        match v.as_str() {
            "SUCCESS" | "NEUTRAL" => Outcome::Pass,
            "SKIPPED" => Outcome::Skipped,
            "FAILURE" | "ERROR" | "CANCELLED" | "TIMED_OUT" | "ACTION_REQUIRED" | "STARTUP_FAILURE" => Outcome::Fail,
            _ => Outcome::Pending,
        }
    }
}

/// What lanes need from GitHub. [`Gh`] does it for real, [`Fake`] in tests.
pub trait GitHub: Send + Sync {
    /// Open issues, newest first.
    fn issues(&self, repo: &str) -> Result<Vec<Issue>>;
    fn issue(&self, repo: &str, number: u64) -> Result<Issue>;
    fn create_issue(&self, repo: &str, title: &str, body: &str, labels: &[String]) -> Result<Issue>;
    /// The newest pull request from `branch`, open or not.
    fn pr_for_branch(&self, repo: &str, branch: &str) -> Result<Option<PullRequest>>;
}

/// GitHub through the `gh` program, signed in as the user (`gh auth login`).
pub struct Gh;

const ISSUE_FIELDS: &str = "number,title,body,url,state,labels,assignees";

fn gh(args: &[&str], stdin: Option<&str>) -> Result<String> {
    use std::io::Write;
    let mut child = command("gh")
        .args(args)
        .env("GH_PROMPT_DISABLED", "1")
        .stdin(if stdin.is_some() { std::process::Stdio::piped() } else { std::process::Stdio::null() })
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .context("running gh (is the GitHub CLI installed and on PATH?)")?;
    if let (Some(text), Some(mut input)) = (stdin, child.stdin.take()) {
        input.write_all(text.as_bytes())?;
    }
    let out = child.wait_with_output()?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("gh {}: {}", args.first().copied().unwrap_or(""), err.trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

impl GitHub for Gh {
    fn issues(&self, repo: &str) -> Result<Vec<Issue>> {
        let json =
            gh(&["issue", "list", "-R", repo, "--state", "open", "--limit", "200", "--json", ISSUE_FIELDS], None)?;
        Ok(serde_json::from_str(&json)?)
    }

    fn issue(&self, repo: &str, number: u64) -> Result<Issue> {
        let n = number.to_string();
        let json = gh(&["issue", "view", &n, "-R", repo, "--json", ISSUE_FIELDS], None)?;
        Ok(serde_json::from_str(&json)?)
    }

    fn create_issue(&self, repo: &str, title: &str, body: &str, labels: &[String]) -> Result<Issue> {
        let mut args = vec!["issue", "create", "-R", repo, "--title", title, "--body-file", "-"];
        for l in labels {
            args.extend(["--label", l.as_str()]);
        }
        let url = gh(&args, Some(body))?;
        let number = issue_number(url.trim()).ok_or_else(|| anyhow!("gh issue create answered {url:?}"))?;
        self.issue(repo, number)
    }

    fn pr_for_branch(&self, repo: &str, branch: &str) -> Result<Option<PullRequest>> {
        let fields = "number,url,title,state,isDraft,statusCheckRollup,headRefOid";
        let json = gh(
            &["pr", "list", "-R", repo, "--head", branch, "--state", "all", "--limit", "1", "--json", fields],
            None,
        )?;
        let list: Vec<PullRequest> = serde_json::from_str(&json)?;
        Ok(list.into_iter().next())
    }
}

/// Clones `owner/name` from GitHub into `dir` (which must not exist yet).
pub fn clone(slug: &str, dir: &std::path::Path) -> Result<()> {
    let d = dir.display().to_string();
    gh(&["repo", "clone", slug, &d, "--", "--quiet"], None).map(|_| ())
}

/// The number at the end of an issue's URL.
pub fn issue_number(url: &str) -> Option<u64> {
    url.rsplit('/').next()?.parse().ok()
}

/// GitHub in memory, for tests: issues get numbers from 1, pull requests are set by hand.
#[derive(Default)]
pub struct Fake {
    pub issues: Mutex<Vec<Issue>>,
    pub prs: Mutex<Vec<(String, PullRequest)>>,
}

impl GitHub for Fake {
    fn issues(&self, _repo: &str) -> Result<Vec<Issue>> {
        Ok(self.issues.lock().unwrap().iter().rev().filter(|i| i.state == "OPEN").cloned().collect())
    }

    fn issue(&self, _repo: &str, number: u64) -> Result<Issue> {
        self.issues
            .lock()
            .unwrap()
            .iter()
            .find(|i| i.number == number)
            .cloned()
            .ok_or_else(|| anyhow!("no issue {number}"))
    }

    fn create_issue(&self, repo: &str, title: &str, body: &str, labels: &[String]) -> Result<Issue> {
        let mut issues = self.issues.lock().unwrap();
        let number = issues.len() as u64 + 1;
        let issue = Issue {
            number,
            title: title.into(),
            body: body.into(),
            url: format!("https://github.com/{repo}/issues/{number}"),
            state: "OPEN".into(),
            labels: labels.iter().map(|l| Label { name: l.clone() }).collect(),
            assignees: vec![],
        };
        issues.push(issue.clone());
        Ok(issue)
    }

    fn pr_for_branch(&self, _repo: &str, branch: &str) -> Result<Option<PullRequest>> {
        Ok(self.prs.lock().unwrap().iter().rev().find(|(b, _)| b == branch).map(|(_, p)| p.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_gh_issue_json() {
        let json = r#"[{"number":6,"title":"Phase 4","body":"**Ziel:** …","url":"https://github.com/o/r/issues/6",
            "state":"OPEN","labels":[{"id":"x","name":"phase-4","description":"","color":"ededed"}],
            "assignees":[{"id":"y","login":"someone","name":""}]}]"#;
        let issues: Vec<Issue> = serde_json::from_str(json).unwrap();
        assert_eq!(issues[0].number, 6);
        assert_eq!(issues[0].labels[0].name, "phase-4");
        assert_eq!(issues[0].assignees[0].login, "someone");
    }

    #[test]
    fn reads_gh_pr_json_with_both_kinds_of_checks() {
        let json = r#"[{"number":29,"url":"https://github.com/o/r/pull/29","title":"t","state":"OPEN","isDraft":true,
            "statusCheckRollup":[
              {"__typename":"CheckRun","name":"Build and test (windows-latest)","status":"COMPLETED","conclusion":"SUCCESS"},
              {"__typename":"CheckRun","name":"Secrets","status":"IN_PROGRESS","conclusion":""},
              {"__typename":"StatusContext","context":"ci/legacy","state":"FAILURE"}]}]"#;
        let prs: Vec<PullRequest> = serde_json::from_str(json).unwrap();
        let pr = &prs[0];
        assert!(pr.draft);
        let outcomes: Vec<_> = pr.checks.iter().map(|c| (c.label(), c.outcome())).collect();
        assert_eq!(
            outcomes,
            [
                ("Build and test (windows-latest)", Outcome::Pass),
                ("Secrets", Outcome::Pending),
                ("ci/legacy", Outcome::Fail)
            ]
        );
    }

    #[test]
    fn issue_numbers_from_urls() {
        assert_eq!(issue_number("https://github.com/o/r/issues/123"), Some(123));
        assert_eq!(issue_number("https://github.com/o/r/issues/"), None);
    }

    #[test]
    fn the_fake_numbers_and_lists_issues() {
        let gh = Fake::default();
        let a = gh.create_issue("o/r", "first", "b", &["devbench-test".into()]).unwrap();
        let b = gh.create_issue("o/r", "second", "", &[]).unwrap();
        assert_eq!((a.number, b.number), (1, 2));
        assert_eq!(gh.issues("o/r").unwrap().iter().map(|i| i.number).collect::<Vec<_>>(), [2, 1]);
        assert_eq!(gh.issue("o/r", 1).unwrap().labels[0].name, "devbench-test");
    }
}
