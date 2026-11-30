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
    #[serde(default)]
    pub author: Option<User>,
    /// ISO 8601 times, as GitHub gives them.
    #[serde(rename = "createdAt", default)]
    pub created: String,
    #[serde(rename = "updatedAt", default)]
    pub updated: String,
}

/// An issue with what the detail view shows besides it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueThread {
    #[serde(flatten)]
    pub issue: Issue,
    #[serde(default)]
    pub comments: Vec<Comment>,
    /// Pull requests that close the issue when merged.
    #[serde(rename = "closedByPullRequestsReferences", default)]
    pub closing_prs: Vec<PrRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    #[serde(default)]
    pub author: Option<User>,
    #[serde(default)]
    pub body: String,
    #[serde(rename = "createdAt", default)]
    pub created: String,
    #[serde(default)]
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrRef {
    pub number: u64,
    #[serde(default)]
    pub url: String,
}

/// Labels and assignees to add to an issue or take off it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IssueChange {
    pub add_labels: Vec<String>,
    pub remove_labels: Vec<String>,
    pub add_assignees: Vec<String>,
    pub remove_assignees: Vec<String>,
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
    /// Open issues, last changed first.
    fn issues(&self, repo: &str) -> Result<Vec<Issue>> {
        self.list_issues(repo, "open")
    }
    /// Issues in a state (`open`, `closed` or `all`), last changed first.
    fn list_issues(&self, repo: &str, state: &str) -> Result<Vec<Issue>>;
    fn issue(&self, repo: &str, number: u64) -> Result<Issue>;
    /// The issue with its comments and the pull requests that close it.
    fn issue_thread(&self, repo: &str, number: u64) -> Result<IssueThread>;
    fn create_issue(&self, repo: &str, title: &str, body: &str, labels: &[String]) -> Result<Issue>;
    fn comment(&self, repo: &str, number: u64, body: &str) -> Result<()>;
    /// Closes (as completed) or reopens an issue.
    fn set_open(&self, repo: &str, number: u64, open: bool) -> Result<()>;
    fn change_issue(&self, repo: &str, number: u64, change: &IssueChange) -> Result<()>;
    /// The signed-in user's login.
    fn login(&self) -> Result<String>;
    /// The newest pull request from `branch`, open or not.
    fn pr_for_branch(&self, repo: &str, branch: &str) -> Result<Option<PullRequest>>;
    /// Opens a draft pull request from `head` (pushed already) into `base`.
    fn create_draft_pr(&self, repo: &str, base: &str, head: &str, title: &str, body: &str) -> Result<PullRequest>;
}

/// GitHub through the `gh` program, signed in as the user (`gh auth login`).
pub struct Gh;

