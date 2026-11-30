//! Git and GitHub for DevBench's lanes. Everything runs the `git` and `gh` programs the user
//! already has, with their own identity and sign-in: no library of its own, no token here.
//!
//! - [`Repo`]: a repository and its worktrees, branches and status.
//! - [`github`]: issues and pull requests through `gh`, behind the [`github::GitHub`] trait so
//!   lanes can be tested without GitHub.
//! - [`names`]: branch names from issue titles.

pub mod github;
pub mod names;
pub mod pulls;
mod repo;

pub use repo::{Repo, Status, Worktree, github_slug, rename_branch, status};

/// A command without a console window: devbenchd has none on Windows, and every console
/// program it starts would otherwise open one.
pub fn command(program: &str) -> std::process::Command {
    #[allow(unused_mut)]
    let mut cmd = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}
