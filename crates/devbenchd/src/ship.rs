//! Checks and ship. A lane's checks are the project's `checks`, run one after the other in its
//! worktree with the user's environment (and the lane's, like sccache) until one fails.
//!
//! Shipping hands the work over: everything committed, a ticket, the checks passing; then
//! devbenchd itself pushes the branch and opens a draft pull request that closes the issue, or
//! only pushes when the branch has an open pull request. It never merges and never marks a pull
//! request ready: that stays with the user.

use std::io::Read;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use devbench_proto::{CheckReport, CheckResult, CheckRun, LaneId, ShipReport};

use crate::daemon::Daemon;

/// One check may run this long.
const CHECK_LIMIT: Duration = Duration::from_secs(30 * 60);
/// How much of a check's output is kept.
const OUTPUT_TAIL: usize = 4000;

impl Daemon {
    pub fn lane_check(&self, id: LaneId) -> Result<CheckReport> {
        let lane = self.lane(id)?;
        let project = self.repo_project(lane.repo)?;
        if project.checks.is_empty() {
            bail!("The project has no checks: name them under `checks` in .devbench/project.toml.");
        }
        let mut env = crate::environment::for_session();
        env.extend(self.lane_env(id));
        let mut checks = Vec::new();
        let mut failed = false;
        for line in &project.checks {
            if failed {
                checks.push(CheckRun {
                    command: line.clone(),
                    result: CheckResult::NotRun,
                    seconds: 0.0,
                    output: String::new(),
                });
                continue;
            }
            let run = run_check(line, Path::new(&lane.path), &env);
            log::info!("lane {id}: check {line:?}: {:?} in {:.1} s", run.result, run.seconds);
            failed = run.result != CheckResult::Passed;
            checks.push(run);
        }
        Ok(CheckReport { checks, passed: !failed })
    }

    pub fn lane_ship(&self, id: LaneId) -> Result<ShipReport> {
        let mut lane = self.lane(id)?;
        let project = self.repo_project(lane.repo)?;
        let (info, _) = self.repo(lane.repo)?;
        let slug = info.github.clone().ok_or_else(|| anyhow::anyhow!("{} has no GitHub remote.", info.name))?;
        let dir = std::path::PathBuf::from(&lane.path);
        let path = dir.as_path();
        let base = format!("origin/{}", project.base);
        let st = devbench_git::status(path, &base)?;
        if st.changed > 0 {
            bail!("{} files are changed but not committed. Commit them (or undo them) first.", st.changed);
        }
        if st.ahead == 0 {
            bail!("The branch has no commits beyond {base}: there is nothing to ship.");
        }
        if lane.issue.is_none() && lane.pr.is_none() {
            match (&lane.brief, lane.brief_approved) {
                (None, _) => bail!("The lane has no ticket yet: write it with ticket_create first."),
                (Some(_), false) => bail!("The lane's ticket waits for the user's review in DevBench."),
                (Some(_), true) => {}
            }
        }

        if let Some(why) = self.proof_missing(&lane)? {
            bail!("{why}");
        }

        let checks = self.lane_check(id)?;
        if let Some(failed) = checks.failed().filter(|_| !checks.passed) {
            let message = format!("The check `{}` failed, so nothing was pushed.", failed.command);
            return Ok(ShipReport { checks, pushed: false, pr: None, created: false, message });
        }
        if lane.issue.is_none() && lane.pr.is_none() {
            self.file_issue(&mut lane)?;
        }
        let issue = lane.issue;

        push(path, &lane.branch)?;
        log::info!("lane {id}: pushed {}", lane.branch);
        let existing = self.github.pr_for_branch(&slug, &lane.branch)?.filter(|p| p.state == "OPEN");
        let (pr, created) = match existing {
            Some(pr) => (pr, false),
            None => {
                let Some(n) = issue else {
                    bail!(
                        "Pushed {}, but its pull request is no longer open and the lane has no issue for a new one.",
                        lane.branch
                    );
                };
                let subjects = git_out(path, &["log", "--reverse", "--format=%s", &format!("{base}..HEAD")]);
                let mut body = pr_body(n, &subjects.lines().collect::<Vec<_>>(), &checks);
                if let Some(proof) = self.proof_section(&lane) {
                    body.push('\n');
                    body.push_str(&proof);
                }
                (self.github.create_draft_pr(&slug, &project.base, &lane.branch, &lane.title, &body)?, true)
            }
        };
        let lane_pr = crate::prs::lane_pr(&pr);
        let mut current = self.lane(id)?;
        current.pr = Some(lane_pr.clone());
        self.save_lane(&current)?;
        let message = if created {
            let n = issue.unwrap_or_default();
            format!("Pushed {} and opened draft pull request #{} for issue #{n}: {}", lane.branch, pr.number, pr.url)
        } else {
            format!("Pushed {}; pull request #{} has the new commits: {}", lane.branch, pr.number, pr.url)
        };
        Ok(ShipReport { checks, pushed: true, pr: Some(lane_pr), created, message })
    }
}

