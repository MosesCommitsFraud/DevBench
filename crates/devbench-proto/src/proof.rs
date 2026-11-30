//! Proofs: pictures that show a lane's change working, on the target its project names (a role
//! such as `local` or `windows-desktop`, resolved on each machine). An agent takes them with its
//! lane's tools (`proof_begin`, `proof_shot`, `proof_add`, `proof_end`); the app shows them.

use serde::{Deserialize, Serialize};

use crate::{LaneId, SessionId};

pub type ProofId = u64;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProofInfo {
    pub id: ProofId,
    pub lane: LaneId,
    /// The session that took it.
    pub session: SessionId,
    /// The project's role, e.g. `local`.
    pub target: String,
    /// Where the role pointed on this machine, for people: "this PC", a VM's name.
    pub place: String,
    /// The lane's commit when the proof began.
    pub commit: String,
    /// Seconds since 1970 (UTC).
    pub started: u64,
    pub ended: Option<u64>,
    /// Set by `proof_end`.
    pub verdict: Option<Verdict>,
    pub note: String,
    pub shots: Vec<ProofShot>,
    /// The lane has commits after this proof's.
    #[serde(default)]
    pub stale: bool,
    /// Told in the lane's issue.
    #[serde(default)]
    pub posted: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Pass,
    Fail,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProofShot {
    /// 1, 2, ... in the order taken.
    pub n: u32,
    pub label: String,
    pub time: u64,
    pub width: u32,
    pub height: u32,
}

/// A picture of a proof, as PNG in base64.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProofImage {
    pub proof: ProofId,
    pub shot: ProofShot,
    pub png_base64: String,
}

/// Who proves on a target right now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProofLease {
    /// The resolved target, e.g. `local`.
    pub target: String,
    pub lane: LaneId,
    pub session: SessionId,
    pub proof: ProofId,
    pub since: u64,
}
