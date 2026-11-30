//! Watching pull requests for agents: DevBench's own auto-fix. A Claude session watches a pull
//! request (its lane's, through the `pr_watch` tool, or any by the user's button), and devbenchd
//! wakes it with a prepared task when
//! - a check fails (with the end of its log),
//! - the pull request conflicts with its base,
//! - someone else comments on it or reviews it.
//!
//! Only a session that is done or waiting is woken; otherwise the task waits until the agent
//! finishes its turn. Comments alone wake it at most three times in a row, so bots cannot keep
//! it busy; the user writing in the session counts again from zero. Merging or closing the pull
//! request ends the watch.

use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use devbench_git::github::Outcome;
use devbench_git::pulls::PrSummary;
use devbench_proto::{Event, PrRef, RepoId, SessionId, SessionKind, Status};
use serde::{Deserialize, Serialize};

use crate::daemon::Daemon;

/// Comment-only wakes in a row before the agent is left alone.
const COMMENT_WAKES: u32 = 3;
/// Lines of a failed check's log that go into the task.
const LOG_LINES: usize = 60;

/// One session watching one pull request, with what it has been told about already.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Watch {
    pub session: SessionId,
    pub repo: RepoId,
    pub number: u64,
    /// Checks that failed and were reported.
    failed: Vec<String>,
    conflicting: bool,
    /// Comments by others seen so far: pull request comments, reviews, comments on lines.
    comments: usize,
    reviews: usize,
    line_comments: usize,
    comment_wakes: u32,
    /// Tasks for a session that was busy, given when it is done.
    pending: Vec<(String, String)>,
    /// The next prompt the session reports is one devbenchd typed in.
    typed: bool,
}

impl Watch {
    /// A watch that has seen nothing yet: every comment is new.
    pub fn fresh(session: SessionId, repo: RepoId, number: u64) -> Watch {
        Watch { session, repo, number, ..Default::default() }
    }
}

impl Daemon {
    /// Starts or stops watching. Answers in a sentence for the agent or the user.
    pub fn pr_watch(&self, session: SessionId, on: bool, pr: Option<PrRef>) -> Result<String> {
        let info = self.info(session)?;
        if !on {
            self.store.remove_watch(session)?;
            return Ok("Not watching any pull request any more.".into());
        }
        if !matches!(info.kind, SessionKind::Claude { .. }) {
            bail!("Only a Claude session can watch a pull request.");
        }
        let pr = match pr {
            Some(p) => p,
            None => {
                let lane = self.lane_of_session(session)?;
                let n = lane.pr.as_ref().map(|p| p.number).ok_or_else(|| {
                    anyhow!("The lane has no pull request yet: ship it first (lane_ship), then watch it.")
                })?;
                PrRef { repo: lane.repo, number: n }
            }
        };
        let slug = self.github_slug(pr.repo)?;
        let t = self.github.pr_thread(&slug, pr.number)?;
        if t.summary.state != "OPEN" {
            bail!("Pull request #{} is not open.", pr.number);
        }
        let me = self.github.login().ok();
        let others =
            |a: &Option<devbench_git::github::User>| a.as_ref().map(|u| Some(&u.login) != me.as_ref()).unwrap_or(true);
        let lines = self.github.pr_line_comments(&slug, pr.number)?;
        // Comments so far are known; failures and conflicts are reported at once.
        let w = Watch {
            session,
            repo: pr.repo,
            number: pr.number,
            comments: t.comments.iter().filter(|c| others(&c.author)).count(),
            reviews: t.reviews.iter().filter(|r| others(&r.author)).count(),
            line_comments: lines.iter().filter(|c| others(&c.user)).count(),
            ..Default::default()
        };
        self.store.save_watch(session, &serde_json::to_string(&w)?)?;
        log::info!("session {session} watches {slug}#{}", pr.number);
        let summary = t.summary.clone();
        self.check_watch(w, &slug, Some(&summary));
        Ok(format!(
            "Watching pull request #{}: DevBench wakes you when a check fails, it conflicts with {}, or someone \
             comments. pr_unwatch stops it.",
            pr.number, summary.base
        ))
    }

