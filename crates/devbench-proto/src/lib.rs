//! The protocol between `devbenchd` and its clients (the desktop app, later the iPhone app).
//!
//! A client connects to the daemon's local socket ([`endpoint`]) and speaks WebSocket over it:
//!
//! - **Text messages** are JSON: [`ClientMessage`] from the client, [`ServerMessage`] from the
//!   daemon. The first message is always [`ClientMessage::Hello`]; the daemon answers with
//!   [`ServerMessage::Welcome`] or, when the protocol versions differ, with
//!   [`ServerMessage::Rejected`] and closes the connection.
//! - **Binary messages** carry terminal data, see [`Frame`]: a session's output, a snapshot of
//!   its screen on attach, and the client's keyboard input.
//!
//! Requests carry an `id` the client chooses; the daemon answers each with a
//! [`ServerMessage::Response`] of the same `id`. Events ([`ServerMessage::Event`]) come at any
//! time, to every connected client.
//!
//! A client that attaches to a session is a terminal: it answers the program's queries (cursor
//! position, device attributes) the way its terminal emulator does, by sending the answer as
//! input. While no client is attached, the daemon answers them itself, so a program that asks at
//! start (ConPTY does) does not wait forever.

use serde::{Deserialize, Serialize};

pub mod endpoint;
mod frame;
pub mod issue;
pub mod lane;
pub mod pr;
pub mod project;
pub mod proof;
pub mod provider;
pub mod sandbox;
pub mod usage;
pub mod vcs;

pub use frame::{Frame, FrameError};
pub use issue::{IssueComment, IssueDetail, IssueEdit, IssueInfo, IssueList, IssuePr, IssueRef, IssueStates, NewIssue};
pub use lane::{
    AppPort, Brief, CheckReport, CheckResult, CheckRun, Checks, Cleanup, CreateLane, LaneFrom, LaneId, LaneInfo,
    LanePr, LaneState, PrState, ShipReport,
};
pub use pr::{
    CheckState, HandOff, Mergeable, PrAction, PrCheck, PrComment, PrCommit, PrDetail, PrInfo, PrList, PrRef, PrReview,
    PrTask, ReviewComment, ReviewDecision,
};
pub use project::{App, Cargo, Prewarm, Project, Proof, RepoId, RepoInfo, Sandbox, Ticket, TicketWhen};
pub use proof::{ProofAt, ProofId, ProofImage, ProofInfo, ProofLease, ProofPlace, ProofShot, Verdict};
pub use provider::{
    Install, InstallKind, ProviderId, ProviderInfo, ProviderModel, ProviderSettings, SetupStep, SignIn, SignInState,
    UpdateState, UpdateStatus,
};
pub use sandbox::{Refusal, RefusalKind, SandboxInfo};
pub use usage::{
    LimitKind, LimitWindow, PricingStatus, ProviderLimits, UsageBucket, UsageCategoryCost, UsagePricing, UsageProvider,
    UsageResolution, UsageSessionTotal, UsageSource, UsageSourceStatus, UsageSummary, UsageTokens, UsageWindow,
};
pub use vcs::{ChangeKind, CommitRequest, Diff, DiffScope, FileChange, FileDiff, VcsState};

/// Bumped whenever a message changes in a way an older peer would misread.
/// 1: sessions. 2: repositories, their issues and project settings, lanes.
pub const PROTOCOL_VERSION: u32 = 2;

/// A session's number, unique for the lifetime of the daemon's database.
pub type SessionId = u64;

/// Messages a client sends as WebSocket text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    /// The first message on every connection.
    Hello {
        protocol: u32,
        /// Who is asking, e.g. "devbench-app 0.5.0" or "devbenchd hook"; shown in logs.
        client: String,
    },
    Request {
        id: u64,
        request: Request,
    },
}

/// Messages the daemon sends as WebSocket text.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    Welcome {
        protocol: u32,
        /// The daemon's version, e.g. "0.5.0".
        server: String,
    },
    /// The client's protocol version is not the daemon's; the connection closes after this.
    Rejected {
        protocol: u32,
        message: String,
    },
    Response {
        id: u64,
        outcome: Outcome,
    },
    Event {
        event: Event,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "method", content = "params")]