const ISSUE_FIELDS: &str = "number,title,body,url,state,labels,assignees,author,createdAt,updatedAt";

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
    fn list_issues(&self, repo: &str, state: &str) -> Result<Vec<Issue>> {
        let json =
            gh(&["issue", "list", "-R", repo, "--state", state, "--limit", "300", "--json", ISSUE_FIELDS], None)?;
        let mut issues: Vec<Issue> = serde_json::from_str(&json)?;
        issues.sort_by(|a, b| b.updated.cmp(&a.updated));
        Ok(issues)
    }

    fn issue_thread(&self, repo: &str, number: u64) -> Result<IssueThread> {
        let n = number.to_string();
        let fields = format!("{ISSUE_FIELDS},comments,closedByPullRequestsReferences");
        let json = gh(&["issue", "view", &n, "-R", repo, "--json", &fields], None)?;
        Ok(serde_json::from_str(&json)?)
    }

    fn comment(&self, repo: &str, number: u64, body: &str) -> Result<()> {
        gh(&["issue", "comment", &number.to_string(), "-R", repo, "--body-file", "-"], Some(body))?;
        Ok(())
    }

    fn set_open(&self, repo: &str, number: u64, open: bool) -> Result<()> {
        let n = number.to_string();
        if open {
            gh(&["issue", "reopen", &n, "-R", repo], None)?;
        } else {
            gh(&["issue", "close", &n, "-R", repo, "--reason", "completed"], None)?;
        }
        Ok(())
    }

    fn change_issue(&self, repo: &str, number: u64, change: &IssueChange) -> Result<()> {
        let n = number.to_string();
        let mut args = vec!["issue", "edit", n.as_str(), "-R", repo];
        let lists = [
            ("--add-label", &change.add_labels),
            ("--remove-label", &change.remove_labels),
            ("--add-assignee", &change.add_assignees),
            ("--remove-assignee", &change.remove_assignees),
        ];
        for (flag, list) in lists {
            for item in list.iter() {
                args.extend([flag, item.as_str()]);
            }
        }
        if args.len() > 5 {
            gh(&args, None)?;
        }
        Ok(())
    }

    fn login(&self) -> Result<String> {
        Ok(gh(&["api", "user", "--jq", ".login"], None)?.trim().to_string())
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

    fn create_draft_pr(&self, repo: &str, base: &str, head: &str, title: &str, body: &str) -> Result<PullRequest> {
        let args = [
            "pr",
            "create",
            "--draft",
            "-R",
            repo,
            "--base",
            base,
            "--head",
            head,
            "--title",
            title,
            "--body-file",
            "-",
        ];
        let url = gh(&args, Some(body))?;
        match self.pr_for_branch(repo, head)? {
            Some(pr) => Ok(pr),
            None => bail!("gh pr create answered {:?}, but the pull request is not there", url.trim()),
        }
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
    pub comments: Mutex<Vec<(u64, Comment)>>,
    /// Counts changes, for `updatedAt` times that always grow.
    changes: std::sync::atomic::AtomicU32,
}

/// Who the fake GitHub says is signed in.
pub const FAKE_LOGIN: &str = "devbench-tester";

impl Fake {
    fn tick(&self) -> String {
        let n = self.changes.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        format!("2026-01-01T{:02}:{:02}:{:02}Z", n / 3600 % 24, n / 60 % 60, n % 60)
    }

    fn with_issue<T>(&self, number: u64, f: impl FnOnce(&mut Issue) -> T) -> Result<T> {
        let updated = self.tick();
        let mut issues = self.issues.lock().unwrap();
        let issue = issues.iter_mut().find(|i| i.number == number).ok_or_else(|| anyhow!("no issue {number}"))?;
        let out = f(issue);
        issue.updated = updated;
        Ok(out)
    }
}

impl GitHub for Fake {
    fn list_issues(&self, _repo: &str, state: &str) -> Result<Vec<Issue>> {
        let mut out: Vec<Issue> = self
            .issues
            .lock()
            .unwrap()
            .iter()
            .rev()
            .filter(|i| state == "all" || i.state.eq_ignore_ascii_case(state))
            .cloned()
            .collect();
        out.sort_by(|a, b| b.updated.cmp(&a.updated));
        Ok(out)
    }

    fn issue_thread(&self, repo: &str, number: u64) -> Result<IssueThread> {
        let issue = self.issue(repo, number)?;
        let comments =
            self.comments.lock().unwrap().iter().filter(|(n, _)| *n == number).map(|(_, c)| c.clone()).collect();
        Ok(IssueThread { issue, comments, closing_prs: vec![] })
    }

    fn comment(&self, repo: &str, number: u64, body: &str) -> Result<()> {
        let created = self.with_issue(number, |i| i.updated.clone())?;
        let comment = Comment {
            author: Some(User { login: FAKE_LOGIN.into() }),
            body: body.into(),
            created,
            url: format!("https://github.com/{repo}/issues/{number}"),
        };
        self.comments.lock().unwrap().push((number, comment));
        Ok(())
    }

    fn set_open(&self, _repo: &str, number: u64, open: bool) -> Result<()> {
        self.with_issue(number, |i| i.state = if open { "OPEN" } else { "CLOSED" }.into())
    }

    fn change_issue(&self, _repo: &str, number: u64, change: &IssueChange) -> Result<()> {
        self.with_issue(number, |i| {
            i.labels.retain(|l| !change.remove_labels.contains(&l.name));
            for l in &change.add_labels {
                if !i.labels.iter().any(|x| &x.name == l) {
                    i.labels.push(Label { name: l.clone() });
                }
            }
            i.assignees.retain(|u| !change.remove_assignees.contains(&u.login));
            for a in &change.add_assignees {
                if !i.assignees.iter().any(|x| &x.login == a) {
                    i.assignees.push(User { login: a.clone() });
                }
            }
        })
    }

    fn login(&self) -> Result<String> {
        Ok(FAKE_LOGIN.into())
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
        let updated = self.tick();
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
            author: Some(User { login: FAKE_LOGIN.into() }),
            created: updated.clone(),
            updated,
        };
        issues.push(issue.clone());
        Ok(issue)
    }

    fn pr_for_branch(&self, _repo: &str, branch: &str) -> Result<Option<PullRequest>> {
        Ok(self.prs.lock().unwrap().iter().rev().find(|(b, _)| b == branch).map(|(_, p)| p.clone()))
    }

    fn create_draft_pr(&self, repo: &str, _base: &str, head: &str, title: &str, _body: &str) -> Result<PullRequest> {
        let mut prs = self.prs.lock().unwrap();
        let number = 100 + prs.len() as u64;
        let pr = PullRequest {
            number,
            url: format!("https://github.com/{repo}/pull/{number}"),
            title: title.into(),
            state: "OPEN".into(),
            draft: true,
            checks: vec![],
            head: String::new(),
        };
        prs.push((head.to_string(), pr.clone()));
        Ok(pr)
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
    fn reads_gh_issue_view_json_with_comments() {
        let json = r#"{"number":6,"title":"t","body":"","url":"u","state":"OPEN","labels":[],"assignees":[],
            "author":{"id":"a","is_bot":false,"login":"someone","name":"S"},
            "createdAt":"2026-11-29T10:00:00Z","updatedAt":"2026-11-30T10:00:00Z",
            "comments":[{"id":"c","author":{"login":"other"},"authorAssociation":"OWNER","body":"hi",
              "createdAt":"2026-11-30T09:00:00Z","url":"https://github.com/o/r/issues/6#issuecomment-1"}],
            "closedByPullRequestsReferences":[{"id":"p","number":14,"repository":{"name":"r"},"url":"https://github.com/o/r/pull/14"}]}"#;
        let t: IssueThread = serde_json::from_str(json).unwrap();
        assert_eq!(t.issue.author.unwrap().login, "someone");
        assert_eq!(t.issue.updated, "2026-11-30T10:00:00Z");
        assert_eq!(
            (t.comments[0].author.as_ref().unwrap().login.as_str(), t.comments[0].body.as_str()),
            ("other", "hi")
        );
        assert_eq!(t.closing_prs[0].number, 14);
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
