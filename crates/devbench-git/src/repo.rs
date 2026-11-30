//! A repository and its worktrees, through the `git` program.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::command;

/// A git repository: its main checkout, which lanes are worktrees of.
#[derive(Debug, Clone)]
pub struct Repo {
    pub root: PathBuf,
}

/// One worktree of a repository, as `git worktree list` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    /// `None` for a detached HEAD.
    pub branch: Option<String>,
    pub head: String,
}

/// What a worktree holds that is not on its base yet.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    pub branch: Option<String>,
    /// Changed tracked files, staged or not.
    pub changed: usize,
    pub untracked: usize,
    /// Commits on the branch that `against` lacks, and the other way round.
    pub ahead: usize,
    pub behind: usize,
    /// Commits not on any remote branch.
    pub unpushed: usize,
}

impl Status {
    /// Nothing would be lost by removing the worktree.
    pub fn is_clean(&self) -> bool {
        self.changed == 0 && self.untracked == 0 && self.unpushed == 0
    }
}

/// Runs git in `dir` and returns its output; a failure carries git's own message.
pub(crate) fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = command("git")
        .current_dir(dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .context("running git (is it installed and on PATH?)")?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("git {}: {}", args.join(" "), err.trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

impl Repo {
    /// The repository `path` lies in (its main checkout, also when `path` is a worktree).
    pub fn open(path: &Path) -> Result<Repo> {
        let common = git(path, &["rev-parse", "--path-format=absolute", "--git-common-dir"])
            .with_context(|| format!("{} is not in a git repository", path.display()))?;
        let common = PathBuf::from(common.trim());
        let root = if common.file_name().is_some_and(|n| n == ".git") {
            common.parent().map(Path::to_path_buf).unwrap_or(common)
        } else {
            // A bare repository: its folder is the root.
            common
        };
        Ok(Repo { root })
    }

    pub fn git(&self, args: &[&str]) -> Result<String> {
        git(&self.root, args)
    }

    /// The branch lanes start from: what `origin/HEAD` points at, else `main` or `master`, else
    /// the branch the main checkout is on.
    pub fn default_branch(&self) -> Result<String> {
        if let Ok(r) = self.git(&["symbolic-ref", "--quiet", "--short", "refs/remotes/origin/HEAD"])
            && let Some(b) = r.trim().strip_prefix("origin/")
        {
            return Ok(b.to_string());
        }
        for b in ["main", "master"] {
            let exists = |r: &str| self.git(&["rev-parse", "--verify", "--quiet", r]).is_ok();
            if exists(&format!("refs/remotes/origin/{b}")) || exists(&format!("refs/heads/{b}")) {
                return Ok(b.to_string());
            }
        }
        if let Ok(b) = self.git(&["symbolic-ref", "--quiet", "--short", "HEAD"]) {
            return Ok(b.trim().to_string());
        }
        bail!("{} has neither origin/HEAD, a main or master branch, nor a branch checked out", self.root.display())
    }

    /// `owner/name` of the `origin` remote on GitHub, if it is there.
    pub fn github_slug(&self) -> Option<String> {
        let url = self.git(&["remote", "get-url", "origin"]).ok()?;
        github_slug(url.trim())
    }

    pub fn fetch(&self) -> Result<()> {
        self.git(&["fetch", "--quiet", "origin"]).map(|_| ())
    }

    /// A new worktree at `path` on a new branch `branch`, starting from `start` (e.g.
    /// `origin/master`).
    pub fn add_worktree(&self, path: &Path, branch: &str, start: &str) -> Result<()> {
        if path.exists() {
            bail!("{} exists already", path.display());
        }
        let p = path.display().to_string();
        self.git(&["worktree", "add", "--quiet", "--no-track", "-b", branch, &p, start]).map(|_| ())
    }

    /// Removes a worktree and its folder. Without `force`, git refuses when it holds changes.
    pub fn remove_worktree(&self, path: &Path, force: bool) -> Result<()> {
        let p = path.display().to_string();
        let mut args = vec!["worktree", "remove"];
        if force {
            args.push("--force");
        }
        args.push(&p);
        self.git(&args).map(|_| ())
    }

    pub fn delete_branch(&self, branch: &str, force: bool) -> Result<()> {
        self.git(&["branch", if force { "-D" } else { "-d" }, branch]).map(|_| ())
    }

    pub fn worktrees(&self) -> Result<Vec<Worktree>> {
        Ok(parse_worktrees(&self.git(&["worktree", "list", "--porcelain"])?))
    }
}

/// The state of the worktree at `path`, compared with `against` (e.g. `origin/master`).
pub fn status(path: &Path, against: &str) -> Result<Status> {
    let porcelain = git(path, &["status", "--porcelain=v1", "--branch"])?;
    let mut st = Status::default();
    for line in porcelain.lines() {
        if let Some(head) = line.strip_prefix("## ") {
            let name = head.split("...").next().unwrap_or(head);
            if !name.starts_with("HEAD (no branch)") {
                st.branch = Some(name.trim_start_matches("No commits yet on ").to_string());
            }
        } else if line.starts_with("??") {
            st.untracked += 1;
        } else if !line.is_empty() {
            st.changed += 1;
        }
    }
    if let Ok(counts) = git(path, &["rev-list", "--left-right", "--count", &format!("HEAD...{against}")]) {
        let mut it = counts.split_whitespace().filter_map(|n| n.parse().ok());
        st.ahead = it.next().unwrap_or(0);
        st.behind = it.next().unwrap_or(0);
    }
    st.unpushed = git(path, &["rev-list", "--count", "HEAD", "--not", "--remotes"])
        .ok()
        .and_then(|n| n.trim().parse().ok())
        .unwrap_or(0);
    Ok(st)
}

/// Renames the branch checked out at `path` (before it was pushed).
pub fn rename_branch(path: &Path, new: &str) -> Result<()> {
    git(path, &["branch", "-m", new]).map(|_| ())
}

fn parse_worktrees(porcelain: &str) -> Vec<Worktree> {
    porcelain
        .split("\n\n")
        .filter_map(|block| {
            let mut path = None;
            let mut head = String::new();
            let mut branch = None;
            for line in block.lines() {
                if let Some(p) = line.strip_prefix("worktree ") {
                    path = Some(PathBuf::from(p));
                } else if let Some(h) = line.strip_prefix("HEAD ") {
                    head = h.to_string();
                } else if let Some(b) = line.strip_prefix("branch ") {
                    branch = Some(b.trim_start_matches("refs/heads/").to_string());
                }
            }
            Some(Worktree { path: path?, branch, head })
        })
        .collect()
}

/// `owner/name` from a GitHub remote URL (https or ssh), else `None`.
pub fn github_slug(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("https://github.com/")
        .or_else(|| url.strip_prefix("http://github.com/"))
        .or_else(|| url.strip_prefix("git@github.com:"))
        .or_else(|| url.strip_prefix("ssh://git@github.com/"))?;
    let rest = rest.trim_end_matches('/').trim_end_matches(".git");
    let mut parts = rest.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    (!owner.is_empty() && !name.is_empty() && parts.next().is_none()).then(|| format!("{owner}/{name}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A repository with one commit on `master` and a bare "origin" it was pushed to, in a
    /// folder of its own under the build folder.
    struct Fixture {
        dir: PathBuf,
        repo: Repo,
    }

    impl Fixture {
        fn new(name: &str) -> Fixture {
            let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/git-test").join(name);
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("origin.git")).unwrap();
            git(&dir.join("origin.git"), &["init", "--quiet", "--bare", "-b", "master"]).unwrap();
            let main = dir.join("main repo");
            std::fs::create_dir_all(&main).unwrap();
            git(&main, &["init", "--quiet", "-b", "master"]).unwrap();
            git(&main, &["config", "user.name", "Test"]).unwrap();
            git(&main, &["config", "user.email", "test@example.com"]).unwrap();
            std::fs::write(main.join("README.md"), "hello\n").unwrap();
            git(&main, &["add", "README.md"]).unwrap();
            git(&main, &["commit", "--quiet", "-m", "first"]).unwrap();
            let origin = dir.join("origin.git").display().to_string();
            git(&main, &["remote", "add", "origin", &origin]).unwrap();
            git(&main, &["push", "--quiet", "-u", "origin", "master"]).unwrap();
            git(&main, &["remote", "set-head", "origin", "master"]).unwrap();
            Fixture { repo: Repo::open(&main).unwrap(), dir }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn worktrees_branches_and_status() {
        let f = Fixture::new("worktrees");
        assert_eq!(f.repo.default_branch().unwrap(), "master");
        let lane = f.dir.join("lanes").join("12 add cli");
        f.repo.add_worktree(&lane, "12-add-cli", "origin/master").unwrap();
        assert!(lane.join("README.md").is_file());
        assert_eq!(Repo::open(&lane).unwrap().root, f.repo.root, "a worktree opens as its repository");

        let trees = f.repo.worktrees().unwrap();
        assert_eq!(trees.len(), 2);
        assert_eq!(trees[1].branch.as_deref(), Some("12-add-cli"));

        let clean = status(&lane, "origin/master").unwrap();
        assert_eq!(clean.branch.as_deref(), Some("12-add-cli"));
        assert!(clean.is_clean(), "{clean:?}");

        std::fs::write(lane.join("README.md"), "changed\n").unwrap();
        std::fs::write(lane.join("new.txt"), "new\n").unwrap();
        let dirty = status(&lane, "origin/master").unwrap();
        assert_eq!((dirty.changed, dirty.untracked), (1, 1));
        assert!(!dirty.is_clean());
        assert!(f.repo.remove_worktree(&lane, false).is_err(), "git keeps a worktree with changes");

        git(&lane, &["-c", "user.name=T", "-c", "user.email=t@example.com", "commit", "--quiet", "-am", "change"])
            .unwrap();
        let committed = status(&lane, "origin/master").unwrap();
        assert_eq!((committed.ahead, committed.behind, committed.unpushed), (1, 0, 1));

        rename_branch(&lane, "34-add-cli").unwrap();
        assert_eq!(status(&lane, "origin/master").unwrap().branch.as_deref(), Some("34-add-cli"));

        std::fs::remove_file(lane.join("new.txt")).unwrap();
        f.repo.remove_worktree(&lane, false).unwrap();
        assert!(!lane.exists());
        assert!(f.repo.delete_branch("34-add-cli", false).is_err(), "an unmerged branch is kept");
        f.repo.delete_branch("34-add-cli", true).unwrap();
    }

    #[test]
    fn github_slugs() {
        assert_eq!(github_slug("https://github.com/octo/repo.git").as_deref(), Some("octo/repo"));
        assert_eq!(github_slug("https://github.com/octo/repo").as_deref(), Some("octo/repo"));
        assert_eq!(github_slug("git@github.com:octo/repo.git").as_deref(), Some("octo/repo"));
        assert_eq!(github_slug("ssh://git@github.com/octo/repo.git").as_deref(), Some("octo/repo"));
        assert_eq!(github_slug("https://gitlab.com/octo/repo.git"), None);
        assert_eq!(github_slug("https://github.com/octo"), None);
    }

    #[test]
    fn worktree_list_parsing() {
        let text = "worktree /w/main\nHEAD abc\nbranch refs/heads/master\n\nworktree /w/lane\nHEAD def\ndetached\n";
        let trees = parse_worktrees(text);
        assert_eq!(trees[0].branch.as_deref(), Some("master"));
        assert_eq!(trees[1], Worktree { path: "/w/lane".into(), branch: None, head: "def".into() });
    }
}
