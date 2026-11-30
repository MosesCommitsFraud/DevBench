//! Lanes: a worktree on its own branch under the sandbox root, made from an issue or a free name,
//! with the main checkout's local files linked in, its own ports, the project's setup in a
//! terminal of its own, and Claude started with the issue as its task and the lane's rules.
//!
//! A lane is only removed when nothing would be lost: no changed or untracked files and no
//! commit that is on no remote, unless the user says otherwise.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};
use devbench_git::{Repo, names};
use devbench_proto::{
    AppPort, CreateLane, CreateSession, Event, LaneFrom, LaneId, LaneInfo, LaneState, NewSessionKind, Project, Request,
    Response, Runner,
};

use crate::daemon::{Daemon, now};

/// Marks the commit-msg hook DevBench writes, so it is never mistaken for the repository's own.
const HOOK_MARK: &str = "# devbench: removes AI agent attribution";

impl Daemon {
    /// The lane requests, which wait for git: run them off the async threads (see conn.rs).
    pub fn lane_request(self: &Arc<Self>, request: Request) -> Result<Response> {
        Ok(match request {
            Request::LaneCreate(req) => Response::Lane(self.lane_create(req)?),
            Request::LaneList => Response::Lanes(self.lane_list()?),
            Request::LaneRemove { lane, force } => {
                self.lane_remove(lane, force)?;
                Response::Done
            }
            Request::LaneRemoveMerged => Response::Cleanup(self.lane_remove_merged()?),
            Request::LaneRefresh => {
                self.refresh_prs()?;
                Response::Lanes(self.lane_list()?)
            }
            Request::LaneCheck { lane } => Response::Checks(self.lane_check(lane)?),
            Request::LaneShip { lane } => Response::Ship(Box::new(self.lane_ship(lane)?)),
            Request::LaneAttach { lane, issue } => Response::Lane(self.lane_attach(lane, issue)?),
            Request::LaneOfSession { session } => Response::Lane(self.lane_of_session(session)?),
            Request::LaneTicket { session, brief } => Response::Message(self.lane_ticket(session, brief)?),
            Request::LaneReview { lane, approve, brief } => Response::Lane(self.lane_review(lane, approve, brief)?),
            Request::Hook { session, hook } => Response::Hook(self.hook(session, hook)?),
            other => bail!("not a lane request: {other:?}"),
        })
    }