    pub(crate) fn watches(&self) -> Vec<Watch> {
        self.store.watches().unwrap_or_default().iter().filter_map(|j| serde_json::from_str(j).ok()).collect()
    }

    fn save_watch(&self, w: &Watch) {
        if let Ok(j) = serde_json::to_string(w) {
            let _ = self.store.save_watch(w.session, &j);
        }
    }

    /// After the open pull requests of a repository were fetched: what is new for its watchers.
    pub(crate) fn check_watches(&self, repo: RepoId, slug: &str, prs: &[PrSummary]) {
        for w in self.watches().into_iter().filter(|w| w.repo == repo) {
            let pr = prs.iter().find(|p| p.number == w.number);
            self.check_watch(w, slug, pr);
        }
    }

    fn check_watch(&self, mut w: Watch, slug: &str, pr: Option<&PrSummary>) {
        let Some(pr) = pr else {
            // Merged or closed: nothing more to watch.
            log::info!("session {}: {slug}#{} is no longer open, watch ended", w.session, w.number);
            let _ = self.store.remove_watch(w.session);
            return;
        };
        let mut tasks: Vec<(String, String)> = Vec::new();
        let finish = self.finish(w.session);

        let failed: Vec<&devbench_git::github::Check> =
            pr.checks.iter().filter(|c| c.outcome() == Outcome::Fail).collect();
        let new: Vec<_> = failed.iter().filter(|c| !w.failed.iter().any(|f| f == c.label())).collect();
        if !new.is_empty() {
            let new: Vec<&devbench_git::github::Check> = new.into_iter().copied().collect();
            tasks.push(("a check failed".into(), self.checks_task(slug, w.number, &new, &finish)));
        }
        w.failed = failed.iter().map(|c| c.label().to_string()).collect();

        let conflicting = pr.mergeable == "CONFLICTING";
        if conflicting && !w.conflicting {
            tasks.push((
                "a conflict with the base".into(),
                format!(
                    "Pull request #{} conflicts with {base}. Merge origin/{base} into the branch (git fetch, git merge \
                     origin/{base}), resolve the conflicts, {finish}.",
                    w.number,
                    base = pr.base
                ),
            ));
        }
        w.conflicting = conflicting;

        if let Some(t) = self.new_comments(&mut w, slug, &finish) {
            if w.comment_wakes < COMMENT_WAKES {
                w.comment_wakes += 1;
                tasks.push(("new comments".into(), t));
            } else {
                log::info!("session {}: comments on #{} left for the user (three wakes in a row)", w.session, w.number);
            }
        }
        if tasks.iter().any(|(why, _)| why != "new comments") {
            w.comment_wakes = 0;
        }
        w.pending.extend(tasks);
        self.deliver(&mut w);
        self.save_watch(&w);
    }

    /// The task for failed checks: which, the end of each one's log, and what to do.
    pub(crate) fn checks_task(
        &self,
        slug: &str,
        number: u64,
        failed: &[&devbench_git::github::Check],
        finish: &str,
    ) -> String {
        let mut t = format!("A check failed on pull request #{number}: ");
        t.push_str(&failed.iter().map(|c| c.label().to_string()).collect::<Vec<_>>().join(", "));
        t.push_str(".\n");
        for c in failed {
            if let Ok(log) = self.github.failed_log(slug, c.url()) {
                let lines: Vec<&str> = log.lines().collect();
                let tail = &lines[lines.len().saturating_sub(LOG_LINES)..];
                t.push_str(&format!("\nEnd of the log of {}:\n```\n{}\n```\n", c.label(), tail.join("\n")));
            }
        }
        t.push_str(&format!("\nFind the cause, fix it, {finish}."));
        t
    }

    /// How a task ends: in a lane with its tools, elsewhere with git.
    pub(crate) fn finish(&self, session: SessionId) -> String {
        let in_lane = self.info(session).map(|i| i.lane.is_some()).unwrap_or(false);
        if in_lane {
            "run lane_check, commit, and ship again with lane_ship".into()
        } else {
            "run the project's checks, commit, and push the branch".into()
        }
    }

