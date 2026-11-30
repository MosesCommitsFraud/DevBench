//! Issues and pull requests on GitHub, through the `gh` program and the user's own sign-in.
//! devbenchd is the only one that writes to GitHub; agents in a sandbox ask it to.

use std::sync::Mutex;

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

use crate::command;
use crate::pulls::{LineComment, PrSummary, PrThread, PrVerb, SUMMARY_FIELDS, THREAD_FIELDS};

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
    /// Where the check run's log is.
    #[serde(rename = "detailsUrl", default)]
    pub details_url: String,
    /// Where the commit status points.
    #[serde(rename = "targetUrl", default)]
    pub target_url: String,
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

    pub fn url(&self) -> &str {
        if self.details_url.is_empty() { &self.target_url } else { &self.details_url }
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
    /// The open pull requests with their checks, last changed first.
    fn open_prs(&self, repo: &str) -> Result<Vec<PrSummary>>;
    fn pr_thread(&self, repo: &str, number: u64) -> Result<PrThread>;
    /// Comments on lines of the changes.
    fn pr_line_comments(&self, repo: &str, number: u64) -> Result<Vec<LineComment>>;
    /// The changes as a unified diff.
    fn pr_diff(&self, repo: &str, number: u64) -> Result<String>;
    fn pr_act(&self, repo: &str, number: u64, verb: PrVerb) -> Result<()>;
    /// A comment on the pull request, or an answer to a comment on a line.
    fn pr_comment(&self, repo: &str, number: u64, body: &str, reply_to: Option<u64>) -> Result<()>;
    /// The end of the log of the failed steps of a check, from its link.
    fn failed_log(&self, repo: &str, check_url: &str) -> Result<String>;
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

    fn open_prs(&self, repo: &str) -> Result<Vec<PrSummary>> {
        let json =
            gh(&["pr", "list", "-R", repo, "--state", "open", "--limit", "100", "--json", SUMMARY_FIELDS], None)?;
        let mut prs: Vec<PrSummary> = serde_json::from_str(&json)?;
        prs.sort_by(|a, b| b.updated.cmp(&a.updated));
        Ok(prs)
    }

    fn pr_thread(&self, repo: &str, number: u64) -> Result<PrThread> {
        let fields = format!("{SUMMARY_FIELDS},{THREAD_FIELDS}");
        let json = gh(&["pr", "view", &number.to_string(), "-R", repo, "--json", &fields], None)?;
        Ok(serde_json::from_str(&json)?)
    }

    fn pr_line_comments(&self, repo: &str, number: u64) -> Result<Vec<LineComment>> {
        let path = format!("repos/{repo}/pulls/{number}/comments?per_page=100");
        // --paginate prints one array per page: read them one after the other.
        let out = gh(&["api", "--paginate", &path], None)?;
        let mut all = Vec::new();
        for page in serde_json::Deserializer::from_str(&out).into_iter::<Vec<LineComment>>() {
            all.extend(page?);
        }
        Ok(all)
    }

    fn pr_diff(&self, repo: &str, number: u64) -> Result<String> {
        gh(&["pr", "diff", &number.to_string(), "-R", repo, "--color", "never"], None)
    }

    fn pr_act(&self, repo: &str, number: u64, verb: PrVerb) -> Result<()> {
        let n = number.to_string();
        let (cmd, extra) = verb.gh_args();
        let mut args = vec!["pr", cmd, n.as_str(), "-R", repo];
        args.extend(extra);
        gh(&args, None)?;
        Ok(())
    }

    fn pr_comment(&self, repo: &str, number: u64, body: &str, reply_to: Option<u64>) -> Result<()> {
        match reply_to {
            None => gh(&["pr", "comment", &number.to_string(), "-R", repo, "--body-file", "-"], Some(body))?,
            Some(id) => {
                let path = format!("repos/{repo}/pulls/{number}/comments/{id}/replies");
                let input = serde_json::json!({ "body": body }).to_string();
                gh(&["api", "-X", "POST", &path, "--input", "-"], Some(&input))?
            }
        };
        Ok(())
    }

    fn failed_log(&self, repo: &str, check_url: &str) -> Result<String> {
        let (run, job) = run_and_job(check_url).ok_or_else(|| anyhow!("{check_url} is not a GitHub Actions job"))?;
        gh(&["run", "view", &run, "-R", repo, "--job", &job, "--log-failed"], None)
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
    /// Open and closed pull requests, as `gh pr view` gives them.
    pub pulls: Mutex<Vec<PrThread>>,
    /// Comments on lines, by pull request.
    pub line_comments: Mutex<Vec<(u64, LineComment)>>,
    /// A file to read `pulls` and `line_comments` from again whenever it changed (tests change
    /// GitHub's side while devbenchd runs).
    pub pulls_file: Option<std::path::PathBuf>,
    pulls_read: Mutex<Option<std::time::SystemTime>>,
    /// Counts changes, for `updatedAt` times that always grow.
    changes: std::sync::atomic::AtomicU32,
}

/// `(run, job)` from a GitHub Actions job link: `.../actions/runs/<run>/job/<job>`.
pub fn run_and_job(url: &str) -> Option<(String, String)> {
    let rest = url.split("/actions/runs/").nth(1)?;
    let mut parts = rest.split('/');
    let run = parts.next()?.to_string();
    (parts.next()? == "job").then_some(())?;
    let job: String = parts.next()?.chars().take_while(char::is_ascii_digit).collect();
    (!run.is_empty() && !job.is_empty()).then_some((run, job))
}

/// Who the fake GitHub says is signed in.
pub const FAKE_LOGIN: &str = "devbench-tester";

impl Fake {
    /// Reads `pulls_file` again if it changed since it was read.
    fn reload(&self) {
        let Some(path) = &self.pulls_file else { return };
        let Ok(modified) = std::fs::metadata(path).and_then(|m| m.modified()) else { return };
        let mut read = self.pulls_read.lock().unwrap();
        if *read == Some(modified) {
            return;
        }
        *read = Some(modified);
        #[derive(Deserialize, Default)]
        struct File {
            #[serde(default)]
            pulls: Vec<PrThread>,
            #[serde(default)]
            line_comments: Vec<Line>,
        }
        #[derive(Deserialize)]
        struct Line {
            pr: u64,
            comment: LineComment,
        }
        let file: File =
            std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        *self.pulls.lock().unwrap() = file.pulls;
        *self.line_comments.lock().unwrap() = file.line_comments.into_iter().map(|l| (l.pr, l.comment)).collect();
    }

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

    fn open_prs(&self, _repo: &str) -> Result<Vec<PrSummary>> {
        self.reload();
        let mut out: Vec<PrSummary> = self
            .pulls
            .lock()
            .unwrap()
            .iter()
            .filter(|p| p.summary.state == "OPEN")
            .map(|p| p.summary.clone())
            .collect();
        out.sort_by(|a, b| b.updated.cmp(&a.updated));
        Ok(out)
    }

    fn pr_thread(&self, _repo: &str, number: u64) -> Result<PrThread> {
        self.reload();
        self.pulls
            .lock()
            .unwrap()
            .iter()
            .find(|p| p.summary.number == number)
            .cloned()
            .ok_or_else(|| anyhow!("no pull request {number}"))
    }

    fn pr_line_comments(&self, _repo: &str, number: u64) -> Result<Vec<LineComment>> {
        self.reload();
        Ok(self.line_comments.lock().unwrap().iter().filter(|(n, _)| *n == number).map(|(_, c)| c.clone()).collect())
    }

    fn pr_diff(&self, _repo: &str, number: u64) -> Result<String> {
        self.pr_thread("", number)?;
        Ok("diff --git a/README.md b/README.md\nindex 1..2 100644\n--- a/README.md\n+++ b/README.md\n@@ -1 +1 @@\n-old\n+new\n".into())
    }

    fn pr_act(&self, _repo: &str, number: u64, verb: PrVerb) -> Result<()> {
        let updated = self.tick();
        let mut pulls = self.pulls.lock().unwrap();
        let p =
            pulls.iter_mut().find(|p| p.summary.number == number).ok_or_else(|| anyhow!("no pull request {number}"))?;
        let s = &mut p.summary;
        match verb {
            PrVerb::Ready => s.draft = false,
            PrVerb::Draft => s.draft = true,
            PrVerb::SquashMerge => s.state = "MERGED".into(),
            PrVerb::UpdateBranch => s.merge_state = "CLEAN".into(),
            PrVerb::Close => s.state = "CLOSED".into(),
        }
        s.updated = updated;
        Ok(())
    }

    fn pr_comment(&self, repo: &str, number: u64, body: &str, reply_to: Option<u64>) -> Result<()> {
        let created = self.tick();
        let user = Some(User { login: FAKE_LOGIN.into() });
        match reply_to {
            None => {
                let mut pulls = self.pulls.lock().unwrap();
                let p = pulls
                    .iter_mut()
                    .find(|p| p.summary.number == number)
                    .ok_or_else(|| anyhow!("no pull request {number}"))?;
                let url = format!("https://github.com/{repo}/pull/{number}");
                p.comments.push(Comment { author: user, body: body.into(), created, url });
            }
            Some(id) => {
                let mut all = self.line_comments.lock().unwrap();
                let path = all
                    .iter()
                    .find(|(_, c)| c.id == id)
                    .map(|(_, c)| c.path.clone())
                    .ok_or_else(|| anyhow!("no comment {id}"))?;
                let new_id = 1000 + all.len() as u64;
                let c = LineComment {
                    id: new_id,
                    body: body.into(),
                    path,
                    line: None,
                    in_reply_to_id: Some(id),
                    user,
                    created_at: created,
                    html_url: String::new(),
                };
                all.push((number, c));
            }
        }
        Ok(())
    }

    fn failed_log(&self, _repo: &str, check_url: &str) -> Result<String> {
        Ok(format!("error: the test failed ({check_url})\n"))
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
    fn runs_and_jobs_from_links() {
        let url = "https://github.com/o/r/actions/runs/46417871088/job/141845088011?pr=56";
        assert_eq!(run_and_job(url), Some(("46417871088".into(), "141845088011".into())));
        assert_eq!(run_and_job("https://example.com/ci/1"), None);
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
