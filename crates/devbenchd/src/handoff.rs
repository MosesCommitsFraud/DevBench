//! Handing work on a pull request to an agent, from the app's buttons. devbenchd finds the lane on
//! the pull request's branch or makes one (also for pull requests made elsewhere), takes the
//! lane's agent or starts one, and writes a prepared task into the session's input. The user reads
//! it, changes it if they like, and sends it: nothing is sent for them.
//!
//! The text goes in as a paste once the session is ready for input (done or waiting); a session
//! that is still starting or working gets it then.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use devbench_git::github::Outcome;
use devbench_git::pulls::PrVerb;
use devbench_proto::{
    CreateLane, CreateSession, HandOff, LaneFrom, LaneInfo, NewSessionKind, PrRef, PrTask, Runner, SessionId,
    SessionKind, Status,
};

use crate::daemon::Daemon;
use crate::watch::Watch;

/// Texts waiting for their session to be ready for input.
#[derive(Default)]
pub struct Prefills(Mutex<HashMap<SessionId, String>>);

impl Daemon {
    pub fn pr_hand(self: &Arc<Self>, pr: PrRef, task: PrTask, runner: Option<Runner>) -> Result<HandOff> {
        let runner = runner.unwrap_or(Runner::ClaudeSandbox);
        let slug = self.github_slug(pr.repo)?;
        let t = self.github.pr_thread(&slug, pr.number)?;
        let s = &t.summary;
        if s.state != "OPEN" {
            bail!("Pull request #{} is not open.", pr.number);
        }
        // Conflicts first: without any, devbenchd brings the branch up to date itself.
        if task == PrTask::ResolveConflicts && s.mergeable != "CONFLICTING" {
            if s.merge_state == "BEHIND" {
                self.github.pr_act(&slug, pr.number, PrVerb::UpdateBranch)?;
                return Ok(HandOff {
                    lane: None,
                    session: None,
                    text: None,
                    message: format!(
                        "Pull request #{} had no conflicts: its branch is up to date with {} now.",
                        pr.number, s.base
                    ),
                });
            }
            bail!("Pull request #{} has no conflicts and is up to date with {}.", pr.number, s.base);
        }
        if task == PrTask::FixCi && !s.checks.iter().any(|c| c.outcome() == Outcome::Fail) {
            bail!("No check of pull request #{} failed.", pr.number);
        }

        let lane = self.lane_for_pr(pr, runner)?;
        let session = match task {
            // A question gets a session of its own, next to the agent's work.
            PrTask::Question => self.question_session(&lane, runner)?,
            _ => self.lane_agent(&lane, runner)?,
        };
        let finish = self.finish(session);
        let text = match task {
            PrTask::Checkout => None,
            PrTask::FixCi => {
                let failed: Vec<_> = s.checks.iter().filter(|c| c.outcome() == Outcome::Fail).collect();
                Some(self.checks_task(&slug, pr.number, &failed, &finish))
            }
            PrTask::AddressComments => {
                let mut fresh = Watch::fresh(session, pr.repo, pr.number);
                let text = self.new_comments(&mut fresh, &slug, &finish);
                Some(text.ok_or_else(|| anyhow!("Nobody else commented on pull request #{}.", pr.number))?)
            }
            PrTask::ResolveConflicts => Some(format!(
                "Pull request #{} conflicts with {base}. Merge origin/{base} into the branch (git fetch, git merge \
                 origin/{base}), resolve the conflicts keeping what both sides meant, {finish}.",
                pr.number,
                base = s.base
            )),
            PrTask::Question => {
                let diff = self.github.pr_diff(&slug, pr.number).unwrap_or_default();
                let files: Vec<String> = crate::vcs::split_patch(&diff)
                    .iter()
                    .map(|f| format!("- {} (+{} −{})", f.path, f.added, f.removed))
                    .collect();
                let body: String = t.body.chars().take(4000).collect();
                Some(format!(
                    "About pull request #{} \"{}\" ({} into {}). Answer from the code in this folder; change nothing.\n\n\
                     Its description:\n{}\n\nChanged files:\n{}\n\nMy question: ",
                    pr.number,
                    s.title,
                    s.head,
                    s.base,
                    body.trim(),
                    files.join("\n")
                ))
            }
        };
        if let Some(t) = &text {
            self.prefill(session, t.clone());
        }
        let message = match (task, &text) {
            (PrTask::Checkout, _) => format!("Pull request #{} is checked out in lane {}.", pr.number, lane.branch),
            (PrTask::Question, _) => {
                "A new session in the pull request's folder has the context; type your question.".into()
            }
            _ => "The task is in the agent's input: read it and send it.".into(),
        };
        let lane = self.store.lanes()?.into_iter().find(|l| l.id == lane.id);
        Ok(HandOff { lane, session: Some(session), text, message })
    }

