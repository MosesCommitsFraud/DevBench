//! The issue tracker in devbenchd: issues of the known repositories from GitHub, kept for a while
//! (lists 60 s, an issue with its comments 30 s), with the lanes and sessions working on each.
//! Creating, commenting, closing, reopening, labels and assignees go to GitHub from here, under
//! the user's own sign-in; every client hears of the change.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use devbench_git::github::{Issue, IssueChange, IssueThread};
use devbench_proto::{
    Event, IssueComment, IssueDetail, IssueInfo, IssueList, IssuePr, IssueRef, IssueStates, LaneInfo, NewIssue, RepoId,
    Request, Response, SessionId,
};

use crate::daemon::Daemon;

const LIST_FOR: Duration = Duration::from_secs(60);
const DETAIL_FOR: Duration = Duration::from_secs(30);

/// A repository's issues in one state, and when they were fetched.
type Lists = HashMap<(RepoId, IssueStates), (Instant, Vec<Issue>)>;

/// What devbenchd has fetched from GitHub, and when.
#[derive(Default)]
pub struct IssueCache {
    lists: Mutex<Lists>,
    threads: Mutex<HashMap<IssueRef, (Instant, IssueThread)>>,
    login: Mutex<Option<String>>,
}

impl IssueCache {
    /// Forgets what is known about one repository's issues, after a change there.
    fn forget(&self, issue: IssueRef) {
        self.lists.lock().unwrap().retain(|(repo, _), _| *repo != issue.repo);
        self.threads.lock().unwrap().remove(&issue);
    }
}

/// Who works on which issue: lanes by their issue, sessions as attached.
struct Links {
    lanes: Vec<LaneInfo>,
    sessions: Vec<(SessionId, IssueRef)>,
}

impl Links {
    fn of(&self, issue: IssueRef) -> (Vec<devbench_proto::LaneId>, Vec<SessionId>) {
        let lanes: Vec<&LaneInfo> =
            self.lanes.iter().filter(|l| l.repo == issue.repo && l.issue == Some(issue.number)).collect();
        let mut sessions: Vec<SessionId> = lanes.iter().filter_map(|l| l.session).collect();
        sessions.extend(self.sessions.iter().filter(|(_, i)| *i == issue).map(|(s, _)| *s));
        sessions.sort_unstable();
        sessions.dedup();
        (lanes.iter().map(|l| l.id).collect(), sessions)
    }
}

impl Daemon {
    /// The issue requests, which wait for GitHub: run them off the async threads (see conn.rs).
    pub fn issue_request(&self, request: Request) -> Result<Response> {
        Ok(match request {
            Request::IssueList { repo, state, refresh } => Response::IssueList(self.issue_list(repo, state, refresh)?),
            Request::IssueView { issue, refresh } => Response::Issue(Box::new(self.issue_view(issue, refresh)?)),
            Request::IssueCreate(new) => Response::Issue(Box::new(self.issue_create(new)?)),
            Request::IssueComment { issue, body } => {
                if body.trim().is_empty() {
                    bail!("The comment is empty.");
                }
                let slug = self.slug(issue.repo)?;
                self.github.comment(&slug, issue.number, &body)?;
                Response::Issue(Box::new(self.changed(issue)?))
            }
            Request::IssueSetOpen { issue, open } => {
                let slug = self.slug(issue.repo)?;
                self.github.set_open(&slug, issue.number, open)?;
                Response::Issue(Box::new(self.changed(issue)?))
            }
            Request::IssueEdit { issue, edit } => {
                let slug = self.slug(issue.repo)?;
                let change = IssueChange {
                    add_labels: edit.add_labels,
                    remove_labels: edit.remove_labels,
                    add_assignees: edit.add_assignees,
                    remove_assignees: edit.remove_assignees,
                };
                self.github.change_issue(&slug, issue.number, &change)?;
                Response::Issue(Box::new(self.changed(issue)?))
            }
            Request::SessionIssue { session, issue } => {
                self.info(session)?;
                let before = self.store.session_issue(session)?;
                self.store.set_session_issue(session, issue)?;
                // Both issues' lists of sessions changed.
                for i in [before, issue].into_iter().flatten() {
                    if let Ok(detail) = self.issue_view(i, false) {
                        let _ = self.events.send(Event::IssueUpdated(detail.issue));
                    }
                }
                Response::Done
            }
            other => bail!("not an issue request: {other:?}"),
        })
    }

    fn slug(&self, repo: RepoId) -> Result<String> {
        let (info, _) = self.repo(repo)?;
        info.github.ok_or_else(|| anyhow!("{} has no GitHub remote, so it has no issues there.", info.name))
    }

    fn links(&self) -> Result<Links> {
        Ok(Links { lanes: self.store.lanes()?, sessions: self.store.session_issues()? })
    }

