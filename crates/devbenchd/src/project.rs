//! A project's settings: `.devbench/project.toml` in the repository (shared by the team), the
//! user's own `repos/<name>.toml` in DevBench's config folder on top (it wins), and what can be
//! detected for whatever neither says.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};
use devbench_git::Repo;
use devbench_proto::Project;

/// The file in the repository.
pub const FILE: &str = ".devbench/project.toml";

/// The user's own settings for a repository named `name`, which no one else sees.
pub fn local_file(name: &str) -> Option<PathBuf> {
    let safe: String = name.chars().map(|c| if c.is_alphanumeric() || "-_.".contains(c) { c } else { '_' }).collect();
    devbench_core::config::config_dir().ok().map(|d| d.join("repos").join(format!("{safe}.toml")))
}

/// The settings in effect for the repository at `root`.
pub fn load(repo: &Repo, local: Option<&Path>) -> Result<Project> {
    let mut merged = toml::Table::new();
    for path in [Some(repo.root.join(FILE)), local.map(Path::to_path_buf)].into_iter().flatten() {
        if path.is_file() {
            let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
            let table: toml::Table = text.parse().map_err(|e| anyhow!("{}: {e}", path.display()))?;
            merge(&mut merged, table);
        }
    }
    let mut project: Project =
        toml::Value::Table(merged).try_into().map_err(|e| anyhow!("{FILE} (or your own settings for it): {e}"))?;
    detect(repo, &mut project);
    Ok(project)
}

/// `top` over `base`: tables merge key by key, anything else is replaced.
fn merge(base: &mut toml::Table, top: toml::Table) {
    for (k, v) in top {
        match (base.get_mut(&k), v) {
            (Some(toml::Value::Table(b)), toml::Value::Table(t)) => merge(b, t),
            (_, v) => {
                base.insert(k, v);
            }
        }
    }
}

/// Fills in what the files leave empty: the name, the base branch and the usual checks.
fn detect(repo: &Repo, p: &mut Project) {
    if p.name.is_empty() {
        p.name = repo.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    }
    if p.base.is_empty() {
        p.base = repo.default_branch().unwrap_or_else(|_| "main".into());
    }
    if p.checks.is_empty() {
        p.checks = detected_checks(&repo.root);
    }
}

fn detected_checks(root: &Path) -> Vec<String> {
    let mut checks = Vec::new();
    if root.join("Cargo.toml").is_file() {
        checks.extend([
            "cargo fmt --all --check".to_string(),
            "cargo clippy --all-targets -- -D warnings".to_string(),
            "cargo test".to_string(),
        ]);
    }
    if let Ok(text) = std::fs::read_to_string(root.join("package.json"))
        && let Ok(json) = serde_json::from_str::<serde_json::Value>(&text)
        && let Some(scripts) = json.get("scripts").and_then(|s| s.as_object())
    {
        for name in ["check", "lint", "test"] {
            if scripts.contains_key(name) {
                checks.push(format!("npm run {name}"));
            }
        }
    }
    checks
}

#[cfg(test)]
mod tests {
    use super::*;
    use devbench_proto::TicketWhen;

    struct Fixture {
        dir: PathBuf,
    }

    impl Fixture {
        fn new(name: &str) -> (Fixture, Repo) {
            let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/project-test").join(name);
            let _ = std::fs::remove_dir_all(&dir);
            let root = dir.join("my repo");
            std::fs::create_dir_all(root.join(".devbench")).unwrap();
            let git = |args: &[&str]| {
                let ok = devbench_git::command("git").current_dir(&root).args(args).status().unwrap().success();
                assert!(ok, "git {args:?}");
            };
            git(&["init", "--quiet", "-b", "trunk"]);
            (Fixture { dir }, Repo { root })
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn detects_what_the_files_leave_out() {
        let (_f, repo) = Fixture::new("detect");
        std::fs::write(repo.root.join("Cargo.toml"), "[package]\nname='x'\n").unwrap();
        std::fs::write(repo.root.join("package.json"), r#"{"scripts":{"test":"vitest","build":"vite build"}}"#)
            .unwrap();
        let p = load(&repo, None).unwrap();
        assert_eq!(p.name, "my repo");
        assert_eq!(p.base, "trunk");
        assert_eq!(
            p.checks,
            ["cargo fmt --all --check", "cargo clippy --all-targets -- -D warnings", "cargo test", "npm run test"]
        );
        assert_eq!(p.ticket.create, TicketWhen::Now);
    }

    #[test]
    fn the_users_own_file_wins_key_by_key() {
        let (f, repo) = Fixture::new("merge");
        std::fs::write(
            repo.root.join(FILE),
            "name = \"shared\"\nchecks = [\"make test\"]\n\n[ticket]\ncreate = \"push\"\nlabels = [\"agent\"]\n\n[[app]]\nname = \"web\"\nport = 3000\ndev = \"npm run dev -- --port {port}\"\n",
        )
        .unwrap();
        let local = f.dir.join("local.toml");
        std::fs::write(&local, "[ticket]\nreview = false\n").unwrap();
        let p = load(&repo, Some(&local)).unwrap();
        assert_eq!(p.name, "shared");
        assert_eq!(p.checks, ["make test"], "set in the file, so nothing is detected");
        assert_eq!((p.ticket.create, p.ticket.review), (TicketWhen::Push, false));
        assert_eq!(p.ticket.labels, ["agent"]);
        assert_eq!(p.apps[0].port, 3000);
    }

    #[test]
    fn a_misspelt_key_is_an_error_that_names_it() {
        let (_f, repo) = Fixture::new("typo");
        std::fs::write(repo.root.join(FILE), "chekcs = [\"x\"]\n").unwrap();
        let err = load(&repo, None).unwrap_err().to_string();
        assert!(err.contains("chekcs"), "{err}");
    }
}