/// The pull request's text: the issue it closes, the commits, the checks. No agent named.
pub fn pr_body(issue: u64, commits: &[&str], checks: &CheckReport) -> String {
    let mut b = format!("Closes #{issue}\n\n## Changes\n");
    for c in commits {
        b.push_str(&format!("- {c}\n"));
    }
    b.push_str("\n## Checks\n");
    for c in &checks.checks {
        b.push_str(&format!("- `{}` passed ({:.0} s)\n", c.command, c.seconds));
    }
    b
}

fn push(dir: &Path, branch: &str) -> Result<()> {
    let out = devbench_git::command("git")
        .arg("-C")
        .arg(dir)
        .args(["push", "--quiet", "-u", "origin", &format!("HEAD:refs/heads/{branch}")])
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .context("running git push")?;
    if !out.status.success() {
        bail!("git push failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

fn git_out(dir: &Path, args: &[&str]) -> String {
    devbench_git::command("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// Runs one line of `checks` through the shell, in `dir`, with `env` only.
fn run_check(line: &str, dir: &Path, env: &[(String, String)]) -> CheckRun {
    let started = Instant::now();
    let mut cmd = if cfg!(windows) { devbench_git::command("cmd.exe") } else { devbench_git::command("sh") };
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // `/s /c "<line>"`: cmd takes the line as it is, quotes and all.
        cmd.args(["/d", "/s", "/c"]).raw_arg(format!("\"{line}\""));
    }
    #[cfg(not(windows))]
    cmd.args(["-c", line]);
    cmd.current_dir(dir).env_clear().envs(env.iter().map(|(k, v)| (k, v)));
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return CheckRun {
                command: line.into(),
                result: CheckResult::Failed { code: None },
                seconds: 0.0,
                output: format!("could not start: {e}"),
            };
        }
    };
    // Both streams into one, in the order they come.
    let output = Arc::new(Mutex::new(Vec::new()));
    let readers: Vec<_> = [
        child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>),
        child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    .map(|mut stream| {
        let output = output.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            while let Ok(n) = stream.read(&mut buf) {
                if n == 0 {
                    break;
                }
                output.lock().unwrap().extend_from_slice(&buf[..n]);
            }
        })
    })
    .collect();
    let result = loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break CheckResult::Passed,
            Ok(Some(status)) => break CheckResult::Failed { code: status.code() },
            Ok(None) if started.elapsed() > CHECK_LIMIT => {
                let _ = child.kill();
                let _ = child.wait();
                break CheckResult::TimedOut;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(_) => break CheckResult::Failed { code: None },
        }
    };
    for r in readers {
        let _ = r.join();
    }
    let all = String::from_utf8_lossy(&output.lock().unwrap()).into_owned();
    let start = all.len().saturating_sub(OUTPUT_TAIL);
    let start = (start..all.len()).find(|&i| all.is_char_boundary(i)).unwrap_or(all.len());
    CheckRun {
        command: line.into(),
        result,
        seconds: started.elapsed().as_secs_f32(),
        output: all[start..].to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_pass_fail_and_keep_their_output() {
        let env: Vec<(String, String)> = std::env::vars().collect();
        let dir = std::env::temp_dir();
        let ok = run_check("echo all good", &dir, &env);
        assert_eq!(ok.result, CheckResult::Passed);
        assert!(ok.output.contains("all good"), "{:?}", ok.output);
        let bad = run_check("echo broken 1>&2 && exit 3", &dir, &env);
        assert_eq!(bad.result, CheckResult::Failed { code: Some(3) });
        assert!(bad.output.contains("broken"), "{:?}", bad.output);
    }

    #[test]
    fn the_body_closes_the_issue_and_names_no_agent() {
        let checks = CheckReport {
            checks: vec![CheckRun {
                command: "cargo test".into(),
                result: CheckResult::Passed,
                seconds: 12.0,
                output: String::new(),
            }],
            passed: true,
        };
        let body = pr_body(12, &["Fix the login", "Add a test"], &checks);
        assert!(body.starts_with("Closes #12\n"));
        assert!(body.contains("- Fix the login\n- Add a test\n"));
        assert!(body.contains("- `cargo test` passed (12 s)"));
        assert!(!body.to_lowercase().contains("claude") && !body.contains("Generated"));
    }
}
