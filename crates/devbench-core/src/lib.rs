//! What DevBench can do, independent of who asks: the desktop app's commands and the MCP
//! server for AI agents both call into [`Core`]. Nothing here depends on a user interface.
//!
//! Nothing about a particular setup is built in: machines, addresses, users and keys come
//! from the user's configuration ([`config`]) and `~/.ssh/config` ([`sshconf`]).

pub mod activity;
pub mod agents;
pub mod config;
mod core;
pub mod daemon_install;
pub mod error;
pub mod files;
pub mod forward;
pub mod guest;
pub mod server;
pub mod shell;
pub mod ssh;
pub mod sshconf;
pub mod status;
pub mod vnc;
pub mod vncclient;
pub mod wol;

pub use crate::core::*;
