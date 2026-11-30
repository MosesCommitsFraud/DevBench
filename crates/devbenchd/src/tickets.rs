//! Tickets for lanes made from a description: the agent writes a brief, the user reviews it when
//! the project asks for that, and it becomes a GitHub issue when the project's rule says:
//! at once, before the first push, or before the pull request. Until then a push or a pull
//! request that would need the issue is refused, with a reason the agent can act on.
//!
//! Every lane opens its pull request with an issue: a lane without one cannot.

use std::path::Path;

use anyhow::{Result, anyhow, bail};
use devbench_git::names;
use devbench_proto::{Brief, Event, LaneId, LaneInfo, SessionId, TicketWhen};
use serde_json::Value;

use crate::daemon::Daemon;

/// What a shell command is about to do, as far as tickets care.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Push,
    PullRequest,
    Other,
}

/// Reads a shell command for `git push` and `gh pr create`, also inside a chain (`&&`, `;`, `|`).
/// Only the first word of each command counts as its program.
pub fn step(command: &str) -> Step {
    let mut found = Step::Other;
    for words in commands(command) {
        let Some(first) = words.first() else { continue };
        let program = first.rsplit(['/', '\\']).next().unwrap_or(first).trim_end_matches(".exe");
        let rest = &words[1..];
        if program == "gh" && rest.len() >= 2 && rest[0] == "pr" && rest[1] == "create" {
            return Step::PullRequest;
        }
        // `git push`, also with options before it (`git -C sub push`).
        if program == "git" && rest.iter().take(4).any(|r| r == "push") {
            found = Step::Push;
        }
    }
    found
}

/// The commands of a shell line, each as its words: split at `; & | ( )` and line breaks, and
/// at spaces, but not inside quotes.
pub(crate) fn commands(line: &str) -> Vec<Vec<String>> {
    let (mut all, mut words, mut word) = (Vec::new(), Vec::new(), String::new());
    let mut quote: Option<char> = None;
    let end_word = |word: &mut String, words: &mut Vec<String>| {
        if !word.is_empty() {
            words.push(std::mem::take(word));
        }
    };
    for c in line.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => word.push(c),
            None if c == '"' || c == '\'' => quote = Some(c),
            None if ";&|()\n".contains(c) => {
                end_word(&mut word, &mut words);
                if !words.is_empty() {
                    all.push(std::mem::take(&mut words));
                }
            }
            None if c.is_whitespace() => end_word(&mut word, &mut words),
            None => word.push(c),
        }
    }
    end_word(&mut word, &mut words);
    if !words.is_empty() {
        all.push(words);
    }
    all
}

impl Daemon {
    pub fn lane_of_session(&self, session: SessionId) -> Result<LaneInfo> {
        self.store
            .lanes()?
            .into_iter()
            .find(|l| l.session == Some(session))
            .ok_or_else(|| anyhow!("Session {session} does not work in a lane."))
    }

    pub(crate) fn lane(&self, id: LaneId) -> Result<LaneInfo> {
        self.store.lanes()?.into_iter().find(|l| l.id == id).ok_or_else(|| anyhow!("There is no lane {id}."))
    }

    pub(crate) fn save_lane(&self, lane: &LaneInfo) -> Result<()> {
        self.store.save_lane(lane)?;
        let _ = self.events.send(Event::LaneUpdated(lane.clone()));
        Ok(())
    }

    /// The agent filed the ticket for its lane. Answers what happens with it, for the agent.
    pub fn lane_ticket(&self, session: SessionId, brief: Brief) -> Result<String> {
        if brief.title.trim().is_empty() || brief.goal.trim().is_empty() {
            bail!("A ticket needs a title and a goal.");
        }
        let mut lane = self.lane_of_session(session)?;
        if let Some(n) = lane.issue {
            return Ok(format!("This lane belongs to issue #{n} already; there is nothing to file."));
        }
        let rule = self.repo_project(lane.repo)?.ticket;
        lane.brief = Some(brief);
        lane.brief_approved = !rule.review;
        if rule.review {
            self.save_lane(&lane)?;
            return Ok("The ticket waits for the user's review in DevBench. Carry on with the work; \
                       pushing and opening the pull request wait for it."
                .into());
        }
        self.after_approval(lane, rule.create)
    }

    /// The user accepted (perhaps after editing) or dropped a brief waiting for review.
    pub fn lane_review(&self, id: LaneId, approve: bool, edited: Option<Brief>) -> Result<LaneInfo> {
        let mut lane = self.lane(id)?;
        if lane.issue.is_some() {
            bail!("The lane has its issue already.");
        }
        if !approve {
            lane.brief = None;
            lane.brief_approved = false;
            self.save_lane(&lane)?;
            return Ok(lane);
        }
        lane.brief = edited.or(lane.brief).ok_or_else(|| anyhow!("The lane has no ticket to accept."))?.into();
        lane.brief_approved = true;
        let rule = self.repo_project(lane.repo)?.ticket;
        self.after_approval(lane.clone(), rule.create)?;
        self.lane(id)
    }

    /// An accepted brief: filed now, or kept for the push or the pull request.
    fn after_approval(&self, mut lane: LaneInfo, when: TicketWhen) -> Result<String> {
        match when {
            TicketWhen::Now => {
                let n = self.file_issue(&mut lane)?;
                Ok(format!("Filed as issue #{n}. The branch is now {}.", lane.branch))
            }
            TicketWhen::Push => {
                self.save_lane(&lane)?;
                Ok("The ticket becomes an issue right before the first push.".into())
            }
            TicketWhen::Pr => {
                self.save_lane(&lane)?;
                Ok("The ticket becomes an issue right before the pull request.".into())
            }
        }
    }

