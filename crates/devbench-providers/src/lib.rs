//! The agents DevBench runs (Claude Code, Codex, OpenCode), as devbenchd sees them on its host:
//! whether each is installed and signed in, its version and updates ([`programs`]), and the tokens
//! they used and what that would cost ([`usage`]). No GPUI here: devbenchd asks and counts, the app
//! shows.

pub mod programs;
mod time;
pub mod usage;