    /// Comments, reviews and comments on lines by others since the last look, as a task.
    pub(crate) fn new_comments(&self, w: &mut Watch, slug: &str, finish: &str) -> Option<String> {
        let t = self.github.pr_thread(slug, w.number).ok()?;
        let lines = self.github.pr_line_comments(slug, w.number).ok()?;
        let me = self.github.login().ok();
        let by_other = |login: Option<&String>| login != me.as_ref();
        let comments: Vec<_> = t.comments.iter().filter(|c| by_other(c.author.as_ref().map(|u| &u.login))).collect();
        let reviews: Vec<_> = t.reviews.iter().filter(|r| by_other(r.author.as_ref().map(|u| &u.login))).collect();
        let on_lines: Vec<_> = lines.iter().filter(|c| by_other(c.user.as_ref().map(|u| &u.login))).collect();
        let who = |u: &Option<devbench_git::github::User>| u.as_ref().map(|u| u.login.clone()).unwrap_or_default();
        let mut text = Vec::new();
        for c in comments.iter().skip(w.comments) {
            text.push(format!("- {} commented: {}", who(&c.author), c.body.trim()));
        }
        for r in reviews.iter().skip(w.reviews).filter(|r| !r.body.trim().is_empty() || r.state == "CHANGES_REQUESTED")
        {
            text.push(format!("- {} reviewed ({}): {}", who(&r.author), r.state, r.body.trim()));
        }
        for c in on_lines.iter().skip(w.line_comments) {
            let at = c.line.map(|l| format!("{}:{l}", c.path)).unwrap_or_else(|| c.path.clone());
            text.push(format!("- {} on {at}: {}", who(&c.user), c.body.trim()));
        }
        (w.comments, w.reviews, w.line_comments) = (comments.len(), reviews.len(), on_lines.len());
        (!text.is_empty()).then(|| {
            format!(
                "New comments on pull request #{}:\n{}\n\nAddress what they ask for, {finish}. If a comment needs \
                 the user's decision, say so instead of guessing.",
                w.number,
                text.join("\n")
            )
        })
    }

    /// Types the waiting tasks into the session if it is done or waiting for the user.
    fn deliver(&self, w: &mut Watch) {
        if w.pending.is_empty() {
            return;
        }
        let Ok(info) = self.info(w.session) else { return };
        if !matches!(info.status, Status::Done | Status::Waiting) {
            return;
        }
        let Ok(live) = self.live(w.session) else { return };
        let reasons: Vec<String> = w.pending.iter().map(|(why, _)| why.clone()).collect();
        let text = w.pending.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>().join("\n\n");
        // As a paste, so line breaks do not send it early; then Enter.
        let mut bytes = b"\x1b[200~".to_vec();
        bytes.extend_from_slice(text.as_bytes());
        bytes.extend_from_slice(b"\x1b[201~");
        if live.input(&bytes).is_err() {
            return;
        }
        std::thread::sleep(Duration::from_millis(150));
        let _ = live.input(b"\r");
        w.pending.clear();
        w.typed = true;
        let reason = reasons.join(", ");
        log::info!("session {}: woken for pull request #{}: {reason}", w.session, w.number);
        let _ = self.events.send(Event::PrWoke {
            session: w.session,
            pr: PrRef { repo: w.repo, number: w.number },
            reason,
        });
    }

    /// From the session's hooks: a finished turn gets what waited; a prompt the user wrote
    /// lets comments wake it again.
    pub(crate) fn watch_hook(&self, session: SessionId, hook: &devbench_proto::HookEvent) {
        use devbench_proto::HookEvent;
        let Some(mut w) = self.watches().into_iter().find(|w| w.session == session) else { return };
        match hook {
            HookEvent::Stop | HookEvent::Notification { .. } => self.deliver(&mut w),
            HookEvent::UserPromptSubmit if w.typed => w.typed = false,
            HookEvent::UserPromptSubmit => w.comment_wakes = 0,
            _ => return,
        }
        self.save_watch(&w);
    }
}
