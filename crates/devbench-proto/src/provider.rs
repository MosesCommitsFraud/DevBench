//! The agent programs on a host (Claude Code, Codex, OpenCode): whether each is installed and
//! signed in, its version, the newest release and how to update it. devbenchd asks the programs
//! themselves; DevBench never installs one or signs in to it, it only runs the update command of
//! the tool that installed it, when the user asks.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderId {
    Claude,
    Codex,
    Opencode,
}

impl ProviderId {
    pub const ALL: [ProviderId; 3] = [ProviderId::Claude, ProviderId::Codex, ProviderId::Opencode];

    pub fn as_str(self) -> &'static str {
        match self {
            ProviderId::Claude => "claude",
            ProviderId::Codex => "codex",
            ProviderId::Opencode => "opencode",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProviderInfo {
    pub id: ProviderId,
    /// "Claude Code", "Codex", "OpenCode".
    pub name: String,
    pub installed: bool,
    /// The program, as found on the PATH.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The newest release in the npm registry; none while unknown (offline, not asked yet).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest: Option<String>,
    /// `latest` is newer than `version`.
    pub update_available: bool,
    pub sign_in: SignIn,
    pub install: Install,
    /// What to run in a terminal to install it or sign in, for people to copy.
    pub setup: Vec<SetupStep>,
    /// The last update DevBench ran.
    pub update: UpdateState,
    /// Seconds since 1970 (UTC).
    pub checked_at: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignInState {
    SignedIn,
    SignedOut,
    /// Not installed, or the program did not say.
    #[default]
    Unknown,
}

/// How the program is signed in, and as whom. No secret is among it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignIn {
    pub state: SignInState,
    /// As the program names it: "Claude Max account", "ChatGPT", "OpenAI oauth".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    /// The account's e-mail address, where the program tells it. The app hides it until clicked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallKind {
    /// The program's own installer.
    Native,
    Npm,
    Pnpm,
    Bun,
    Yarn,
    Volta,
    Homebrew,
    Winget,
    Chocolatey,
    Unknown,
}

/// How the program was installed, read from where it lies.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Install {
    pub kind: InstallKind,
    /// For people: "installed with npm".
    pub label: String,
    /// The update command as a line to copy: what DevBench runs, or what to run by hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_command: Option<String>,
    /// DevBench can run the update itself (`provider.update`).
    pub can_update: bool,
    /// Something the user should know about this install.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupStep {
    /// "Install", "Sign in".
    pub label: String,
    pub command: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateStatus {
    #[default]
    Idle,
    /// Waits for another update through the same tool.
    Queued,
    Running,
    Succeeded,
    /// It ran without error but the version stayed the same.
    Unchanged,
    Failed,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateState {
    pub status: UpdateStatus,
    /// The last lines the update printed, or what went wrong.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Seconds since 1970 (UTC).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<u64>,
}

/// What the user chose for a program on this host: whether it is offered for new sessions, and
/// which of its models are favourites or hidden.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderSettings {
    pub provider: ProviderId,
    /// Off: not offered, and a new session with it is refused.
    pub enabled: bool,
    /// Model ids, in the user's order; offered first.
    #[serde(default)]
    pub favorites: Vec<String>,
    /// Model ids not offered for new sessions.
    #[serde(default)]
    pub hidden: Vec<String>,
}

impl ProviderSettings {
    /// Every program is on, with no favourites, until the user says otherwise.
    pub fn default_for(provider: ProviderId) -> ProviderSettings {
        ProviderSettings { provider, enabled: true, favorites: vec![], hidden: vec![] }
    }
}

/// A model a program offers, with the user's marks.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderModel {
    /// What the program is started with: `opus`, `gpt-6-luna`, `opencode/big-pickle`.
    pub id: String,
    /// For people.
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The effort levels it takes, lowest first; empty when the program has none.
    #[serde(default)]
    pub efforts: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_effort: Option<String>,
    /// The program's own default model.
    #[serde(default)]
    pub is_default: bool,
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub hidden: bool,
}