    fn lane_create(self: &Arc<Self>, req: CreateLane) -> Result<LaneInfo> {
        let (info, repo) = self.repo(req.repo)?;
        let project = self.repo_project(req.repo)?;
        // A pull request's lane works on its branch as it is, with the pull request known.
        let mut checkout: Option<(u64, String, devbench_proto::LanePr)> = None;
        let (issue, title, task) = match &req.from {
            LaneFrom::PullRequest { number } => {
                let lanes = self.store.lanes()?;
                if let Some(existing) =
                    lanes.iter().find(|l| l.repo == req.repo && l.pr.as_ref().map(|p| p.number) == Some(*number))
                {
                    return Ok(existing.clone());
                }
                let slug = info.github.as_deref().ok_or_else(|| anyhow!("{} has no GitHub remote.", info.name))?;
                let t = self.github.pr_thread(slug, *number)?;
                if t.summary.state != "OPEN" {
                    bail!("Pull request #{number} is not open.");
                }
                if let Some(existing) = lanes.iter().find(|l| l.repo == req.repo && l.branch == t.summary.head) {
                    let mut l = existing.clone();
                    l.pr = Some(crate::pulls::lane_pr_of(&t.summary));
                    self.store.save_lane(&l)?;
                    return Ok(l);
                }
                checkout = Some((*number, t.summary.head.clone(), crate::pulls::lane_pr_of(&t.summary)));
                (closed_issue(&t.body), t.summary.title.clone(), None)
            }
            LaneFrom::Issue { number } => {
                if let Some(existing) =
                    self.store.lanes()?.into_iter().find(|l| l.repo == req.repo && l.issue == Some(*number))
                {
                    return Ok(existing);
                }
                let slug = info.github.as_deref().ok_or_else(|| anyhow!("{} has no GitHub remote.", info.name))?;
                let issue = self.github.issue(slug, *number)?;
                let body: String = issue.body.chars().take(6000).collect();
                let task = format!("Work on issue #{}: {}\n\n{}", issue.number, issue.title, body);
                (Some(*number), issue.title, Some(task))
            }
            LaneFrom::Free { name } => {
                if name.trim().is_empty() {
                    bail!("A lane without an issue needs a name.");
                }
                (None, name.trim().to_string(), None)
            }
            LaneFrom::Describe { text } => {
                let text = text.trim();
                if text.is_empty() {
                    bail!("Say what the lane is for.");
                }
                // A provisional title from the first words; the agent's ticket replaces it.
                let first_line = text.lines().next().unwrap_or(text);
                let title: String = first_line.chars().take(60).collect();
                let task = format!(
                    "The user wants this:\n\n{text}\n\nFirst write the ticket for it with the ticket_create tool: a \
                     short title, the goal in one or two sentences, and what must be true when it is done. Then do \
                     the work."
                );
                (None, title, Some(task))
            }
        };
        let exists = |b: &str| repo.git(&["rev-parse", "--verify", "--quiet", &format!("refs/heads/{b}")]).is_ok();
        let mut branch = match &checkout {
            Some((_, head, _)) => head.clone(),
            None => names::branch(issue, &title),
        };
        if checkout.is_none() && exists(&branch) {
            if issue.is_some() || matches!(req.from, LaneFrom::Free { .. }) {
                bail!("The branch {branch} exists already. Remove it, or give the lane another name.");
            }
            // A description: the next free name.
            let base = branch.clone();
            branch = (2..).map(|n| format!("{base}-{n}")).find(|b| !exists(b)).expect("a free name");
        }
        if std::env::var_os("DEVBENCHD_OFFLINE").is_none()
            && let Err(e) = repo.fetch()
        {
            log::warn!("fetching {}: {e:#}", info.name);
        }
        let start = if repo
            .git(&["rev-parse", "--verify", "--quiet", &format!("refs/remotes/origin/{}", project.base)])
            .is_ok()
        {
            format!("origin/{}", project.base)
        } else {
            project.base.clone()
        };
        let path = self.sandbox_root.join(safe(&info.name)).join(&branch);
        std::fs::create_dir_all(path.parent().expect("has a parent"))?;
        match &checkout {
            Some((n, head, _)) => branch = checkout_pr(&repo, *n, head, &path)?,
            None => repo.add_worktree(&path, &branch, &start)?,
        }
        link_files(&repo.root, &path, &project.link);
        match crate::prewarm::target(&repo.root, &path, project.cargo.prewarm) {
            Ok(Some((how, took))) => log::info!("{branch}: target/ {how:?} in {:.1} s", took.as_secs_f32()),
            Ok(None) => {}
            Err(e) => log::warn!("{branch}: target/ not prewarmed: {e:#}"),
        }
        if let Err(e) = install_attribution_hook(&repo) {
            log::warn!("{}: {e:#}", info.name);
        }

        let slot = self.free_slot(req.repo)?;
        let ports = project.apps.iter().map(|a| AppPort { app: a.name.clone(), port: a.port + 10 * slot }).collect();
        let mut lane = self.store.add_lane(LaneInfo {
            id: 0,
            repo: req.repo,
            branch: branch.clone(),
            path: path.display().to_string(),
            issue,
            title,
            slot,
            ports,
            session: None,
            setup_session: None,
            brief: None,
            brief_approved: false,
            pr: checkout.map(|(_, _, pr)| pr),
            created: now(),
        })?;
        let _ = self.events.send(Event::LaneCreated(lane.clone()));
        log::info!("lane {} ({branch}) made at {}", lane.id, path.display());

        let cwd = lane.path.clone();
        if !project.setup.is_empty() {
            let setup = CreateSession {
                cwd: cwd.clone(),
                kind: NewSessionKind::Shell { argv: setup_argv(&project.setup) },
                runner: Runner::Direct,
                title: Some(format!("setup: {branch}")),
                cols: req.cols,
                rows: req.rows,
                confirmed_direct: false,
            };
            match self.create_in(setup, Some((lane.id, ""))) {
                Ok(s) => lane.setup_session = Some(s.id),
                Err(e) => log::warn!("lane {}: setup did not start: {e:#}", lane.id),
            }
        }
        if let Some(runner) = req.agent {
            let agent = CreateSession {
                cwd,
                kind: NewSessionKind::Claude { prompt: task },
                runner,
                title: Some(branch.clone()),
                cols: req.cols,
                rows: req.rows,
                confirmed_direct: req.confirmed_direct,
            };
            let rules = instructions(&lane, &project, &repo);
            lane.session = Some(self.create_in(agent, Some((lane.id, &rules)))?.id);
        }
        self.store.save_lane(&lane)?;
        let _ = self.events.send(Event::LaneUpdated(lane.clone()));
        Ok(lane)
    }

