//! Lanes' pull requests: devbenchd asks GitHub every minute (and when asked) for each lane's pull
//! request and its checks, keeps them with the lane and reports changes. Lanes whose pull request
//! is merged can then be removed in one go, each only when nothing would be lost.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, anyhow};
use devbench_git::github::{Outcome, PullRequest};
use devbench_proto::{Checks, Cleanup, LaneId, LaneInfo, LanePr, PrState, RepoId};

use crate::daemon::Daemon;

/// How often devbenchd asks GitHub about the lanes' pull requests.
const INTERVAL: Duration = Duration::from_secs(60);

pub fn lane_pr(pr: &PullRequest) -> LanePr {
    let mut checks = Checks::default();
    for c in &pr.checks {
        match c.outcome() {
            Outcome::Pass => checks.passed += 1,
            Outcome::Fail => checks.failed += 1,
            Outcome::Pending => checks.pending += 1,
            Outcome::Skipped => {}
        }
    }
    let state = match pr.state.as_str() {
        "MERGED" => PrState::Merged,
        "CLOSED" => PrState::Closed,
        _ => PrState::Open,
    };
    LanePr { number: pr.number, url: pr.url.clone(), state, draft: pr.draft, checks }
}

impl Daemon {
    /// Keeps the lanes' pull requests current, for as long as devbenchd runs.
    pub fn watch_prs(self: &Arc<Self>) {
        let d = self.clone();
        std::thread::Builder::new()
            .name("pull requests".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(INTERVAL);
                    if let Err(e) = d.refresh_prs() {
                        log::debug!("pull requests: {e:#}");
                    }
                }
            })
            .expect("a thread");
    }

    /// Asks GitHub for every lane's pull request; returns them by lane, with the head commit.
    pub fn refresh_prs(&self) -> Result<HashMap<LaneId, PullRequest>> {
        let mut slugs: HashMap<RepoId, Option<String>> = HashMap::new();
        let mut found = HashMap::new();
        for lane in self.store.lanes()? {
            let slug = slugs
                .entry(lane.repo)
                .or_insert_with(|| self.repo(lane.repo).ok().and_then(|(info, _)| info.github))
                .clone();
            let Some(slug) = slug else { continue };
            let pr = match self.github.pr_for_branch(&slug, &lane.branch) {
                Ok(pr) => pr,
                Err(e) => {
                    log::debug!("lane {}: pull request: {e:#}", lane.id);
                    continue;
                }
            };
            let seen = pr.as_ref().map(lane_pr);
            if seen != lane.pr {
                // The lane as it is now: a ticket may have changed it meanwhile.
                if let Ok(mut current) = self.lane(lane.id) {
                    current.pr = seen;
                    self.save_lane(&current)?;
                }
            }
            if let Some(pr) = pr {
                found.insert(lane.id, pr);
            }
        }
        Ok(found)
    }

    /// Removes the lanes whose pull request is merged. One that still holds changes, or commits
    /// that are not in the merged pull request, stays, with the reason.
    pub fn lane_remove_merged(&self) -> Result<Vec<Cleanup>> {
        let prs = self.refresh_prs()?;
        let mut out = Vec::new();
        for lane in self.store.lanes()? {
            let Some(pr) = prs.get(&lane.id).filter(|p| p.state == "MERGED") else { continue };
            let kept = self.lane_remove_merged_one(&lane, &pr.head).err().map(|e| format!("{e:#}"));
            out.push(Cleanup { lane: lane.id, branch: lane.branch, kept });
        }
        Ok(out)
    }

    fn lane_remove_merged_one(&self, lane: &LaneInfo, head: &str) -> Result<()> {
        if head.is_empty() {
            return Err(anyhow!("GitHub did not say which commit was merged."));
        }
        self.lane_remove_checked(lane.id, false, Some(head))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use devbench_git::github::Check;

    fn check(conclusion: &str, status: &str) -> Check {
        Check {
            name: "ci".into(),
            context: String::new(),
            status: status.into(),
            conclusion: conclusion.into(),
            state: String::new(),
            details_url: String::new(),
            target_url: String::new(),
        }
    }

    #[test]
    fn counts_checks_and_reads_the_state() {
        let pr = PullRequest {
            number: 4,
            url: "u".into(),
            title: "t".into(),
            state: "MERGED".into(),
            draft: false,
            checks: vec![
                check("SUCCESS", "COMPLETED"),
                check("FAILURE", "COMPLETED"),
                check("", "IN_PROGRESS"),
                check("SKIPPED", "COMPLETED"),
            ],
            head: "abc".into(),
        };
        let p = lane_pr(&pr);
        assert_eq!(p.state, PrState::Merged);
        assert_eq!(p.checks, Checks { passed: 1, failed: 1, pending: 1 });
    }
}
