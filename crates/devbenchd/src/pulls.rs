//! Pull requests of the known repositories in devbenchd. One `gh pr list` per repository gives
//! its open pull requests with checks, reviews and mergeability; devbenchd asks every minute
//! while one of them has checks running, else every five minutes, and after an error waits
//! twice as long each time, up to 15 minutes. What changed goes to every client as
//! `pr.updated`, a pull request that is no longer open as `pr.closed`.
//!
//! The user's actions (ready, draft, squash-merge, update branch, close, comments) go to GitHub
//! from here. Agents have none of them; their hook refuses `gh pr merge` and `gh pr ready`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use devbench_git::github::Outcome;
use devbench_git::pulls::{PrSummary, PrVerb};
use devbench_proto::{
    CheckState, Checks, Event, LaneInfo, Mergeable, PrAction, PrCheck, PrComment, PrCommit, PrDetail, PrInfo, PrList,
    PrRef, PrReview, RepoId, Request, Response, ReviewComment, ReviewDecision,
};

use crate::daemon::Daemon;

/// While checks run, or for a watched pull request.
const BUSY: Duration = Duration::from_secs(60);
const QUIET: Duration = Duration::from_secs(5 * 60);
const LONGEST_WAIT: Duration = Duration::from_secs(15 * 60);
/// How often the poller looks whether a repository is due.
const TICK: Duration = Duration::from_secs(10);

struct RepoPrs {
    prs: Vec<PrSummary>,
    next: Instant,
    wait_after_error: Duration,
}

#[derive(Default)]
pub struct PrCache {
    repos: Mutex<HashMap<RepoId, RepoPrs>>,
}

impl Daemon {
    pub fn pr_request(self: &Arc<Self>, request: Request) -> Result<Response> {
        Ok(match request {
            Request::PrList { repo, refresh } => Response::Prs(self.pr_list(repo, refresh)?),
            Request::PrView { pr } => Response::Pr(Box::new(self.pr_view(pr)?)),
            Request::PrAction { pr, action } => Response::Pr(Box::new(self.pr_action(pr, action)?)),
            Request::PrHand { pr, task, runner } => Response::HandOff(Box::new(self.pr_hand(pr, task, runner)?)),
            Request::PrWatch { session, on, pr } => Response::Message(self.pr_watch(session, on, pr)?),
            Request::PrComment { pr, body, reply_to } => {
                if body.trim().is_empty() {
                    bail!("The comment is empty.");
                }
                let slug = self.github_slug(pr.repo)?;
                self.github.pr_comment(&slug, pr.number, &body, reply_to)?;
                Response::Pr(Box::new(self.pr_view(pr)?))
            }
            other => bail!("not a pull request request: {other:?}"),
        })
    }

