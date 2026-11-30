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
    /// The target's key for its lease: `local`, `vm:<machine>/<vm>` or `desktop:<machine>`.
    #[serde(default)]
    pub lease: String,
}

/// Where a project's proof role points on this machine: the user's choice, kept by devbenchd,
/// never in the repository.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProofPlace {
    /// The role, as projects name it: `windows-desktop`, `linux-desktop`, `local`.
    pub role: String,
    pub at: ProofAt,
    /// Before each proof, revert the VM to its snapshot `devbench-clean`, so every proof starts
    /// from the same state.
    #[serde(default)]
    pub reset: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProofAt {
    /// This PC's screen.
    Local,
    /// A VM's screen over VNC; ids as in DevBench's settings.
    Vm { machine: String, vm: String },
    /// A machine's own desktop over VNC.
    Desktop { machine: String },
}

impl ProofAt {
    /// The key of the target's lease: two roles on the same screen share it.
    pub fn key(&self) -> String {
        match self {
            ProofAt::Local => "local".into(),
            ProofAt::Vm { machine, vm } => format!("vm:{machine}/{vm}"),
            ProofAt::Desktop { machine } => format!("desktop:{machine}"),
        }
    }

    pub fn from_key(key: &str) -> Option<ProofAt> {
        if key == "local" {
            return Some(ProofAt::Local);
        }
        if let Some(rest) = key.strip_prefix("vm:") {
            let (machine, vm) = rest.split_once('/')?;
            return Some(ProofAt::Vm { machine: machine.into(), vm: vm.into() });
        }
        key.strip_prefix("desktop:").map(|m| ProofAt::Desktop { machine: m.into() })
    }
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