    /// What a lane's sessions get on top of the user's environment: the lane, and sccache for a
    /// Rust project (see [`devbench_proto::Cargo`]).
    pub(crate) fn lane_env(&self, id: LaneId) -> Vec<(String, String)> {
        let mut env = vec![("DEVBENCH_LANE".to_string(), id.to_string())];
        let Ok(lane) = self.lane(id) else { return env };
        let Ok(project) = self.repo_project(lane.repo) else { return env };
        if !project.cargo.sccache || !Path::new(&lane.path).join("Cargo.toml").is_file() {
            return env;
        }
        let user = crate::environment::for_session();
        let has = |k: &str| user.iter().any(|(n, _)| n.eq_ignore_ascii_case(k));
        if has("RUSTC_WRAPPER") {
            return env;
        }
        let path = user.iter().find(|(k, _)| k.eq_ignore_ascii_case("PATH")).map(|(_, v)| v.clone());
        if let Some(sccache) = find_program(path.as_deref().unwrap_or(""), "sccache") {
            env.push(("RUSTC_WRAPPER".into(), sccache.display().to_string()));
            if !has("SCCACHE_CACHE_SIZE") && !project.cargo.sccache_size.is_empty() {
                env.push(("SCCACHE_CACHE_SIZE".into(), project.cargo.sccache_size.clone()));
            }
        }
        env
    }

    fn lane_list(&self) -> Result<Vec<LaneState>> {
        let mut out = Vec::new();
        for lane in self.store.lanes()? {
            let base = self.repo_project(lane.repo).map(|p| p.base).unwrap_or_else(|_| "main".into());
            let st = devbench_git::status(Path::new(&lane.path), &format!("origin/{base}")).unwrap_or_default();
            out.push(LaneState {
                lane,
                changed: st.changed,
                untracked: st.untracked,
                ahead: st.ahead,
                behind: st.behind,
                unpushed: st.unpushed,
            });
        }
        Ok(out)
    }

    fn lane_remove(&self, id: LaneId, force: bool) -> Result<()> {
        self.lane_remove_checked(id, force, None)
    }