    pub(crate) fn issue_list(&self, repo: Option<RepoId>, state: IssueStates, refresh: bool) -> Result<IssueList> {
        let repos: Vec<_> = match repo {
            Some(id) => vec![self.repo(id)?.0],
            None => self.store.repos()?.into_iter().filter(|r| r.github.is_some()).collect(),
        };
        let links = self.links()?;
        let (mut issues, mut failed) = (Vec::new(), Vec::new());
        for info in repos {
            let Some(slug) = info.github.as_deref() else {
                failed.push((info.id, format!("{} has no GitHub remote.", info.name)));
                continue;
            };
            match self.cached_list(info.id, slug, state, refresh) {
                Ok(list) => issues.extend(list.into_iter().map(|i| to_info(info.id, i, &links))),
                Err(e) => failed.push((info.id, format!("{e:#}"))),
            }
        }
        if repo.is_some()
            && let Some((_, e)) = failed.first()
        {
            bail!("{e}");
        }
        issues.sort_by(|a, b| b.updated.cmp(&a.updated));
        Ok(IssueList { issues, login: self.login(), failed })
    }

    fn cached_list(&self, repo: RepoId, slug: &str, state: IssueStates, refresh: bool) -> Result<Vec<Issue>> {
        if !refresh
            && let Some((at, list)) = self.issues.lists.lock().unwrap().get(&(repo, state))
            && at.elapsed() < LIST_FOR
        {
            return Ok(list.clone());
        }
        let list = self.github.list_issues(slug, state.gh())?;
        self.issues.lists.lock().unwrap().insert((repo, state), (Instant::now(), list.clone()));
        Ok(list)
    }

    /// The signed-in user, asked once.
    fn login(&self) -> Option<String> {
        let mut login = self.issues.login.lock().unwrap();
        if login.is_none() {
            *login = self.github.login().map_err(|e| log::debug!("gh login: {e:#}")).ok();
        }
        login.clone()
    }

    pub fn issue_view(&self, issue: IssueRef, refresh: bool) -> Result<IssueDetail> {
        let cached = (!refresh)
            .then(|| self.issues.threads.lock().unwrap().get(&issue).cloned())
            .flatten()
            .filter(|(at, _)| at.elapsed() < DETAIL_FOR);
        let thread = match cached {
            Some((_, t)) => t,
            None => {
                let t = self.github.issue_thread(&self.slug(issue.repo)?, issue.number)?;
                self.issues.threads.lock().unwrap().insert(issue, (Instant::now(), t.clone()));
                t
            }
        };
        let links = self.links()?;
        let mut prs: Vec<IssuePr> =
            thread.closing_prs.iter().map(|p| IssuePr { number: p.number, url: p.url.clone() }).collect();
        for lane in links.lanes.iter().filter(|l| l.repo == issue.repo && l.issue == Some(issue.number)) {
            if let Some(pr) = &lane.pr
                && !prs.iter().any(|p| p.number == pr.number)
            {
                prs.push(IssuePr { number: pr.number, url: pr.url.clone() });
            }
        }
        let comments = thread
            .comments
            .iter()
            .map(|c| IssueComment {
                author: c.author.as_ref().map(|u| u.login.clone()).unwrap_or_default(),
                body: c.body.clone(),
                created: c.created.clone(),
                url: c.url.clone(),
            })
            .collect();
        Ok(IssueDetail { issue: to_info(issue.repo, thread.issue, &links), comments, prs })
    }

    fn issue_create(&self, new: NewIssue) -> Result<IssueDetail> {
        if new.title.trim().is_empty() {
            bail!("An issue needs a title.");
        }
        let slug = self.slug(new.repo)?;
        let made = self.github.create_issue(&slug, new.title.trim(), &new.body, &new.labels)?;
        let issue = IssueRef { repo: new.repo, number: made.number };
        if !new.assignees.is_empty() {
            let change = IssueChange { add_assignees: new.assignees, ..Default::default() };
            self.github.change_issue(&slug, made.number, &change)?;
        }
        log::info!("{slug}: issue #{} made", made.number);
        self.changed(issue)
    }

    /// After a change on GitHub: fetched again, and every client hears of it.
    fn changed(&self, issue: IssueRef) -> Result<IssueDetail> {
        self.issues.forget(issue);
        let detail = self.issue_view(issue, true)?;
        let _ = self.events.send(Event::IssueUpdated(detail.issue.clone()));
        Ok(detail)
    }
}

fn to_info(repo: RepoId, i: Issue, links: &Links) -> IssueInfo {
    let (lanes, sessions) = links.of(IssueRef { repo, number: i.number });
    IssueInfo {
        repo,
        number: i.number,
        title: i.title,
        body: i.body,
        url: i.url,
        open: i.state.eq_ignore_ascii_case("open"),
        labels: i.labels.into_iter().map(|l| l.name).collect(),
        assignees: i.assignees.into_iter().map(|u| u.login).collect(),
        author: i.author.map(|u| u.login).unwrap_or_default(),
        created: i.created,
        updated: i.updated,
        lanes,
        sessions,
    }
}