    /// Files the lane's accepted brief as a GitHub issue and puts its number in front of the
    /// branch's name, as long as the branch is not on the remote yet.
    pub(crate) fn file_issue(&self, lane: &mut LaneInfo) -> Result<u64> {
        let brief = lane.brief.clone().ok_or_else(|| anyhow!("The lane has no ticket."))?;
        let (info, repo) = self.repo(lane.repo)?;
        let slug =
            info.github.ok_or_else(|| anyhow!("{} has no GitHub remote, so the ticket cannot be filed.", info.name))?;
        let labels = self.repo_project(lane.repo)?.ticket.labels;
        let issue = self.github.create_issue(&slug, &brief.title, &brief.body(), &labels)?;
        give_issue(&repo, lane, issue.number, &issue.title);
        self.save_lane(lane)?;
        log::info!("lane {}: filed issue #{}", lane.id, issue.number);
        Ok(issue.number)
    }

    /// The user gave a lane without an issue an existing one.
    pub fn lane_attach(&self, id: LaneId, number: u64) -> Result<LaneInfo> {
        let mut lane = self.lane(id)?;
        if let Some(n) = lane.issue {
            bail!("The lane works on issue #{n} already.");
        }
        let (info, repo) = self.repo(lane.repo)?;
        let slug = info.github.ok_or_else(|| anyhow!("{} has no GitHub remote.", info.name))?;
        let issue = self.github.issue(&slug, number)?;
        if let Some(other) = self.store.lanes()?.iter().find(|l| l.repo == lane.repo && l.issue == Some(number)) {
            bail!("Issue #{number} has a lane already: {}.", other.branch);
        }
        give_issue(&repo, &mut lane, number, &issue.title);
        self.save_lane(&lane)?;
        log::info!("lane {}: attached to issue #{number}", lane.id);
        Ok(lane)
    }

    /// Before a shell command of an agent in a lane: refuses a push or a pull request that needs
    /// the lane's issue first, filing it when the rule says now is the time.
    pub fn lane_tool_check(&self, session: SessionId, tool: &str, input: &Value) -> Option<String> {
        if !matches!(tool, "Bash" | "PowerShell") {
            return None;
        }
        let command = input.get("command").and_then(Value::as_str)?;
        let step = step(command);
        if step == Step::Other {
            return None;
        }
        let mut lane = self.lane_of_session(session).ok()?;
        if let Some(n) = lane.issue {
            let closes = command.contains(&format!("#{n}"));
            return (step == Step::PullRequest && !closes)
                .then(|| format!("Say \"Closes #{n}\" in the pull request's body, so it closes this lane's issue."));
        }
        if lane.pr.is_some() {
            return None;
        }
        let when = self.repo_project(lane.repo).map(|p| p.ticket.create).unwrap_or_default();
        let due = match step {
            Step::Push => when != TicketWhen::Pr,
            _ => true,
        };
        if !due {
            return None;
        }
        Some(match (&lane.brief, lane.brief_approved) {
            (None, _) => "This lane has no ticket yet. Write one with the ticket_create tool (title, goal, done when) \
                          before you push or open a pull request."
                .to_string(),
            (Some(_), false) => "This lane's ticket waits for the user's review in DevBench. Ask the user to look at \
                                 it; push and open the pull request once it is accepted."
                .to_string(),
            (Some(_), true) => match self.file_issue(&mut lane) {
                Ok(n) => format!(
                    "The ticket is now issue #{n} and the branch is now {}. Run the command again with that branch{}.",
                    lane.branch,
                    if step == Step::PullRequest {
                        format!(", and say \"Closes #{n}\" in the body")
                    } else {
                        String::new()
                    }
                ),
                Err(e) => format!("Filing this lane's ticket failed: {e:#}"),
            },
        })
    }
}

/// The lane works on issue `number` now: its title, no ticket left to write, and the number in
/// front of the branch's name as long as the branch is not on the remote yet.
fn give_issue(repo: &devbench_git::Repo, lane: &mut LaneInfo, number: u64, title: &str) {
    lane.issue = Some(number);
    lane.title = title.to_string();
    lane.brief = None;
    lane.brief_approved = false;
    let pushed =
        repo.git(&["rev-parse", "--verify", "--quiet", &format!("refs/remotes/origin/{}", lane.branch)]).is_ok();
    if !pushed {
        let renamed = names::with_issue(&lane.branch, number);
        if renamed != lane.branch && devbench_git::rename_branch(Path::new(&lane.path), &renamed).is_ok() {
            lane.branch = renamed;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_pushes_and_pull_requests() {
        assert_eq!(step("git push -u origin HEAD"), Step::Push);
        assert_eq!(step("git -C sub push"), Step::Push);
        assert_eq!(step("cargo test && git push"), Step::Push);
        assert_eq!(step("\"C:/Program Files/Git/bin/git.exe\" push"), Step::Push);
        assert_eq!(step("git push && gh pr create --draft --fill"), Step::PullRequest);
        assert_eq!(step("gh pr create --title 'x' --body 'Closes #4'"), Step::PullRequest);
        assert_eq!(step("git status"), Step::Other);
        assert_eq!(step("gh pr view 3"), Step::Other);
        assert_eq!(step("echo git push later"), Step::Other, "only as a program");
    }
}