pub enum Request {
    /// Starts a session. Answer: [`Response::Session`].
    #[serde(rename = "session.create")]
    Create(CreateSession),
    /// All sessions the daemon knows, running or not. Answer: [`Response::Sessions`].
    #[serde(rename = "session.list")]
    List,
    /// Starts sending the session's output to this client: first one [`Frame::Snapshot`] of the
    /// screen with its scrollback, then every [`Frame::Output`]. Answer: [`Response::Session`].
    #[serde(rename = "session.attach")]
    Attach { session: SessionId },
    /// Stops sending the session's output to this client. Answer: [`Response::Done`].
    #[serde(rename = "session.detach")]
    Detach { session: SessionId },
    /// The client's terminal changed size. Answer: [`Response::Done`].
    #[serde(rename = "session.resize")]
    Resize { session: SessionId, cols: u16, rows: u16 },
    /// Ends the session's program. Answer: [`Response::Done`].
    #[serde(rename = "session.kill")]
    Kill { session: SessionId },
    /// Starts an ended agent session again where it left off (`claude --resume`).
    /// Answer: [`Response::Session`].
    #[serde(rename = "session.resume")]
    Resume { session: SessionId },
    /// Forgets an ended session. Answer: [`Response::Done`].
    #[serde(rename = "session.remove")]
    Remove { session: SessionId },
    /// Gives a session another title. Answer: [`Response::Session`].
    #[serde(rename = "session.rename")]
    Rename { session: SessionId, title: String },
    /// Sent by `devbenchd hook` from inside an agent session when the agent reports an event.
    /// Answer: [`Response::Hook`].
    #[serde(rename = "hook.report")]
    Hook { session: SessionId, hook: HookEvent },
    /// Adds a repository: a local folder in it, or `owner/name` on GitHub, which is cloned into
    /// the sandbox root when it is not on this machine yet. Answer: [`Response::Repo`].
    #[serde(rename = "repo.add")]
    RepoAdd { source: String },
    /// Answer: [`Response::Repos`].
    #[serde(rename = "repo.list")]
    RepoList,
    /// Forgets a repository; its folder stays. Answer: [`Response::Done`].
    #[serde(rename = "repo.remove")]
    RepoRemove { repo: RepoId },
    /// The repository's open issues on GitHub, newest first. Answer: [`Response::Issues`].
    #[serde(rename = "repo.issues")]
    RepoIssues { repo: RepoId },
    /// The project settings in effect. Answer: [`Response::Project`].
    #[serde(rename = "repo.project")]
    RepoProject { repo: RepoId },
    /// Makes a lane: worktree, branch, linked files, setup, ports, and the agent. Answer:
    /// [`Response::Lane`].
    #[serde(rename = "lane.create")]
    LaneCreate(CreateLane),
    /// Every lane with its worktree's state. Answer: [`Response::Lanes`].
    #[serde(rename = "lane.list")]
    LaneList,
    /// Removes a lane's worktree and branch. Refused while it holds anything that would be
    /// lost (changes, commits on no remote), unless `force`. Answer: [`Response::Done`].
    #[serde(rename = "lane.remove")]
    LaneRemove {
        lane: LaneId,
        #[serde(default)]
        force: bool,
    },
    /// Removes every lane whose pull request is merged, unless it still holds something that
    /// would be lost. Answer: [`Response::Cleanup`], one entry per merged lane.
    #[serde(rename = "lane.remove_merged")]
    LaneRemoveMerged,
    /// Asks GitHub now for the lanes' pull requests (devbenchd also does so every minute).
    /// Answer: [`Response::Lanes`].
    #[serde(rename = "lane.refresh")]
    LaneRefresh,
    /// Gives a lane without an issue an existing one: its title, its number in front of the
    /// branch (while the branch is not on the remote), and no more ticket to write. Answer:
    /// [`Response::Lane`].
    #[serde(rename = "lane.attach")]
    LaneAttach { lane: LaneId, issue: u64 },
    /// Runs the project's checks in the lane's worktree, one line after the other until one
    /// fails. Answer: [`Response::Checks`].
    #[serde(rename = "lane.check")]
    LaneCheck { lane: LaneId },
    /// Ships the lane: everything committed, a ticket, the checks passing; then devbenchd pushes
    /// the branch and opens a draft pull request that closes the issue (or only pushes, when it
    /// has one). Refused with the reason when something is missing. Answer: [`Response::Ship`].
    #[serde(rename = "lane.ship")]
    LaneShip { lane: LaneId },
    /// The session's git folder now (computed afresh). Answer: [`Response::Vcs`], `None` when
    /// the session is not in a git folder.
    #[serde(rename = "vcs.state")]
    VcsState { session: SessionId },
    /// A diff of the session's git folder. Answer: [`Response::Diff`].
    #[serde(rename = "vcs.diff")]
    VcsDiff {
        session: SessionId,
        scope: DiffScope,
        #[serde(default)]
        ignore_whitespace: bool,
    },
    /// Commits the named files (and optionally pushes) for a session outside a lane; in a lane
    /// the agent commits and ship pushes. Answer: [`Response::Vcs`].
    #[serde(rename = "vcs.commit")]
    VcsCommit(CommitRequest),
    /// Open pull requests of one repository or of all with a GitHub remote. Kept between
    /// devbenchd's own fetches; `refresh` asks GitHub now. Answer: [`Response::Prs`].
    #[serde(rename = "pr.list")]
    PrList {
        #[serde(default)]
        repo: Option<RepoId>,
        #[serde(default)]
        refresh: bool,
    },
    /// A pull request with conversation, checks, commits and changed files. Answer:
    /// [`Response::Pr`].
    #[serde(rename = "pr.view")]
    PrView { pr: PrRef },
    /// Ready, draft, squash-merge, update branch or close: the user's actions. Answer:
    /// [`Response::Pr`]; every client gets `pr.updated` (or `pr.closed`).
    #[serde(rename = "pr.action")]
    PrAction { pr: PrRef, action: PrAction },
    /// A comment on the pull request, or an answer to a comment on a line (`reply_to`).
    /// Answer: [`Response::Pr`].
    #[serde(rename = "pr.comment")]
    PrComment {
        pr: PrRef,
        body: String,
        #[serde(default)]
        reply_to: Option<u64>,
    },
    /// Hands work on a pull request to an agent (see [`PrTask`]). Answer: [`Response::HandOff`].
    #[serde(rename = "pr.hand")]
    PrHand {
        pr: PrRef,
        task: PrTask,
        /// How to start an agent if the lane has none; `claude_sandbox` when missing.
        #[serde(default)]
        runner: Option<Runner>,
    },
    /// Watches a pull request for a Claude session (`on`), or stops: devbenchd wakes the session
    /// with a prepared task when checks fail, the pull request conflicts with its base, or others
    /// comment. Without `pr`, the session's lane's pull request. Answer: [`Response::Message`].
    #[serde(rename = "pr.watch")]
    PrWatch {
        session: SessionId,
        on: bool,
        #[serde(default)]
        pr: Option<PrRef>,
    },
    /// Issues of one repository, or of all with a GitHub remote. Kept for 60 s; `refresh` asks
    /// GitHub now. Answer: [`Response::IssueList`].
    #[serde(rename = "issue.list")]
    IssueList {
        #[serde(default)]
        repo: Option<RepoId>,
        #[serde(default)]
        state: IssueStates,
        #[serde(default)]
        refresh: bool,
    },
    /// An issue with its comments and pull requests. Kept for 30 s. Answer:
    /// [`Response::Issue`].
    #[serde(rename = "issue.view")]
    IssueView {
        issue: IssueRef,
        #[serde(default)]
        refresh: bool,
    },
    /// Answer: [`Response::Issue`]; every client gets `issue.updated`.
    #[serde(rename = "issue.create")]
    IssueCreate(NewIssue),
    /// Answer: [`Response::Issue`].
    #[serde(rename = "issue.comment")]
    IssueComment { issue: IssueRef, body: String },
    /// Closes (as completed) or reopens. Answer: [`Response::Issue`].
    #[serde(rename = "issue.set_open")]
    IssueSetOpen { issue: IssueRef, open: bool },
    /// Changes labels and assignees. Answer: [`Response::Issue`].
    #[serde(rename = "issue.edit")]
    IssueEdit { issue: IssueRef, edit: IssueEdit },
    /// Says a session works on an issue (`None`: on none any more). Lanes have theirs already.
    /// Answer: [`Response::Done`]; every client gets `issue.updated`.
    #[serde(rename = "session.issue")]
    SessionIssue { session: SessionId, issue: Option<IssueRef> },
    /// The lane a session works in. Answer: [`Response::Lane`].
    #[serde(rename = "lane.of_session")]
    LaneOfSession { session: SessionId },
    /// Sent by the agent (through `devbenchd mcp`): the ticket for its lane. What happens next
    /// follows the project's ticket rule. Answer: [`Response::Message`] for the agent.
    #[serde(rename = "lane.ticket")]
    LaneTicket { session: SessionId, brief: Brief },
    /// The user's answer to a brief waiting for review: accepted (perhaps edited) or dropped.
    /// Answer: [`Response::Lane`].
    #[serde(rename = "lane.review")]
    LaneReview {
        lane: LaneId,
        approve: bool,
        #[serde(default)]
        brief: Option<Brief>,
    },
    /// What an isolated session may read, write and reach, and what it was refused. Answer:
    /// [`Response::Sandbox`]; an error for a session without the isolated runner.
    #[serde(rename = "session.sandbox")]
    SessionSandbox { session: SessionId },
    /// A lane's agent begins a proof on its project's target: waits while another lane proves
    /// there (up to the project's `[proof] wait`), then holds the target. Answer: [`Response::Proof`].
    #[serde(rename = "proof.begin")]
    ProofBegin { session: SessionId },
    /// A screenshot of the proof's target, kept in the proof. Answer: [`Response::ProofImage`],
    /// scaled down for the agent to look at.
    #[serde(rename = "proof.shot")]
    ProofShot { session: SessionId, label: String },
    /// A picture the agent made itself (a PNG in the lane's folder). Answer: [`Response::ProofImage`].
    #[serde(rename = "proof.add")]
    ProofAdd { session: SessionId, path: String, label: String },
    /// Ends the proof with its verdict and frees the target. Answer: [`Response::Proof`].
    #[serde(rename = "proof.end")]
    ProofEnd { session: SessionId, verdict: Verdict, note: String },
    /// Proofs, newest first; of one lane or of all. Answer: [`Response::Proofs`].
    #[serde(rename = "proof.list")]
    ProofList {
        #[serde(default)]
        lane: Option<LaneId>,
    },
    /// A proof's picture as taken. Answer: [`Response::ProofImage`].
    #[serde(rename = "proof.image")]
    ProofImage { proof: ProofId, n: u32 },
    /// Who proves where right now. Answer: [`Response::ProofLeases`].
    #[serde(rename = "proof.leases")]
    ProofLeases,
    /// The user frees a target another lane holds, to prove there now. Answer: [`Response::Done`].
    #[serde(rename = "proof.release")]
    ProofRelease { target: String },
    /// Where each proof role points on this machine. Answer: [`Response::ProofPlaces`].
    #[serde(rename = "proof.places")]
    ProofPlaces,
    /// Points a proof role at this PC, a VM or a machine's desktop (replacing what it pointed
    /// at). Answer: [`Response::ProofPlaces`].
    #[serde(rename = "proof.place.set")]
    ProofPlaceSet { place: ProofPlace },
    /// Forgets where a role points. Answer: [`Response::ProofPlaces`].
    #[serde(rename = "proof.place.remove")]
    ProofPlaceRemove { role: String },
    /// Takes the VM's snapshot `devbench-clean` (replacing an older one), which proofs with
    /// `reset` return to. Answer: [`Response::Message`].
    #[serde(rename = "proof.snapshot")]
    ProofSnapshot { machine: String, vm: String },
    /// The tokens Claude Code and Codex used on this host in a window, priced. Reads the agents'
    /// transcripts; a second read of unchanged files is quick. Answer: [`Response::Usage`].
    #[serde(rename = "usage.summary")]
    UsageSummary { window: UsageWindow },
    /// The agent programs on this host: installed, signed in, version, newest release. Asks each
    /// program (a few seconds); the newest release is remembered for an hour unless `fresh`.
    /// Answer: [`Response::Providers`].
    #[serde(rename = "providers.list")]
    Providers {
        #[serde(default)]
        fresh: bool,
    },
    /// Runs the update command of the tool that installed a program, or of every program with a
    /// newer release (`None`). Running sessions keep their version; the next session gets the new
    /// one. Answers at once with the programs' states ([`Response::Providers`]); the output comes
    /// as [`Event::ProviderLog`], the end as [`Event::ProviderUpdated`].
    #[serde(rename = "provider.update")]
    ProviderUpdate {
        #[serde(default)]
        provider: Option<ProviderId>,
    },
    /// How much of Claude Code's and Codex's plan limits is used, as each reports it. Answer:
    /// [`Response::Limits`].
    #[serde(rename = "usage.limits")]
    UsageLimits,
    /// What Claude Code told a session's status line about the plan's limits (its `rate_limits`);
    /// `devbenchd statusline` sends it. Answer: [`Response::Done`].
    #[serde(rename = "session.limits")]
    SessionLimits { session: SessionId, rate_limits: serde_json::Value },
    /// What the user chose for each program (on or off, favourite and hidden models). Answer:
    /// [`Response::ProviderSettings`].
    #[serde(rename = "provider.settings")]
    ProviderSettings,
    /// Replaces one program's settings. Answer: [`Response::ProviderSettings`].
    #[serde(rename = "provider.settings.set")]
    ProviderSettingsSet { settings: ProviderSettings },
    /// The models a program offers, marked with the user's favourites and hidden ones; asked of
    /// the program (remembered 10 minutes unless `fresh`). Answer: [`Response::Models`].
    #[serde(rename = "provider.models")]
    ProviderModels {
        provider: ProviderId,
        #[serde(default)]
        fresh: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
// A message built once and sent: the size of its largest answer does not matter.
#[allow(clippy::large_enum_variant)]
pub enum Outcome {
    Ok(Response),
    Err(ErrorInfo),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum Response {
    Done,
    Session(SessionInfo),
    Sessions(Vec<SessionInfo>),
    /// What the hook should tell the agent; `None` lets it go on.
    Hook(Option<HookVerdict>),
    Repo(RepoInfo),
    Repos(Vec<RepoInfo>),
    Issues(Vec<IssueInfo>),
    Project(Box<Project>),
    Lane(LaneInfo),
    Lanes(Vec<LaneState>),
    Cleanup(Vec<Cleanup>),
    Checks(CheckReport),
    Ship(Box<ShipReport>),
    Vcs(Option<Box<VcsState>>),
    Diff(Diff),
    Prs(PrList),
    Pr(Box<PrDetail>),
    HandOff(Box<HandOff>),
    Sandbox(Box<SandboxInfo>),
    Proof(Box<ProofInfo>),
    Proofs(Vec<ProofInfo>),
    ProofImage(Box<ProofImage>),
    ProofLeases(Vec<ProofLease>),
    ProofPlaces(Vec<ProofPlace>),
    Usage(Box<UsageSummary>),
    Providers(Vec<ProviderInfo>),
    Limits(Vec<ProviderLimits>),
    ProviderSettings(Vec<ProviderSettings>),
    Models(Vec<ProviderModel>),
    IssueList(IssueList),
    Issue(Box<IssueDetail>),
    /// A sentence for the agent.
    Message(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErrorInfo {
    /// A sentence for the user.
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", content = "params")]
pub enum Event {
    #[serde(rename = "session.created")]
    Created(SessionInfo),
    /// Anything about a session changed: status, title, size.
    #[serde(rename = "session.updated")]
    Updated(SessionInfo),
    #[serde(rename = "session.removed")]
    Removed { session: SessionId },
    #[serde(rename = "repo.added")]
    RepoAdded(RepoInfo),
    #[serde(rename = "repo.removed")]
    RepoRemoved { repo: RepoId },
    #[serde(rename = "lane.created")]
    LaneCreated(LaneInfo),
    #[serde(rename = "lane.updated")]
    LaneUpdated(LaneInfo),
    #[serde(rename = "lane.removed")]
    LaneRemoved { lane: LaneId },
    /// An issue changed through devbenchd, or who works on it.
    #[serde(rename = "issue.updated")]
    IssueUpdated(IssueInfo),
    /// A session's git folder changed: branch, files, commits, pull request.
    #[serde(rename = "vcs.updated")]
    VcsUpdated(Box<VcsState>),
    /// An open pull request changed: checks, review, mergeability, draft, title.
    #[serde(rename = "pr.updated")]
    PrUpdated(Box<PrInfo>),
    /// A pull request is no longer open (merged or closed).
    #[serde(rename = "pr.closed")]
    PrClosed { pr: PrRef },
    /// devbenchd woke a session watching a pull request, with the reason.
    #[serde(rename = "pr.woke")]
    PrWoke { session: SessionId, pr: PrRef, reason: String },
    /// An isolated session's sandbox refused something (see [`Request::SessionSandbox`]).
    #[serde(rename = "session.refused")]
    Refused { session: SessionId, refusal: Refusal },
    /// A proof began, got a picture or ended.
    #[serde(rename = "proof.updated")]
    ProofUpdated(Box<ProofInfo>),
    /// A line an update printed (see [`Request::ProviderUpdate`]).
    #[serde(rename = "provider.log")]
    ProviderLog { provider: ProviderId, line: String },
    /// An update was queued, began or ended; the program as it is now.
    #[serde(rename = "provider.updated")]
    ProviderUpdated(Box<ProviderInfo>),
    /// A session reported Claude's limits anew.
    #[serde(rename = "usage.limits")]
    LimitsUpdated(Box<ProviderLimits>),
}

/// What to start.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CreateSession {
    /// The folder the program starts in.
    pub cwd: String,
    pub kind: NewSessionKind,
    pub runner: Runner,
    /// Shown in the list; the daemon picks one when it is missing.
    pub title: Option<String>,
    pub cols: u16,
    pub rows: u16,
    /// The user confirmed running an agent without a sandbox ([`Runner::Direct`]).
    #[serde(default)]
    pub confirmed_direct: bool,
}

impl CreateSession {
    /// The rules every daemon applies before starting anything.
    pub fn validate(&self) -> Result<(), String> {
        if self.cwd.trim().is_empty() {
            return Err("A session needs a folder to start in.".into());
        }
        if self.cols == 0 || self.rows == 0 {
            return Err("A terminal needs at least one column and one row.".into());
        }
        match (&self.kind, self.runner) {
            (NewSessionKind::Shell { .. }, Runner::ClaudeSandbox) => {
                Err("The Claude sandbox is only for Claude sessions.".into())
            }
            (NewSessionKind::Agent { provider, .. }, Runner::ClaudeSandbox) if *provider != ProviderId::Claude => Err(
                "The Claude sandbox works through Claude Code's hooks. Start Codex or OpenCode isolated, or without a sandbox once you confirm it."
                    .into(),
            ),
            (NewSessionKind::Claude { .. } | NewSessionKind::Agent { .. }, Runner::Direct) if !self.confirmed_direct => {
                Err("An agent without a sandbox can change anything your user can. Confirm it to start the session."
                    .into())
            }
            _ => Ok(()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NewSessionKind {
    /// A shell or another program. `argv` empty: the user's default shell.
    Shell {
        #[serde(default)]
        argv: Vec<String>,
    },
    /// Claude Code, optionally with a first prompt.
    Claude {
        #[serde(default)]
        prompt: Option<String>,
    },
    /// An agent program with the model and effort the user chose (both optional: the program's
    /// own default). Claude Code runs as a Claude session (hooks, status, resume); Codex and
    /// OpenCode run as programs in the terminal. A program the user turned off, or a model they
    /// hid, is refused.
    Agent {
        provider: ProviderId,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        effort: Option<String>,
        #[serde(default)]
        prompt: Option<String>,
    },
}

/// How the daemon starts a session's program. Agents get a sandbox unless the user confirms
/// otherwise; see docs/plan-agent-workspace.md, principle 4.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Runner {
    /// The program runs as the user, with nothing in between.
    Direct,
    /// Claude Code with its own sandbox switched on, permission rules that keep it in its folder
    /// and a hook that refuses paths outside it. Guards against accidents; not a hard boundary.
    ClaudeSandbox,
    /// The whole program in a sandbox of the operating system (`srt`): it reads and writes only
    /// its folder, its caches and the agent's own state, reaches only allowed addresses, and
    /// talks to devbenchd only about its own session. Linux only; see docs/sandbox.md.
    Isolated,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub id: SessionId,
    pub title: String,
    pub cwd: String,
    pub kind: SessionKind,
    pub runner: Runner,
    pub status: Status,
    pub cols: u16,
    pub rows: u16,
    /// Seconds since 1970 (UTC).
    pub created: u64,
    /// The lane this session works in, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lane: Option<LaneId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SessionKind {
    Shell {
        argv: Vec<String>,
    },
    Claude {
        /// Claude Code's own session id, for `claude --resume`.
        claude_session: String,
    },
}

/// Where a session stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Status {
    /// The program is being started.
    Starting,
    /// A shell or program is running (no agent status to report).
    Running,
    /// The agent is working on a prompt.
    Working,
    /// The agent needs the user: a permission question or waiting for input.
    Waiting,
    /// The agent finished its turn.
    Done,
    /// The program ended.
    Exited { code: Option<i32> },
    /// The program ended with the daemon or the computer, and the agent can continue where it
    /// left off ([`Request::Resume`]).
    Resumable,
}

impl Status {
    pub fn is_live(self) -> bool {
        !matches!(self, Status::Exited { .. } | Status::Resumable)
    }

    /// The status after the agent reported `hook`. Ended sessions stay ended.
    pub fn after_hook(self, hook: &HookEvent) -> Status {
        if !self.is_live() {
            return self;
        }
        match hook {
            HookEvent::SessionStart => Status::Done,
            HookEvent::UserPromptSubmit | HookEvent::PreToolUse { .. } | HookEvent::PostToolUse => Status::Working,
            HookEvent::Notification { .. } => Status::Waiting,
            HookEvent::Stop => Status::Done,
            HookEvent::SessionEnd => self,
        }
    }
}

/// What an agent reported through its hooks. The daemon turns these into [`Status`] and, for
/// `PreToolUse`, decides whether the tool may run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "hook", rename_all = "snake_case")]
pub enum HookEvent {
    SessionStart,
    UserPromptSubmit,
    /// The agent is about to use a tool. `input` is the tool's input as the agent sent it;
    /// `cwd` the folder the agent is in, which relative paths in the input start from.
    PreToolUse {
        tool: String,
        #[serde(default)]
        input: serde_json::Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
    },
    PostToolUse,
    /// The agent needs the user (a permission question, or idle and waiting for input).
    Notification {
        #[serde(default)]
        message: String,
    },
    /// The agent finished its turn.
    Stop,
    SessionEnd,
}

/// The daemon's answer to a `PreToolUse` hook.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum HookVerdict {
    /// The tool must not run; `reason` is shown to the agent.
    Deny { reason: String },
}

/// The longest title a session may have, in characters.
pub const MAX_TITLE: usize = 120;

/// A title as the user typed it, trimmed, or why it cannot be one.
pub fn clean_title(title: &str) -> Result<String, String> {
    let title = title.trim();
    if title.is_empty() {
        return Err("A session needs a title.".into());
    }
    if title.chars().any(char::is_control) {
        return Err("A title cannot hold line breaks or control characters.".into());
    }
    if title.chars().count() > MAX_TITLE {
        return Err(format!("A title can have at most {MAX_TITLE} characters."));
    }
    Ok(title.to_string())
}

/// The daemon's answer to [`ClientMessage::Hello`].
pub fn welcome(client_protocol: u32, server_version: &str) -> ServerMessage {
    if client_protocol == PROTOCOL_VERSION {
        ServerMessage::Welcome { protocol: PROTOCOL_VERSION, server: server_version.to_string() }
    } else {
        let newer = if client_protocol > PROTOCOL_VERSION { "the app" } else { "devbenchd" };
        ServerMessage::Rejected {
            protocol: PROTOCOL_VERSION,
            message: format!(
                "The app speaks protocol {client_protocol}, devbenchd {server_version} speaks protocol {PROTOCOL_VERSION}. \
                 {newer} is newer: update the other one, or restart devbenchd after an update."
            ),
        }
    }
}

#[cfg(test)]
mod tests;