    /// Removes a lane. `merged` is the head commit of its merged pull request: commits in it are
    /// not lost even when the remote branch is gone (GitHub deletes it after merging).
    pub(crate) fn lane_remove_checked(&self, id: LaneId, force: bool, merged: Option<&str>) -> Result<()> {
        let lane =
            self.store.lanes()?.into_iter().find(|l| l.id == id).ok_or_else(|| anyhow!("There is no lane {id}."))?;
        let path = PathBuf::from(&lane.path);
        let (_, repo) = self.repo(lane.repo)?;
        let mut st = if path.exists() { devbench_git::status(&path, "HEAD")? } else { Default::default() };
        if let Some(head) = merged.filter(|_| path.exists()) {
            let rest = repo.git(&["-C", &lane.path, "rev-list", "--count", "HEAD", "--not", head, "--remotes"]);
            if let Some(n) = rest.ok().and_then(|n| n.trim().parse().ok()) {
                st.unpushed = n;
            }
        }
        if !st.is_clean() && !force {
            let mut what = Vec::new();
            if st.changed > 0 {
                what.push(format!("{} changed files", st.changed));
            }
            if st.untracked > 0 {
                what.push(format!("{} new files", st.untracked));
            }
            if st.unpushed > 0 {
                what.push(format!("{} commits that are on no remote", st.unpushed));
            }
            bail!(
                "The lane {} still holds {}. Commit and push them first, or remove it anyway.",
                lane.branch,
                what.join(", ")
            );
        }
        for s in [lane.session, lane.setup_session].into_iter().flatten() {
            let _ = self.kill(s);
        }
        if path.exists() {
            // A program that just ended may still hold files for a moment (Windows).
            let mut result = repo.remove_worktree(&path, force);
            for _ in 0..10 {
                if result.is_ok() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(300));
                result = repo.remove_worktree(&path, force);
            }
            result.with_context(|| format!("removing the worktree {}", path.display()))?;
        }
        let _ = repo.git(&["worktree", "prune"]);
        // Commits that are on no remote stay on the branch, even when the worktree goes.
        if st.unpushed == 0 {
            let _ = repo.delete_branch(&lane.branch, true);
        }
        self.store.remove_lane(id)?;
        let _ = self.events.send(Event::LaneRemoved { lane: id });
        Ok(())
    }

    /// The smallest slot no lane of the repository uses; 0 belongs to the main checkout.
    fn free_slot(&self, repo: devbench_proto::RepoId) -> Result<u16> {
        let used: Vec<u16> = self.store.lanes()?.iter().filter(|l| l.repo == repo).map(|l| l.slot).collect();
        Ok(free_slot(&used))
    }
}

/// A program on a `PATH` value.
pub fn find_program(path: &str, name: &str) -> Option<PathBuf> {
    let file = if cfg!(windows) { format!("{name}.exe") } else { name.to_string() };
    std::env::split_paths(path).map(|d| d.join(&file)).find(|p| p.is_file())
}

pub fn free_slot(used: &[u16]) -> u16 {
    (1..).find(|s| !used.contains(s)).expect("a free slot")
}

/// A folder name from a repository's name.
pub(crate) fn safe(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_alphanumeric() || "-_.".contains(c) { c } else { '-' }).collect();
    if s.is_empty() { "repo".into() } else { s }
}

/// The setup lines as one command line for the system's shell, stopping at the first failure.
fn setup_argv(lines: &[String]) -> Vec<String> {
    let joined = lines.join(" && ");
    if cfg!(windows) {
        vec!["cmd.exe".into(), "/d".into(), "/c".into(), joined]
    } else {
        vec!["sh".into(), "-c".into(), joined]
    }
}

/// Links the main checkout's local files (git-ignored secrets and settings) into the lane, so every
/// lane uses the same ones. A symbolic link where the system allows it (Windows: with developer
/// mode), else a hard link; a file that does not exist is skipped.
fn link_files(main: &Path, lane: &Path, files: &[String]) {
    for f in files {
        let (src, dst) = (main.join(f), lane.join(f));
        if !src.is_file() || dst.exists() {
            continue;
        }
        if let Some(parent) = dst.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_file(&src, &dst).or_else(|_| std::fs::hard_link(&src, &dst));
        #[cfg(not(windows))]
        let linked = std::os::unix::fs::symlink(&src, &dst);
        if let Err(e) = linked {
            log::warn!("linking {f} into the lane: {e}");
        }
    }
}

