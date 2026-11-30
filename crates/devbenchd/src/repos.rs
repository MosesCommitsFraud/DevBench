//! Repositories the daemon knows: adding one (a folder on this machine, or `owner/name` on
//! GitHub, cloned into the sandbox root), its open issues and its project settings.
//!
//! Repositories that are on this machine already stay where they are. Only the worktrees of
//! lanes go under the sandbox root, and repositories cloned for DevBench.

use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow, bail};
use devbench_git::Repo;
use devbench_proto::{Event, IssueInfo, Project, RepoId, RepoInfo, Request, Response};

use crate::daemon::Daemon;
use crate::project;

impl Daemon {
    /// The repository requests, which may wait for git or GitHub: run them off the async
    /// threads (see conn.rs).
    pub fn repo_request(&self, request: Request) -> Result<Response> {
        Ok(match request {
            Request::RepoAdd { source } => Response::Repo(self.repo_add(&source)?),
            Request::RepoList => Response::Repos(self.store.repos()?),
            Request::RepoRemove { repo } => {
                self.repo(repo)?;
                self.store.remove_repo(repo)?;
                let _ = self.events.send(Event::RepoRemoved { repo });
                Response::Done
            }
            Request::RepoIssues { repo } => Response::Issues(self.repo_issues(repo)?),
            Request::RepoProject { repo } => Response::Project(Box::new(self.repo_project(repo)?)),
            other => bail!("not a repository request: {other:?}"),
        })
    }

    pub fn repo(&self, id: RepoId) -> Result<(RepoInfo, Repo)> {
        let info = self
            .store
            .repos()?
            .into_iter()
            .find(|r| r.id == id)
            .ok_or_else(|| anyhow!("There is no repository {id}."))?;
        let repo = Repo::open(Path::new(&info.path))?;
        Ok((info, repo))
    }

    fn repo_add(&self, source: &str) -> Result<RepoInfo> {
        let source = source.trim();
        let path = Path::new(source);
        let repo = if path.is_dir() {
            Repo::open(path)?
        } else if is_github_slug(source) {
            if let Some(known) = self.store.repos()?.into_iter().find(|r| r.github.as_deref() == Some(source)) {
                return Ok(known);
            }
            let name = source.rsplit('/').next().unwrap_or(source);
            let target = self.sandbox_root.join(name);
            if !target.exists() {
                std::fs::create_dir_all(&self.sandbox_root)?;
                devbench_git::github::clone(source, &target)?;
            }
            Repo::open(&target)?
        } else {
            bail!("{source} is neither a folder on this machine nor owner/name on GitHub.");
        };
        if let Some(known) = self.store.repos()?.into_iter().find(|r| same_path(Path::new(&r.path), &repo.root)) {
            return Ok(known);
        }
        let folder = repo.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let name = project::load(&repo, None).map(|p| p.name).unwrap_or(folder);
        let info = RepoInfo {
            id: 0,
            name,
            path: repo.root.display().to_string(),
            github: repo.github_slug(),
            has_project_file: repo.root.join(project::FILE).is_file(),
        };
        let info = self.store.add_repo(info)?;
        log::info!("repository {} added: {}", info.id, info.path);
        let _ = self.events.send(Event::RepoAdded(info.clone()));
        Ok(info)
    }

    fn repo_issues(&self, id: RepoId) -> Result<Vec<IssueInfo>> {
        let (info, _) = self.repo(id)?;
        let slug = info
            .github
            .ok_or_else(|| anyhow!("{} has no GitHub remote (origin), so it has no issues there.", info.name))?;
        Ok(self
            .github
            .issues(&slug)?
            .into_iter()
            .map(|i| IssueInfo {
                number: i.number,
                title: i.title,
                body: i.body,
                url: i.url,
                labels: i.labels.into_iter().map(|l| l.name).collect(),
                assignees: i.assignees.into_iter().map(|u| u.login).collect(),
            })
            .collect())
    }

    pub fn repo_project(&self, id: RepoId) -> Result<Project> {
        let (info, repo) = self.repo(id)?;
        let local = project::local_file(&info.name);
        project::load(&repo, local.as_deref())
    }
}

/// `owner/name`: two parts of letters, digits, `-`, `_` and `.`, and nothing else.
fn is_github_slug(s: &str) -> bool {
    let ok = |p: &str| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    matches!(s.split_once('/'), Some((o, n)) if ok(o) && ok(n))
}

/// Paths as the file system sees them: on Windows without regard to case and slashes.
fn same_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| -> PathBuf {
        let c = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        if cfg!(windows) { PathBuf::from(c.to_string_lossy().to_lowercase().replace('/', "\\")) } else { c }
    };
    norm(a) == norm(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_slugs_are_told_apart_from_paths() {
        assert!(is_github_slug("octo/repo"));
        assert!(is_github_slug("Octo-Cat/my.repo_2"));
        assert!(!is_github_slug("octo"));
        assert!(!is_github_slug("/home/user/repo"));
        assert!(!is_github_slug(r"C:\DEV\repo"));
        assert!(!is_github_slug("a/b/c"));
        assert!(!is_github_slug("https://github.com/octo/repo"));
    }
}
