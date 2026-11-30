//! What an isolated session's sandbox lets it do ([`crate::Runner::Isolated`]), and what it
//! refused: for the app, which shows the limits at each session and the refusals in it.

use serde::{Deserialize, Serialize};

use crate::SessionId;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SandboxInfo {
    pub session: SessionId,
    /// Not readable, except what `read` and `write` name inside them.
    pub hidden: Vec<String>,
    pub read: Vec<String>,
    pub write: Vec<String>,
    /// Not writable even inside `write`.
    pub locked: Vec<String>,
    /// The addresses it may reach; `*.example.com` stands for every name under it.
    pub network: Vec<String>,
    /// The latest refusals, oldest first.
    pub refused: Vec<Refusal>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Refusal {
    /// Seconds since 1970 (UTC).
    pub time: u64,
    pub kind: RefusalKind,
    /// What was refused: `example.com:443` for an address.
    pub what: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefusalKind {
    /// An address not on the session's list.
    Network,
}