    /// The lane on the pull request's branch, made if there is none.
    fn lane_for_pr(self: &Arc<Self>, pr: PrRef, runner: Runner) -> Result<LaneInfo> {
        let req = CreateLane {
            repo: pr.repo,
            from: LaneFrom::PullRequest { number: pr.number },
            agent: None,
            confirmed_direct: runner == Runner::Direct,
            cols: 120,
            rows: 32,
        };
        self.lane_request(devbench_proto::Request::LaneCreate(req)).and_then(|r| match r {
            devbench_proto::Response::Lane(l) => Ok(l),
            other => Err(anyhow!("devbenchd answered {other:?}")),
        })
    }

    /// The lane's agent: running, continued if it ended, or started.
    fn lane_agent(self: &Arc<Self>, lane: &LaneInfo, runner: Runner) -> Result<SessionId> {
        if let Some(id) = lane.session
            && let Ok(info) = self.info(id)
        {
            if info.status.is_live() {
                return Ok(id);
            }
            if info.status == Status::Resumable {
                return Ok(self.resume(id)?.id);
            }
        }
        let project = self.repo_project(lane.repo)?;
        let (_, repo) = self.repo(lane.repo)?;
        let rules = crate::lanes::instructions(lane, &project, &repo);
        let req = CreateSession {
            cwd: lane.path.clone(),
            kind: NewSessionKind::Claude { prompt: None },
            runner,
            title: Some(lane.branch.clone()),
            cols: 120,
            rows: 32,
            confirmed_direct: runner == Runner::Direct,
        };
        let id = self.create_in(req, Some((lane.id, &rules)))?.id;
        let mut l = self.lane(lane.id)?;
        l.session = Some(id);
        self.save_lane(&l)?;
        Ok(id)
    }

    fn question_session(self: &Arc<Self>, lane: &LaneInfo, runner: Runner) -> Result<SessionId> {
        let req = CreateSession {
            cwd: lane.path.clone(),
            kind: NewSessionKind::Claude { prompt: None },
            runner,
            title: Some(format!("question: {}", lane.branch)),
            cols: 120,
            rows: 32,
            confirmed_direct: runner == Runner::Direct,
        };
        Ok(self.create_in(req, None)?.id)
    }

    /// Writes `text` into the session's input, not sent: now if it is ready, else once it is.
    pub fn prefill(&self, session: SessionId, text: String) {
        self.prefills.0.lock().unwrap().insert(session, text);
        self.prefill_if_ready(session, Duration::ZERO);
    }

    /// From the session's hooks and status: types a waiting text once the session takes input.
    pub(crate) fn prefill_if_ready(&self, session: SessionId, settle: Duration) {
        let Ok(info) = self.info(session) else { return };
        if !matches!(info.kind, SessionKind::Claude { .. }) || !matches!(info.status, Status::Done | Status::Waiting) {
            return;
        }
        let Some(text) = self.prefills.0.lock().unwrap().remove(&session) else { return };
        let Ok(live) = self.live(session) else { return };
        std::thread::spawn(move || {
            // A session that just started draws its input box a moment after reporting.
            std::thread::sleep(settle);
            let mut bytes = b"\x1b[200~".to_vec();
            bytes.extend_from_slice(text.as_bytes());
            bytes.extend_from_slice(b"\x1b[201~");
            if let Err(e) = live.input(&bytes) {
                log::warn!("session {session}: prefill: {e:#}");
            }
        });
        log::info!("session {session}: task written into its input");
    }
}