/// A commit-msg hook that drops AI agent attribution lines, in the repository's hooks folder (its
/// worktrees share it). Only where the repository has no commit-msg hook and no hooks folder of
/// its own; a hook DevBench wrote earlier is replaced.
fn install_attribution_hook(repo: &Repo) -> Result<()> {
    if repo.git(&["config", "--get", "core.hooksPath"]).is_ok() {
        return Ok(()); // the repository manages its hooks itself (husky and the like)
    }
    let common = repo.git(&["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
    let hook = PathBuf::from(common.trim()).join("hooks").join("commit-msg");
    if hook.exists() && !std::fs::read_to_string(&hook).unwrap_or_default().contains(HOOK_MARK) {
        return Ok(()); // the repository's own hook stays
    }
    std::fs::create_dir_all(hook.parent().expect("has a parent"))?;
    let agents = "claude|anthropic|copilot|openai|chatgpt|codex|cursor|gemini|aider|devin|windsurf|codeium|tabnine";
    let script = format!(
        "#!/bin/sh\n{HOOK_MARK} (only the person who commits is its author).\n\
         f=\"$1\"\n\
         grep -viE '^[[:space:]]*co-authored-by:.*({agents})|^[[:space:]]*claude-session:|generated (with|by) .*(claude|copilot|chatgpt|codex|cursor|gemini|aider)|claude\\.ai/code/session' \"$f\" > \"$f.devbench\"\n\
         mv \"$f.devbench\" \"$f\"\n"
    );
    std::fs::write(&hook, script)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

/// What Claude is told about the lane, on top of its system prompt.
/// The issue a pull request closes, from "Closes #n" (or fixes, resolves) in its body.
pub fn closed_issue(body: &str) -> Option<u64> {
    let lower = body.to_lowercase();
    for word in ["closes", "closed", "close", "fixes", "fixed", "fix", "resolves", "resolved", "resolve"] {
        let mut rest = lower.as_str();
        while let Some(i) = rest.find(word) {
            let after = rest[i + word.len()..].trim_start_matches([' ', ':']);
            if let Some(num) = after.strip_prefix('#') {
                let digits: String = num.chars().take_while(char::is_ascii_digit).collect();
                let starts_word = i == 0 || !rest.as_bytes()[i - 1].is_ascii_alphanumeric();
                if starts_word && let Ok(n) = digits.parse() {
                    return Some(n);
                }
            }
            rest = &rest[i + word.len()..];
        }
    }
    None
}

/// Puts a pull request's branch into a new worktree at `path`: the branch from the remote when it
/// is there (pushing goes back to it), else GitHub's copy of a pull request from a fork as
/// `pr-<n>`. Answers the local branch.
fn checkout_pr(repo: &Repo, number: u64, head: &str, path: &Path) -> Result<String> {
    if path.exists() {
        bail!("{} exists already", path.display());
    }
    let p = path.display().to_string();
    if std::env::var_os("DEVBENCHD_OFFLINE").is_none() {
        let _ = repo.git(&["fetch", "--quiet", "origin", head]);
    }
    let local = repo.git(&["rev-parse", "--verify", "--quiet", &format!("refs/heads/{head}")]).is_ok();
    let remote = repo.git(&["rev-parse", "--verify", "--quiet", &format!("refs/remotes/origin/{head}")]).is_ok();
    if local {
        repo.git(&["worktree", "add", "--quiet", &p, head])?;
        return Ok(head.to_string());
    }
    if remote {
        repo.git(&["worktree", "add", "--quiet", "--track", "-b", head, &p, &format!("origin/{head}")])?;
        return Ok(head.to_string());
    }
    let branch = format!("pr-{number}");
    repo.git(&["fetch", "--quiet", "origin", &format!("+refs/pull/{number}/head:refs/heads/{branch}")])?;
    repo.git(&["worktree", "add", "--quiet", &p, &branch])?;
    Ok(branch)
}

pub(crate) fn instructions(lane: &LaneInfo, project: &Project, repo: &Repo) -> String {
    let mut t = format!(
        "You work in a DevBench lane: the git worktree {} on branch {}, made from {} for this one piece of work.\n",
        lane.path,
        lane.branch,
        repo.root.display()
    );
    if let (Some(pr), None) = (&lane.pr, lane.issue) {
        t.push_str(&format!(
            "The lane works on pull request #{}, which exists already: lane_ship pushes your commits to it.\n",
            pr.number
        ));
    } else if let Some(n) = lane.issue {
        t.push_str(&format!("The lane belongs to issue #{n}. The pull request you open says \"Closes #{n}\".\n"));
    } else {
        t.push_str(
            "The lane has no issue yet. Write its ticket with the ticket_create tool before you push or open a pull \
             request; DevBench files it as an issue when the project's rule says, and tells you the issue's number.\n",
        );
    }
    t.push_str(
        "The devbench-lane tools tell you about this lane (lane_info: branch, issue, ports, checks), file its \
         ticket (ticket_create), run its checks (lane_check) and ship it (lane_ship: DevBench pushes the branch \
         and opens the draft pull request, once everything is committed and the checks pass), and watch the pull \
         request (pr_watch: DevBench wakes you when a check fails, it conflicts, or someone comments).\n",
    );
    t.push_str("\nRules:\n- Stay in this folder.\n");
    if !project.link.is_empty() {
        t.push_str(&format!(
            "- Do not edit {}: they are linked from the main checkout and shared by every lane.\n",
            project.link.join(", ")
        ));
    }
    if !lane.ports.is_empty() {
        let ports: Vec<String> = lane.ports.iter().map(|p| format!("{} on port {}", p.app, p.port)).collect();
        t.push_str(&format!(
            "- This lane runs its apps on its own ports: {}. Never use the main checkout's ports.\n",
            ports.join(", ")
        ));
    }
    if !project.checks.is_empty() {
        t.push_str(&format!(
            "- Before you say the work is done, run the project's checks with lane_check and fix what fails: {}.\n",
            project.checks.join("; ")
        ));
    }
    t.push_str(&format!(
        "- When the work is done and checked, commit it and call lane_ship: it pushes the branch and opens a draft \
         pull request into {}. Never merge it, never mark it ready for review, never push to {}.\n\
         - Never skip hooks (--no-verify) and never name yourself or any AI as an author of a commit or pull request.\n",
        project.base, project.base
    ));
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slots_fill_gaps_from_one() {
        assert_eq!(free_slot(&[]), 1);
        assert_eq!(free_slot(&[1, 2, 4]), 3);
        assert_eq!(free_slot(&[2]), 1);
    }

    #[test]
    fn setup_lines_stop_at_the_first_failure() {
        let argv = setup_argv(&["npm ci".into(), "npm run build".into()]);
        assert_eq!(argv.last().unwrap(), "npm ci && npm run build");
    }

    #[test]
    fn closing_words_name_the_issue() {
        assert_eq!(closed_issue("Some text.\n\nCloses #12"), Some(12));
        assert_eq!(closed_issue("fixes: #7 and more"), Some(7));
        assert_eq!(closed_issue("Refs #6"), None);
        assert_eq!(closed_issue("disclosed #5"), None, "only as a word");
    }

    #[test]
    fn the_rules_name_ports_checks_and_the_issue() {
        let lane = LaneInfo {
            id: 1,
            repo: 1,
            branch: "12-fix-login".into(),
            path: "/sandbox/app/12-fix-login".into(),
            issue: Some(12),
            title: "Fix login".into(),
            slot: 2,
            ports: vec![AppPort { app: "web".into(), port: 3020 }],
            session: None,
            setup_session: None,
            brief: None,
            brief_approved: false,
            pr: None,
            created: 0,
        };
        let project = Project {
            base: "main".into(),
            link: vec![".env.local".into()],
            checks: vec!["cargo test".into()],
            ..Project::default()
        };
        let t = instructions(&lane, &project, &Repo { root: "/work/app".into() });
        for needle in [
            "Closes #12",
            "web on port 3020",
            ".env.local",
            "cargo test",
            "draft pull request into main",
            "--no-verify",
        ] {
            assert!(t.contains(needle), "{needle} missing in:\n{t}");
        }
    }
}