    /// Keeps the open pull requests of every repository current, for as long as devbenchd runs.
    pub fn watch_pull_requests(self: &Arc<Self>) {
        let d = Arc::downgrade(self);
        std::thread::Builder::new()
            .name("open pull requests".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(TICK);
                    let Some(d) = d.upgrade() else { return };
                    let Ok(repos) = d.store.repos() else { continue };
                    for r in repos {
                        let due = d.pulls.repos.lock().unwrap().get(&r.id).is_none_or(|x| Instant::now() >= x.next);
                        if let (true, Some(slug)) = (due, r.github.as_deref()) {
                            let _ = d.fetch_prs(r.id, slug);
                        }
                    }
                }
            })
            .expect("a thread");
    }

    pub(crate) fn github_slug(&self, repo: RepoId) -> Result<String> {
        let (info, _) = self.repo(repo)?;
        info.github.ok_or_else(|| anyhow!("{} has no GitHub remote.", info.name))
    }

    /// Asks GitHub for the repository's open pull requests and tells clients what changed.
    fn fetch_prs(&self, repo: RepoId, slug: &str) -> Result<Vec<PrSummary>> {
        let fetched = self.github.open_prs(slug);
        let mut repos = self.pulls.repos.lock().unwrap();
        let entry = repos.entry(repo).or_insert(RepoPrs { prs: vec![], next: Instant::now(), wait_after_error: BUSY });
        let prs = match fetched {
            Ok(prs) => prs,
            Err(e) => {
                entry.wait_after_error = (entry.wait_after_error * 2).min(LONGEST_WAIT);
                entry.next = Instant::now() + entry.wait_after_error;
                log::debug!("{slug}: pull requests: {e:#}");
                return Err(e);
            }
        };
        let lanes = self.store.lanes().unwrap_or_default();
        let watches = self.watches();
        for pr in &prs {
            if !entry.prs.contains(pr) {
                let _ = self.events.send(Event::PrUpdated(Box::new(to_info(repo, pr, &lanes, &watches))));
            }
        }
        for gone in entry.prs.iter().filter(|old| !prs.iter().any(|p| p.number == old.number)) {
            let _ = self.events.send(Event::PrClosed { pr: PrRef { repo, number: gone.number } });
        }
        let running = prs.iter().any(|p| p.checks.iter().any(|c| c.outcome() == Outcome::Pending));
        let watched = self.watches().iter().any(|w| w.repo == repo);
        entry.next = Instant::now() + if running || watched { BUSY } else { QUIET };
        entry.wait_after_error = BUSY;
        entry.prs = prs.clone();
        drop(repos);
        if watched {
            self.check_watches(repo, slug, &prs);
        }
        Ok(prs)
    }

    fn pr_list(&self, repo: Option<RepoId>, refresh: bool) -> Result<PrList> {
        let repos: Vec<_> = match repo {
            Some(id) => vec![self.repo(id)?.0],
            None => self.store.repos()?.into_iter().filter(|r| r.github.is_some()).collect(),
        };
        let lanes = self.store.lanes()?;
        let watches = self.watches();
        let (mut prs, mut failed) = (Vec::new(), Vec::new());
        for info in repos {
            let Some(slug) = info.github.as_deref() else {
                failed.push((info.id, format!("{} has no GitHub remote.", info.name)));
                continue;
            };
            let cached =
                (!refresh).then(|| self.pulls.repos.lock().unwrap().get(&info.id).map(|r| r.prs.clone())).flatten();
            match cached.map(Ok).unwrap_or_else(|| self.fetch_prs(info.id, slug)) {
                Ok(list) => prs.extend(list.iter().map(|p| to_info(info.id, p, &lanes, &watches))),
                Err(e) => failed.push((info.id, format!("{e:#}"))),
            }
        }
        if repo.is_some()
            && let Some((_, e)) = failed.first()
        {
            bail!("{e}");
        }
        prs.sort_by(|a, b| b.updated.cmp(&a.updated));
        Ok(PrList { prs, login: self.github.login().ok(), failed })
    }

    fn pr_view(&self, pr: PrRef) -> Result<PrDetail> {
        let slug = self.github_slug(pr.repo)?;
        let t = self.github.pr_thread(&slug, pr.number)?;
        let lines = self.github.pr_line_comments(&slug, pr.number)?;
        let diff = self.github.pr_diff(&slug, pr.number)?;
        let lanes = self.store.lanes()?;
        let watches = self.watches();
        let login = |u: &Option<devbench_git::github::User>| u.as_ref().map(|u| u.login.clone()).unwrap_or_default();
        Ok(PrDetail {
            pr: to_info(pr.repo, &t.summary, &lanes, &watches),
            body: t.body,
            comments: t
                .comments
                .iter()
                .map(|c| PrComment {
                    author: login(&c.author),
                    body: c.body.clone(),
                    created: c.created.clone(),
                    url: c.url.clone(),
                })
                .collect(),
            reviews: t
                .reviews
                .iter()
                .map(|r| PrReview {
                    author: login(&r.author),
                    state: r.state.clone(),
                    body: r.body.clone(),
                    submitted: r.submitted.clone(),
                })
                .collect(),
            review_comments: lines
                .iter()
                .map(|c| ReviewComment {
                    id: c.id,
                    author: login(&c.user),
                    body: c.body.clone(),
                    path: c.path.clone(),
                    line: c.line,
                    reply_to: c.in_reply_to_id,
                    created: c.created_at.clone(),
                    url: c.html_url.clone(),
                })
                .collect(),
            checks: t
                .summary
                .checks
                .iter()
                .map(|c| PrCheck {
                    name: c.label().to_string(),
                    result: check_state(c.outcome()),
                    url: c.url().to_string(),
                })
                .collect(),
            commits: t.commits.iter().map(|c| PrCommit { sha: c.oid.clone(), subject: c.headline.clone() }).collect(),
            files: crate::vcs::split_patch(&diff),
        })
    }

    fn pr_action(&self, pr: PrRef, action: PrAction) -> Result<PrDetail> {
        let slug = self.github_slug(pr.repo)?;
        let verb = match action {
            PrAction::Ready => PrVerb::Ready,
            PrAction::Draft => PrVerb::Draft,
            PrAction::UpdateBranch => PrVerb::UpdateBranch,
            PrAction::Close => PrVerb::Close,
            PrAction::SquashMerge => {
                // Only what is green and ready: asked of GitHub now, not of the list.
                let now = self.github.pr_thread(&slug, pr.number)?.summary;
                let info = to_info(pr.repo, &now, &[], &[]);
                if now.state != "OPEN" {
                    bail!("Pull request #{} is not open.", pr.number);
                }
                if info.draft {
                    bail!("Pull request #{} is a draft: mark it ready for review first.", pr.number);
                }
                if info.checks.failed > 0 || info.checks.pending > 0 {
                    bail!(
                        "Pull request #{} merges only with every check passed ({} failed, {} still running).",
                        pr.number,
                        info.checks.failed,
                        info.checks.pending
                    );
                }
                if info.mergeable == Mergeable::Conflicting {
                    bail!("Pull request #{} has conflicts with {}: resolve them first.", pr.number, info.base);
                }
                PrVerb::SquashMerge
            }
        };
        self.github.pr_act(&slug, pr.number, verb)?;
        log::info!("{slug}#{}: {action:?}", pr.number);
        let _ = self.fetch_prs(pr.repo, &slug);
        self.pr_view(pr)
    }
}

