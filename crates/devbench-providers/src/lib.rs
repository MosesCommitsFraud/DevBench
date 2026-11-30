//! The agents DevBench runs (Claude Code, Codex, OpenCode), as devbenchd sees them on its host:
//! whether each is installed and signed in, its version and updates ([`programs`]), the tokens
//! they used and what that would cost ([`usage`]), and how much of their plans' limits is used
//! ([`limits`]). No GPUI here: devbenchd asks and counts, the app
//! shows.

pub mod limits;
pub mod programs;
mod time;
pub mod usage;
