//! git for a session's folder: its state (from `git status --porcelain=v2`), snapshots of the
//! working tree, diffs between them, and commits from the app.
//!
//! A snapshot is a tree object written through a temporary index (a copy of the real one, so
//! only changed files are read again): it holds the working tree as it is, new files included and
//! ignored files left out, and touches neither the user's index nor their working tree. The
//! snapshot taken when a prompt is sent is kept under `refs/devbench/checkpoints/<session>/<n>`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use devbench_proto::{ChangeKind, Diff, DiffScope, FileChange, FileDiff, SessionId};

/// git's empty tree, the "before" of a repository without commits.
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
/// A file's patch is cut after this many bytes.
const PATCH_LIMIT: usize = 200_000;

fn git_cmd(dir: &Path) -> std::process::Command {
    let mut c = devbench_git::command("git");
    c.arg("-C").arg(dir).args(["-c", "core.quotePath=false"]);
    c
}

pub fn git(dir: &Path, args: &[&str]) -> Result<String> {
    git_env(dir, args, &[])
}

fn git_env(dir: &Path, args: &[&str], env: &[(&str, &std::ffi::OsStr)]) -> Result<String> {
    let mut c = git_cmd(dir);
    c.args(args);
    for (k, v) in env {
        c.env(k, v);
    }
    let out = c.output().context("running git")?;
    if !out.status.success() {
        bail!("git {}: {}", args.first().copied().unwrap_or(""), String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The top folder of the repository `dir` is in, if it is in one.
pub fn root(dir: &Path) -> Option<PathBuf> {
    git(dir, &["rev-parse", "--show-toplevel"]).ok().map(|s| PathBuf::from(s.trim())).filter(|p| p.is_dir())
}

/// What `git status --porcelain=v2 --branch` says, before line counts.
#[derive(Debug, Default, PartialEq)]
pub struct Porcelain {
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub files: Vec<FileChange>,
}

/// Reads `git status --porcelain=v2 --branch -z` output.
pub fn parse_porcelain(out: &str) -> Porcelain {
    let mut p = Porcelain::default();
    let mut records = out.split('\0').filter(|r| !r.is_empty());
    while let Some(r) = records.next() {
        if let Some(h) = r.strip_prefix("# ") {
            if let Some(b) = h.strip_prefix("branch.head ") {
                p.branch = (b != "(detached)").then(|| b.to_string());
            } else if let Some(u) = h.strip_prefix("branch.upstream ") {
                p.upstream = Some(u.to_string());
            } else if let Some(ab) = h.strip_prefix("branch.ab ") {
                for part in ab.split(' ') {
                    if let Some(n) = part.strip_prefix('+') {
                        p.ahead = n.parse().unwrap_or(0);
                    } else if let Some(n) = part.strip_prefix('-') {
                        p.behind = n.parse().unwrap_or(0);
                    }
                }
            }
            continue;
        }
        let change = |path: &str, old: Option<String>, kind| FileChange {
            path: path.to_string(),
            old_path: old,
            kind,
            added: None,
            removed: None,
        };
        match r.as_bytes().first() {
            Some(b'1') => {
                let f: Vec<&str> = r.splitn(9, ' ').collect();
                if let (Some(xy), Some(path)) = (f.get(1), f.get(8)) {
                    p.files.push(change(path, None, kind_of(xy)));
                }
            }
            Some(b'2') => {
                let f: Vec<&str> = r.splitn(10, ' ').collect();
                let old = records.next().map(str::to_string);
                if let (Some(xy), Some(path)) = (f.get(1), f.get(9)) {
                    p.files.push(change(path, old, kind_of(xy)));
                }
            }
            Some(b'u') => {
                if let Some(path) = r.splitn(11, ' ').nth(10) {
                    p.files.push(change(path, None, ChangeKind::Conflicted));
                }
            }
            Some(b'?') => p.files.push(change(&r[2..], None, ChangeKind::Untracked)),
            _ => {}
        }
    }
    p
}

/// The kind of change from porcelain's `XY`: the working tree's side if it has one.
fn kind_of(xy: &str) -> ChangeKind {
    let b = xy.as_bytes();
    let c = if b.get(1).is_some_and(|c| *c != b'.') { b[1] } else { b.first().copied().unwrap_or(b'M') };
    match c {
        b'A' => ChangeKind::Added,
        b'D' => ChangeKind::Deleted,
        b'R' => ChangeKind::Renamed,
        b'C' => ChangeKind::Copied,
        b'T' => ChangeKind::TypeChanged,
        _ => ChangeKind::Modified,
    }
}

/// The state of the repository `dir` is in, with line counts per file.
pub fn status(dir: &Path) -> Result<Porcelain> {
    let out = git(dir, &["status", "--porcelain=v2", "--branch", "-z", "--untracked-files=all"])?;
    let mut p = parse_porcelain(&out);
    let from = head_tree(dir).unwrap_or_else(|| EMPTY_TREE.to_string());
    let counts = numstat(dir, &[&from])?;
    let top = root(dir).unwrap_or_else(|| dir.to_path_buf());
    for f in &mut p.files {
        if f.kind == ChangeKind::Untracked {
            if let Some(n) = count_lines(&top.join(&f.path)) {
                (f.added, f.removed) = (Some(n), Some(0));
            }
        } else if let Some(&(a, r)) = counts.get(&f.path) {
            (f.added, f.removed) = (a, r);
        }
    }
    Ok(p)
}

fn head_tree(dir: &Path) -> Option<String> {
    git(dir, &["rev-parse", "--verify", "--quiet", "HEAD^{tree}"]).ok().map(|s| s.trim().to_string())
}

/// Lines added and removed per path, `git diff --numstat` against `args` (the working tree when
/// only one is given). Binary files have `None`.
/// Lines added and removed per path; `None` for a binary file.
type LineCounts = HashMap<String, (Option<u32>, Option<u32>)>;

fn numstat(dir: &Path, args: &[&str]) -> Result<LineCounts> {
    let mut all = vec!["diff", "--numstat", "-z", "-M", "--no-ext-diff"];
    all.extend(args);
    let out = git(dir, &all)?;
    let mut map = HashMap::new();
    let mut fields = out.split('\0');
    while let Some(f) = fields.next() {
        let mut parts = f.splitn(3, '\t');
        let (Some(a), Some(r), Some(path)) = (parts.next(), parts.next(), parts.next()) else { continue };
        // A rename: the path field is empty and the old and new paths follow.
        let path = if path.is_empty() {
            let _old = fields.next();
            fields.next().unwrap_or("").to_string()
        } else {
            path.to_string()
        };
        map.insert(path, (a.parse().ok(), r.parse().ok()));
    }
    Ok(map)
}

/// Lines of a text file; `None` for a binary or very large one.
fn count_lines(path: &Path) -> Option<u32> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() > 4_000_000 {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    if bytes.iter().take(8000).any(|b| *b == 0) {
        return None;
    }
    let n = bytes.iter().filter(|b| **b == b'\n').count();
    Some((n + usize::from(!bytes.is_empty() && !bytes.ends_with(b"\n"))) as u32)
}

/// Commits ahead of and behind `base` (`origin/<base>` where it exists).
pub fn ahead_behind(dir: &Path, base: &str) -> Option<(u32, u32)> {
    let remote = format!("origin/{base}");
    let base_ref =
        if git(dir, &["rev-parse", "--verify", "--quiet", &remote]).is_ok() { remote } else { base.to_string() };
    let out = git(dir, &["rev-list", "--left-right", "--count", &format!("{base_ref}...HEAD")]).ok()?;
    let mut n = out.split_whitespace().map(|x| x.parse().unwrap_or(0));
    let behind = n.next()?;
    Some((n.next()?, behind))
}

/// The working tree as a tree object, new files included, ignored ones not.
pub fn snapshot(dir: &Path) -> Result<String> {
    let top = root(dir).context("not in a git repository")?;
    let real = PathBuf::from(git(&top, &["rev-parse", "--path-format=absolute", "--git-path", "index"])?.trim());
    let tmp = std::env::temp_dir().join(format!("devbench-index-{}-{}", std::process::id(), unique()));
    if real.is_file() {
        std::fs::copy(&real, &tmp).context("copying the index")?;
    }
    let env = [("GIT_INDEX_FILE", tmp.as_os_str())];
    let result = git_env(&top, &["add", "-A", "--", "."], &env)
        .and_then(|_| git_env(&top, &["write-tree"], &env))
        .map(|t| t.trim().to_string());
    let _ = std::fs::remove_file(&tmp);
    result
}

fn unique() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    N.fetch_add(1, Ordering::Relaxed)
}

fn checkpoint_prefix(session: SessionId) -> String {
    format!("refs/devbench/checkpoints/{session}/")
}

/// The session's checkpoints, oldest first: `(number, tree)`.
pub fn checkpoints(dir: &Path, session: SessionId) -> Vec<(u32, String)> {
    let out = git(dir, &["for-each-ref", "--format=%(refname) %(objectname)", &checkpoint_prefix(session)])
        .unwrap_or_default();
    let mut all: Vec<(u32, String)> = out
        .lines()
        .filter_map(|l| {
            let (name, oid) = l.split_once(' ')?;
            Some((name.rsplit('/').next()?.parse().ok()?, oid.to_string()))
        })
        .collect();
    all.sort_unstable();
    all
}

/// Takes a snapshot for a prompt the session just got.
pub fn checkpoint(dir: &Path, session: SessionId) -> Result<u32> {
    let tree = snapshot(dir)?;
    let n = checkpoints(dir, session).last().map(|(n, _)| n + 1).unwrap_or(1);
    git(dir, &["update-ref", &format!("{}{n}", checkpoint_prefix(session)), &tree])?;
    Ok(n)
}

/// Removes a session's checkpoints.
pub fn drop_checkpoints(dir: &Path, session: SessionId) {
    for (n, _) in checkpoints(dir, session) {
        let _ = git(dir, &["update-ref", "-d", &format!("{}{n}", checkpoint_prefix(session))]);
    }
}

/// The diff for `scope`, with the base branch for [`DiffScope::Branch`].
pub fn diff(dir: &Path, session: SessionId, scope: &DiffScope, base: Option<&str>, ignore_ws: bool) -> Result<Diff> {
    let (from, to) = match scope {
        DiffScope::Uncommitted => (head_tree(dir).unwrap_or_else(|| EMPTY_TREE.into()), snapshot(dir)?),
        DiffScope::Branch => {
            let base = base.context("this folder has no base branch to compare with")?;
            let remote = format!("origin/{base}");
            let base_ref = if git(dir, &["rev-parse", "--verify", "--quiet", &remote]).is_ok() {
                remote
            } else {
                base.to_string()
            };
            let fork = git(dir, &["merge-base", &base_ref, "HEAD"])?.trim().to_string();
            (fork, snapshot(dir)?)
        }
        DiffScope::Commit { sha } => {
            if sha.starts_with('-') {
                bail!("{sha:?} is not a commit");
            }
            let commit = git(dir, &["rev-parse", "--verify", &format!("{sha}^{{commit}}")])?.trim().to_string();
            let parent = git(dir, &["rev-parse", "--verify", "--quiet", &format!("{commit}^")])
                .map(|p| p.trim().to_string())
                .unwrap_or_else(|_| EMPTY_TREE.into());
            (parent, commit)
        }
        DiffScope::LastPrompt => {
            let (_, tree) = checkpoints(dir, session).pop().context("no prompt has a snapshot yet")?;
            (tree, snapshot(dir)?)
        }
    };
    let mut args = vec!["diff", "--no-color", "--no-ext-diff", "-M", "--src-prefix=a/", "--dst-prefix=b/"];
    if ignore_ws {
        args.push("-w");
    }
    args.extend([from.as_str(), to.as_str()]);
    let patch = git(dir, &args)?;
    Ok(Diff { scope: scope.clone(), files: split_patch(&patch) })
}

/// Splits a unified diff into its files.
pub fn split_patch(patch: &str) -> Vec<FileDiff> {
    let mut files = Vec::new();
    for part in patch
        .split("\ndiff --git ")
        .enumerate()
        .map(|(i, p)| if i == 0 { p.strip_prefix("diff --git ").unwrap_or(p) } else { p })
    {
        if part.trim().is_empty() {
            continue;
        }
        let mut lines = part.lines();
        let header = lines.next().unwrap_or("");
        // `a/<path> b/<path>`: both halves are as long when the path did not change.
        let same = header.len().checked_sub(5).filter(|n| n % 2 == 0).map(|n| header[2..2 + n / 2].to_string());
        let mut f = FileDiff {
            path: same.clone().unwrap_or_default(),
            old_path: None,
            kind: ChangeKind::Modified,
            added: 0,
            removed: 0,
            binary: false,
            patch: String::new(),
            truncated: false,
        };
        let mut in_hunks = false;
        for line in lines {
            if !in_hunks {
                if let Some(p) = line.strip_prefix("rename from ") {
                    f.old_path = Some(p.to_string());
                    f.kind = ChangeKind::Renamed;
                } else if let Some(p) = line.strip_prefix("rename to ") {
                    f.path = p.to_string();
                } else if line.starts_with("new file mode") {
                    f.kind = ChangeKind::Added;
                } else if line.starts_with("deleted file mode") {
                    f.kind = ChangeKind::Deleted;
                } else if line.starts_with("Binary files") {
                    f.binary = true;
                } else if let Some(p) = line.strip_prefix("+++ b/") {
                    f.path = p.to_string();
                } else if let Some(p) = line.strip_prefix("--- a/")
                    && f.path.is_empty()
                {
                    f.path = p.to_string();
                } else if line.starts_with("@@") {
                    in_hunks = true;
                }
            }
            if in_hunks {
                if line.starts_with('+') {
                    f.added += 1;
                } else if line.starts_with('-') {
                    f.removed += 1;
                }
                if f.patch.len() < PATCH_LIMIT {
                    f.patch.push_str(line);
                    f.patch.push('\n');
                } else {
                    f.truncated = true;
                }
            }
        }
        files.push(f);
    }
    files
}

/// Commits `paths` only, with `message`; other changes stay as they are.
pub fn commit(dir: &Path, paths: &[String], message: &str, push: bool) -> Result<()> {
    if paths.is_empty() {
        bail!("Choose the files to commit.");
    }
    if message.trim().is_empty() {
        bail!("A commit needs a message.");
    }
    if paths.iter().any(|p| p.starts_with('-')) {
        bail!("A path may not start with '-'.");
    }
    let top = root(dir).context("not in a git repository")?;
    let mut add = vec!["add", "-A", "--"];
    add.extend(paths.iter().map(String::as_str));
    git(&top, &add)?;
    let mut commit = vec!["commit", "--quiet", "-m", message, "--only", "--"];
    commit.extend(paths.iter().map(String::as_str));
    git(&top, &commit)?;
    if push {
        git_env(&top, &["push", "--quiet", "-u", "origin", "HEAD"], &[("GIT_TERMINAL_PROMPT", "0".as_ref())])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_porcelain_v2() {
        let out = "# branch.oid abc\0# branch.head 12-fix\0# branch.upstream origin/12-fix\0# branch.ab +2 -1\0\
                   1 .M N... 100644 100644 100644 a b src/main file.rs\0\
                   2 R. N... 100644 100644 100644 a b R100 new name.rs\0old name.rs\0\
                   1 D. N... 100644 000000 000000 a b gone.rs\0\
                   u UU N... 100644 100644 100644 100644 a b c both.rs\0\
                   ? new.txt\0";
        let p = parse_porcelain(out);
        assert_eq!(p.branch.as_deref(), Some("12-fix"));
        assert_eq!(p.upstream.as_deref(), Some("origin/12-fix"));
        assert_eq!((p.ahead, p.behind), (2, 1));
        let got: Vec<_> = p.files.iter().map(|f| (f.path.as_str(), f.old_path.as_deref(), f.kind)).collect();
        assert_eq!(
            got,
            [
                ("src/main file.rs", None, ChangeKind::Modified),
                ("new name.rs", Some("old name.rs"), ChangeKind::Renamed),
                ("gone.rs", None, ChangeKind::Deleted),
                ("both.rs", None, ChangeKind::Conflicted),
                ("new.txt", None, ChangeKind::Untracked),
            ]
        );
        assert_eq!(parse_porcelain("# branch.head (detached)\0").branch, None);
    }

    #[test]
    fn splits_a_patch_into_files() {
        let patch = "diff --git a/a b.txt b/a b.txt\nindex 1..2 100644\n--- a/a b.txt\n+++ b/a b.txt\n@@ -1,2 +1,2 @@\n one\n-two\n+zwei\n\
                     diff --git a/new.rs b/new.rs\nnew file mode 100644\nindex 0..1\n--- /dev/null\n+++ b/new.rs\n@@ -0,0 +1 @@\n+fn main() {}\n\
                     diff --git a/old.rs b/moved.rs\nsimilarity index 100%\nrename from old.rs\nrename to moved.rs\n\
                     diff --git a/logo.png b/logo.png\nindex 1..2 100644\nBinary files a/logo.png and b/logo.png differ\n";
        let files = split_patch(patch);
        let got: Vec<_> = files
            .iter()
            .map(|f| (f.path.as_str(), f.old_path.as_deref(), f.kind, f.added, f.removed, f.binary))
            .collect();
        assert_eq!(
            got,
            [
                ("a b.txt", None, ChangeKind::Modified, 1, 1, false),
                ("new.rs", None, ChangeKind::Added, 1, 0, false),
                ("moved.rs", Some("old.rs"), ChangeKind::Renamed, 0, 0, false),
                ("logo.png", None, ChangeKind::Modified, 0, 0, true),
            ]
        );
        assert!(files[0].patch.starts_with("@@ -1,2 +1,2 @@\n one\n-two\n+zwei"));
    }

    /// A repository with one commit, in the temp folder.
    fn repo(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("devbench-vcs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for args in [
            &["init", "--quiet", "-b", "main"][..],
            &["config", "user.name", "Test"],
            &["config", "user.email", "test@example.com"],
        ] {
            git(&dir, args).unwrap();
        }
        std::fs::write(dir.join("a.txt"), "one\ntwo\n").unwrap();
        std::fs::write(dir.join(".gitignore"), "target/\n").unwrap();
        git(&dir, &["add", "."]).unwrap();
        git(&dir, &["commit", "-q", "-m", "first"]).unwrap();
        dir
    }

    #[test]
    fn snapshots_leave_the_index_alone_and_show_what_a_prompt_changed() {
        let dir = repo("snap");
        std::fs::write(dir.join("a.txt"), "one\ntwo\nthree\n").unwrap();
        git(&dir, &["add", "a.txt"]).unwrap();
        std::fs::write(dir.join("before.txt"), "made before the prompt\n").unwrap();
        let index_before = git(&dir, &["diff", "--cached", "--name-only"]).unwrap();

        assert_eq!(checkpoint(&dir, 7).unwrap(), 1);
        assert_eq!(git(&dir, &["diff", "--cached", "--name-only"]).unwrap(), index_before, "the index is untouched");
        assert_eq!(git(&dir, &["status", "--porcelain", "--", "before.txt"]).unwrap(), "?? before.txt\n");

        // The agent's turn: one file changed, one new, one ignored.
        std::fs::write(dir.join("a.txt"), "one\nTWO\nthree\n").unwrap();
        std::fs::write(dir.join("agent.txt"), "new\n").unwrap();
        std::fs::create_dir_all(dir.join("target")).unwrap();
        std::fs::write(dir.join("target/out"), "built").unwrap();
        let d = diff(&dir, 7, &DiffScope::LastPrompt, None, false).unwrap();
        let paths: Vec<_> = d.files.iter().map(|f| (f.path.as_str(), f.kind, f.added, f.removed)).collect();
        assert_eq!(paths, [("a.txt", ChangeKind::Modified, 1, 1), ("agent.txt", ChangeKind::Added, 1, 0)]);

        // Uncommitted: everything since the commit, the file made before the prompt too.
        let d = diff(&dir, 7, &DiffScope::Uncommitted, None, false).unwrap();
        let paths: Vec<_> = d.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["a.txt", "agent.txt", "before.txt"]);

        let st = status(&dir).unwrap();
        let a = st.files.iter().find(|f| f.path == "a.txt").unwrap();
        assert_eq!((a.added, a.removed), (Some(2), Some(1)));
        let new = st.files.iter().find(|f| f.path == "agent.txt").unwrap();
        assert_eq!((new.kind, new.added), (ChangeKind::Untracked, Some(1)));

        assert_eq!(checkpoint(&dir, 7).unwrap(), 2);
        drop_checkpoints(&dir, 7);
        assert!(checkpoints(&dir, 7).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn commits_only_the_chosen_files() {
        let dir = repo("commit");
        std::fs::write(dir.join("a.txt"), "changed\n").unwrap();
        std::fs::write(dir.join("b.txt"), "new\n").unwrap();
        std::fs::write(dir.join("c.txt"), "stays\n").unwrap();
        commit(&dir, &["a.txt".into(), "b.txt".into()], "Change a, add b", false).unwrap();
        assert_eq!(git(&dir, &["log", "-1", "--format=%s"]).unwrap().trim(), "Change a, add b");
        assert_eq!(git(&dir, &["show", "--name-only", "--format=", "HEAD"]).unwrap().trim(), "a.txt\nb.txt");
        assert_eq!(git(&dir, &["status", "--porcelain"]).unwrap(), "?? c.txt\n");
        let d = diff(&dir, 1, &DiffScope::Commit { sha: "HEAD".into() }, None, false).unwrap();
        assert_eq!(d.files.len(), 2);
        assert!(commit(&dir, &[], "x", false).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