/// A pull request as a lane keeps it.
pub fn lane_pr_of(p: &PrSummary) -> devbench_proto::LanePr {
    let info = to_info(0, p, &[], &[]);
    let state = match p.state.as_str() {
        "MERGED" => devbench_proto::PrState::Merged,
        "CLOSED" => devbench_proto::PrState::Closed,
        _ => devbench_proto::PrState::Open,
    };
    devbench_proto::LanePr { number: p.number, url: p.url.clone(), state, draft: p.draft, checks: info.checks }
}

fn check_state(o: Outcome) -> CheckState {
    match o {
        Outcome::Pass => CheckState::Passed,
        Outcome::Fail => CheckState::Failed,
        Outcome::Pending => CheckState::Running,
        Outcome::Skipped => CheckState::Skipped,
    }
}

fn to_info(repo: RepoId, p: &PrSummary, lanes: &[LaneInfo], watches: &[crate::watch::Watch]) -> PrInfo {
    let mut checks = Checks::default();
    for c in &p.checks {
        match c.outcome() {
            Outcome::Pass => checks.passed += 1,
            Outcome::Fail => checks.failed += 1,
            Outcome::Pending => checks.pending += 1,
            Outcome::Skipped => {}
        }
    }
    PrInfo {
        repo,
        number: p.number,
        title: p.title.clone(),
        url: p.url.clone(),
        author: p.author.as_ref().map(|u| u.login.clone()).unwrap_or_default(),
        draft: p.draft,
        review: match p.review_decision.as_str() {
            "APPROVED" => Some(ReviewDecision::Approved),
            "CHANGES_REQUESTED" => Some(ReviewDecision::ChangesRequested),
            "REVIEW_REQUIRED" => Some(ReviewDecision::ReviewRequired),
            _ => None,
        },
        checks,
        mergeable: match p.mergeable.as_str() {
            "MERGEABLE" => Mergeable::Mergeable,
            "CONFLICTING" => Mergeable::Conflicting,
            _ => Mergeable::Unknown,
        },
        behind: p.merge_state == "BEHIND",
        additions: p.additions,
        deletions: p.deletions,
        head: p.head.clone(),
        base: p.base.clone(),
        labels: p.labels.iter().map(|l| l.name.clone()).collect(),
        review_requests: p.review_requests.iter().map(|r| r.label()).collect(),
        updated: p.updated.clone(),
        lane: lanes.iter().find(|l| l.repo == repo && l.branch == p.head).map(|l| l.id),
        watchers: watches.iter().filter(|w| w.repo == repo && w.number == p.number).map(|w| w.session).collect(),
    }
}
