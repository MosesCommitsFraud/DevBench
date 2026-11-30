//! Merging is the user's job. In every Claude session the pre-tool-use hook refuses a shell
//! command that would merge a pull request (`gh pr merge`), mark one ready for review
//! (`gh pr ready`), or push to the base branch, directly or by pushing everything.

use std::path::Path;

use crate::tickets::commands;

/// Why the command may not run, if it may not. `current` is the branch checked out where it runs,
/// `base` the branch pull requests go to (`None`: unknown, pushes are not checked).
pub fn refuse(command: &str, current: Option<&str>, base: Option<&str>) -> Option<String> {
    for words in commands(command) {
        let Some(first) = words.first() else { continue };
        let program = first.rsplit(['/', '\\']).next().unwrap_or(first).trim_end_matches(".exe");
        let rest = &words[1..];
        if program == "gh" && rest.first().map(String::as_str) == Some("pr") {
            match rest.get(1).map(String::as_str) {
                Some("merge") => {
                    return Some(
                        "Merging a pull request is the user's job: say it is ready, and leave it to them.".into(),
                    );
                }
                Some("ready") => {
                    return Some(
                        "Marking a pull request ready for review is the user's job; it stays a draft until they do."
                            .into(),
                    );
                }
                _ => {}
            }
        }
        if program == "git"
            && let Some(at) = rest.iter().take(4).position(|w| w == "push")
            && let Some(base) = base
            && let Some(reason) = push_to(&rest[at + 1..], current, base)
        {
            return Some(reason);
        }
    }
    None
}

/// Whether `git push <args>` reaches `base`.
fn push_to(args: &[String], current: Option<&str>, base: &str) -> Option<String> {
    let refused =
        || Some(format!("Pushing to {base} is the user's job: push your own branch and open a pull request."));
    if args.iter().any(|a| a == "--all" || a == "--mirror") {
        return refused();
    }
    let positional: Vec<&str> = args.iter().map(String::as_str).filter(|a| !a.starts_with('-')).collect();
    let refspecs = positional.get(1..).unwrap_or(&[]);
    let targets: Vec<&str> = if refspecs.is_empty() {
        current.into_iter().collect()
    } else {
        refspecs
            .iter()
            .map(|r| {
                let r = r.trim_start_matches('+');
                let dst = r.rsplit_once(':').map(|(_, d)| d).unwrap_or(r);
                if dst == "HEAD" || dst.is_empty() { current.unwrap_or("") } else { dst }
            })
            .collect()
    };
    targets.iter().any(|t| t.strip_prefix("refs/heads/").unwrap_or(t) == base).then(refused).flatten()
}

/// The branch checked out in `dir`, and the repository's default branch on its remote (where
/// pull requests go when nothing else says so).
pub fn branches(dir: &Path) -> (Option<String>, Option<String>) {
    let git = |args: &[&str]| {
        devbench_git::command("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
    };
    let current = git(&["branch", "--show-current"]);
    let base = git(&["symbolic-ref", "--quiet", "--short", "refs/remotes/origin/HEAD"])
        .and_then(|r| r.strip_prefix("origin/").map(str::to_string))
        .or_else(|| {
            ["main", "master"]
                .into_iter()
                .find(|b| git(&["rev-parse", "--verify", "--quiet", &format!("refs/remotes/origin/{b}")]).is_some())
                .map(str::to_string)
        });
    (current, base)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no(c: &str) -> bool {
        refuse(c, Some("12-fix"), Some("main")).is_some()
    }

    #[test]
    fn merging_and_ready_are_refused() {
        assert!(no("gh pr merge 12 --squash"));
        assert!(no("cargo test && gh pr ready"));
        assert!(!no("gh pr view 12"));
        assert!(!no("gh pr create --draft --fill"));
    }

    #[test]
    fn pushes_to_the_base_are_refused() {
        assert!(!no("git push -u origin HEAD"));
        assert!(!no("git push origin 12-fix"));
        assert!(no("git push origin main"));
        assert!(no("git push origin HEAD:main"));
        assert!(no("git push --force origin +HEAD:refs/heads/main"));
        assert!(no("git push --all"));
        assert!(no("git -C sub push origin main"));
        assert!(!no("echo git push origin main"));
        // On the base branch itself, a plain push goes there.
        assert!(refuse("git push", Some("main"), Some("main")).is_some());
        assert!(refuse("git push", Some("main"), None).is_none(), "unknown base: not checked");
    }
}
