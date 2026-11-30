//! The daemon's state: the sessions it knows, the ones running, and the events every client
//! hears about them.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use devbench_proto::{
    CreateSession, Event, HookEvent, HookVerdict, LaneId, NewSessionKind, Runner, SessionId, SessionInfo, SessionKind,
    Status,
};
use tokio::sync::broadcast;

use crate::claude::{self, Start};
use crate::guard::Guard;
use crate::session::{Live, Spawn};
use crate::store::{Store, ended_status};

pub struct Daemon {
    pub(crate) store: Store,
    /// Where each session's own files go (Claude's settings): `<data>/sessions/<id>/`.
    pub(crate) data: PathBuf,
    live: Mutex<HashMap<SessionId, Arc<Live>>>,
    /// The current info of every known session; the store holds the same.
    infos: Mutex<HashMap<SessionId, SessionInfo>>,
    pub(crate) events: broadcast::Sender<Event>,
    pub scrollback: usize,
    /// Issues and pull requests; `gh` for real, an in-memory fake in tests.
    pub(crate) github: Arc<dyn devbench_git::github::GitHub>,
    /// Where repositories cloned for DevBench and the worktrees of lanes go.
    pub(crate) sandbox_root: PathBuf,
    /// Issues fetched from GitHub, for a while.
    pub(crate) issues: crate::issues::IssueCache,
    /// Each session's git state, and watchers for file changes.
    pub(crate) vcs: crate::changes::VcsTracker,
    /// The open pull requests of every repository, as last fetched.
    pub(crate) pulls: crate::pulls::PrCache,
    /// Prepared tasks waiting for their session to take input.
    pub(crate) prefills: crate::handoff::Prefills,
    /// Isolated sessions' sandboxes: their limits, door, network proxy and refusals.
    pub(crate) isolations: Mutex<HashMap<SessionId, crate::sandbox::Isolation>>,
    /// Who proves on which target (proofs.rs).
    pub(crate) proofs: crate::proofs::Proofs,
    /// The agents' token usage on this host, read from their transcripts; keeps what each file
    /// gave, so the next read only reads what was added.
    pub(crate) usage: devbench_providers::usage::UsageService,
    /// The agent programs on this host, and the updates devbenchd runs for them.
    pub(crate) programs: Arc<devbench_providers::programs::Programs>,
    /// Claude's plan limits as a session last reported them (usage.rs).
    pub(crate) claude_limits: Mutex<Option<(u64, Vec<devbench_proto::LimitWindow>)>>,
    /// Codex's, as it last said them, kept a minute.
    pub(crate) codex_limits: Mutex<Option<(std::time::Instant, devbench_proto::ProviderLimits)>>,
    /// The programs' model lists, as last asked (agents.rs).
    pub(crate) models: crate::agents::ModelCache,
}

/// Tells clients what an update prints and when a program's state changes.
struct ProgramEvents(broadcast::Sender<Event>);

impl devbench_providers::programs::Updates for ProgramEvents {
    fn line(&self, provider: devbench_proto::ProviderId, line: &str) {
        let _ = self.0.send(Event::ProviderLog { provider, line: line.to_string() });
    }

    fn changed(&self, info: devbench_proto::ProviderInfo) {
        let _ = self.0.send(Event::ProviderUpdated(Box::new(info)));
    }
}

/// What a daemon is opened with besides its store.
pub struct Options {
    pub data: PathBuf,
    pub scrollback: usize,
    pub github: Arc<dyn devbench_git::github::GitHub>,
    pub sandbox_root: PathBuf,
}

impl Daemon {
    pub fn open(store: Store, options: Options) -> Result<Arc<Daemon>> {
        store.mark_ended()?;
        let infos = store.all()?.into_iter().map(|i| (i.id, i)).collect();
        let (events, _) = broadcast::channel(256);
        // The agents' home folder; tests name another, so they never read the user's sessions.
        let agent_home =
            std::env::var_os("DEVBENCHD_AGENT_HOME").map(PathBuf::from).or_else(dirs::home_dir).unwrap_or_default();
        let usage = devbench_providers::usage::UsageService::new(options.data.join("usage-rates.json"), agent_home);
        // Tests name the folders programs are looked for in, and look up no newest release.
        let programs = devbench_providers::programs::Programs::new(
            devbench_providers::programs::Search::new(std::env::var_os("DEVBENCHD_PROVIDERS_PATH")),
            std::env::var_os("DEVBENCHD_OFFLINE").is_some(),
        );
        let claude_limits = crate::usage::load_claude_limits(&options.data);
        Ok(Arc::new(Daemon {
            store,
            data: options.data,
            live: Mutex::default(),
            infos: Mutex::new(infos),
            events,
            scrollback: options.scrollback,
            github: options.github,
            sandbox_root: options.sandbox_root,
            issues: Default::default(),
            vcs: Default::default(),
            pulls: Default::default(),
            prefills: Default::default(),
            isolations: Default::default(),
            proofs: Default::default(),
            usage,
            programs: Arc::new(programs),
            claude_limits: Mutex::new(claude_limits),
            codex_limits: Mutex::default(),
            models: Mutex::default(),
        }))
    }

    /// Updates one agent program, or every one with a newer release.
    pub(crate) fn update_programs(
        &self,
        which: Option<devbench_proto::ProviderId>,
    ) -> Result<Vec<devbench_proto::ProviderInfo>> {
        self.programs.update(which, Arc::new(ProgramEvents(self.events.clone())))
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    pub fn list(&self) -> Vec<SessionInfo> {
        let mut all: Vec<_> = self.infos.lock().unwrap().values().cloned().collect();
        all.sort_by_key(|i| i.id);
        all
    }

    pub fn info(&self, id: SessionId) -> Result<SessionInfo> {
        self.infos.lock().unwrap().get(&id).cloned().ok_or_else(|| anyhow!("There is no session {id}."))
    }

    pub fn live(&self, id: SessionId) -> Result<Arc<Live>> {
        if let Some(l) = self.live.lock().unwrap().get(&id) {
            return Ok(l.clone());
        }
        let info = self.info(id)?;
        bail!("Session {id} ({}) is not running.", info.title)
    }

    pub fn create(self: &Arc<Self>, req: CreateSession) -> Result<SessionInfo> {
        self.create_in(req, None)
    }

    /// A session, in a lane when `lane` names one and the instructions Claude gets there.
    pub fn create_in(self: &Arc<Self>, req: CreateSession, lane: Option<(LaneId, &str)>) -> Result<SessionInfo> {
        req.validate().map_err(|e| anyhow!(e))?;
        if !Path::new(&req.cwd).is_dir() {
            bail!("The folder {} does not exist.", req.cwd);
        }
        if req.runner == Runner::Isolated {
            crate::sandbox::srt_program()?;
        }
        let id = self.store.new_id()?;
        let (kind, argv) = match &req.kind {
            NewSessionKind::Shell { argv } => {
                let argv = if argv.is_empty() { default_shell() } else { argv.clone() };
                (SessionKind::Shell { argv: argv.clone() }, argv)
            }
            NewSessionKind::Claude { prompt } => {
                let claude_session = claude::new_session_id();
                let start = Start::New { prompt: prompt.as_deref() };
                let argv = self.claude_argv(id, req.runner, &claude_session, start, lane.map(|(_, s)| s))?;
                (SessionKind::Claude { claude_session }, argv)
            }
            NewSessionKind::Agent { provider, model, effort, prompt } => {
                let choice = self.check_choice(*provider, model, effort)?;
                if *provider == devbench_proto::ProviderId::Claude {
                    // kept with the session, so resuming starts the same model
                    choice.save(&self.session_dir(id))?;
                    let claude_session = claude::new_session_id();
                    let start = Start::New { prompt: prompt.as_deref() };
                    let argv = self.claude_argv(id, req.runner, &claude_session, start, lane.map(|(_, s)| s))?;
                    (SessionKind::Claude { claude_session }, argv)
                } else {
                    let argv = self.program_argv(*provider, &choice, prompt.as_deref())?;
                    (SessionKind::Shell { argv: argv.clone() }, argv)
                }
            }
        };
        let title = req.title.clone().filter(|t| !t.trim().is_empty()).unwrap_or_else(|| default_title(&kind, &argv));
        let info = SessionInfo {
            id,
            title,
            cwd: req.cwd.clone(),
            kind,
            runner: req.runner,
            status: Status::Starting,
            cols: req.cols,
            rows: req.rows,
            created: now(),
            lane: lane.map(|(l, _)| l),
        };
        self.store.save(&info)?;
        self.infos.lock().unwrap().insert(id, info.clone());
        let _ = self.events.send(Event::Created(info.clone()));
        self.launch(&info, argv)
    }

    /// Starts an ended Claude session again where it left off.
    pub fn resume(self: &Arc<Self>, id: SessionId) -> Result<SessionInfo> {
        let info = self.info(id)?;
        let SessionKind::Claude { claude_session } = &info.kind else {
            bail!("Only Claude sessions can continue where they left off; start a new one instead.");
        };
        if self.live.lock().unwrap().contains_key(&id) {
            bail!("Session {id} is running already.");
        }
        let argv = self.claude_argv(id, info.runner, claude_session, Start::Resume, None)?;
        let info = self.update(id, |i| i.status = Status::Starting)?;
        self.launch(&info, argv)
    }

    /// Claude's command line. `system` (a lane's instructions) is kept with the session, so a
    /// resumed session gets it again.
    fn claude_argv(
        &self,
        id: SessionId,
        runner: Runner,
        claude_session: &str,
        start: Start,
        system: Option<&str>,
    ) -> Result<Vec<String>> {
        let program = claude::program()?;
        let dir = self.session_dir(id);
        std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        let settings_path = dir.join("settings.json");
        let me = std::env::current_exe().context("finding devbenchd's own program")?;
        let mut settings = claude::settings(runner, &me);
        let system_path = dir.join("system.md");
        if let Some(text) = system {
            std::fs::write(&system_path, text)?;
        }
        let system = std::fs::read_to_string(&system_path).ok();
        // A session in a lane (it has the lane's instructions) gets the lane's tools.
        let mcp = match &system {
            Some(_) => {
                let path = dir.join("mcp.json");
                std::fs::write(&path, serde_json::to_vec_pretty(&claude::lane_mcp(&me))?)?;
                claude::allow_lane_tools(&mut settings);
                Some(path)
            }
            None => None,
        };
        std::fs::write(&settings_path, serde_json::to_vec_pretty(&settings)?)?;
        let mut argv = claude::argv(&program, &settings_path, claude_session, start, system.as_deref(), mcp.as_deref());
        // the model and effort chosen when the session was made, also when it resumes
        let flags = crate::agents::Choice::load(&dir).claude_flags();
        argv.splice(1..1, flags);
        Ok(argv)
    }

    /// A session's own files: Claude's settings, an isolated session's sandbox and door.
    pub(crate) fn session_dir(&self, id: SessionId) -> PathBuf {
        self.data.join("sessions").join(id.to_string())
    }

    fn launch(self: &Arc<Self>, info: &SessionInfo, argv: Vec<String>) -> Result<SessionInfo> {
        let id = info.id;
        let mut env = vec![
            ("TERM".into(), "xterm-256color".into()),
            ("COLORTERM".into(), "truecolor".into()),
            ("DEVBENCH_SESSION".into(), id.to_string()),
            ("DEVBENCH_RUNNER".into(), runner_name(info.runner).into()),
            // The hooks must reach this daemon, also when it runs on another endpoint.
            (devbench_proto::endpoint::ENV_OVERRIDE.into(), devbench_proto::endpoint::default().to_string()),
        ];
        if let Some(lane) = info.lane {
            env.extend(self.lane_env(lane));
        }
        // DevBench's status line stands in for the user's own; it shows theirs (statusline.rs)
        if matches!(info.kind, SessionKind::Claude { .. })
            && let Some(own) = std::env::var_os("CLAUDE_CONFIG_DIR")
                .map(PathBuf::from)
                .or_else(|| dirs::home_dir().map(|h| h.join(".claude")))
                .and_then(|dir| crate::statusline::users_own(&dir))
        {
            env.push(("DEVBENCH_STATUSLINE".into(), own));
        }
        let isolated = info.runner == Runner::Isolated;
        let argv = if isolated {
            let start = match self.isolate(info, argv) {
                Ok(s) => s,
                Err(e) => {
                    let _ = self.set_status(id, ended_status(&info.kind));
                    return Err(e);
                }
            };
            env.extend(start.env);
            start.argv
        } else {
            argv
        };
        let spawn = Spawn {
            argv,
            cwd: info.cwd.clone(),
            env,
            cols: info.cols,
            rows: info.rows,
            scrollback: self.scrollback,
            without_secrets: isolated,
        };
        let me = self.clone();
        let running = match info.kind {
            SessionKind::Shell { .. } => Status::Running,
            // Until Claude reports through its first hook.
            SessionKind::Claude { .. } => Status::Starting,
        };
        // Held until the session is in the map and has its status: a program that ends at once
        // calls `ended`, which waits for this lock and so always comes after.
        let mut live = self.live.lock().unwrap();
        match Live::start(spawn, move |code| me.ended(id, code)) {
            Ok(l) => {
                live.insert(id, l);
                log::info!("session {id} started");
                self.vcs_watch(id, &info.cwd);
                self.set_status(id, running)
            }
            Err(e) => {
                drop(live);
                let _ = self.set_status(id, ended_status(&info.kind));
                Err(e)
            }
        }
    }

    /// An agent's hook reported `hook`. For a tool about to run in a sandboxed session, the
    /// answer says whether it may.
    pub fn hook(self: &Arc<Self>, id: SessionId, hook: HookEvent) -> Result<Option<HookVerdict>> {
        let info = self.info(id)?;
        // The git state after the agent's prompts, tools and turns; a snapshot for each prompt.
        match &hook {
            HookEvent::UserPromptSubmit => {
                self.vcs_prompt(&info);
                self.vcs_soon(id);
            }
            HookEvent::PostToolUse | HookEvent::Stop => self.vcs_soon(id),
            _ => {}
        }
        if let HookEvent::PreToolUse { tool, input, cwd } = &hook
            && info.runner == Runner::ClaudeSandbox
        {
            let base = cwd.as_deref().map(PathBuf::from).unwrap_or_else(|| PathBuf::from(&info.cwd));
            if let Some(reason) = Guard::new(Path::new(&info.cwd)).check(tool, input, &base) {
                log::info!("session {id}: refused {tool}: {reason}");
                record_refusal(&info, tool, input, &reason);
                return Ok(Some(HookVerdict::Deny { reason }));
            }
        }
        // No agent merges, marks ready, or pushes to the base branch (merge_lock.rs).
        if let HookEvent::PreToolUse { tool, input, cwd } = &hook
            && matches!(info.kind, SessionKind::Claude { .. })
            && let Some(reason) = self.merge_lock(&info, tool, input, cwd.as_deref())
        {
            log::info!("session {id}: refused {tool}: {reason}");
            record_refusal(&info, tool, input, &reason);
            return Ok(Some(HookVerdict::Deny { reason }));
        }
        // In a lane: no push or pull request without the lane's issue (tickets.rs).
        if let HookEvent::PreToolUse { tool, input, .. } = &hook
            && info.lane.is_some()
            && let Some(reason) = self.lane_tool_check(id, tool, input)
        {
            log::info!("session {id}: held back {tool}: {reason}");
            return Ok(Some(HookVerdict::Deny { reason }));
        }
        let next = info.status.after_hook(&hook);
        if next != info.status {
            self.set_status(id, next)?;
        }
        // A session watching a pull request: tasks that waited for the end of its turn.
        self.watch_hook(id, &hook);
        // A prepared task for the user to send, once the session takes input.
        let settle = if hook == HookEvent::SessionStart { Duration::from_millis(1500) } else { Duration::ZERO };
        self.prefill_if_ready(id, settle);
        Ok(None)
    }

    fn merge_lock(
        &self,
        info: &SessionInfo,
        tool: &str,
        input: &serde_json::Value,
        cwd: Option<&str>,
    ) -> Option<String> {
        if !matches!(tool, "Bash" | "PowerShell") {
            return None;
        }
        let command = input.get("command").and_then(serde_json::Value::as_str)?;
        if let Some(reason) = crate::merge_lock::refuse(command, None, None) {
            return Some(reason);
        }
        if !command.contains("push") {
            return None;
        }
        let dir = PathBuf::from(cwd.unwrap_or(&info.cwd));
        let (current, found) = crate::merge_lock::branches(&dir);
        // A lane's base is its project's.
        let base = info
            .lane
            .and_then(|l| self.store.lanes().ok()?.into_iter().find(|x| x.id == l))
            .and_then(|l| self.repo_project(l.repo).ok())
            .map(|p| p.base)
            .or(found);
        crate::merge_lock::refuse(command, current.as_deref(), base.as_deref())
    }

    pub fn resize(&self, id: SessionId, cols: u16, rows: u16) -> Result<()> {
        if cols == 0 || rows == 0 {
            bail!("A terminal needs at least one column and one row.");
        }
        self.live(id)?.resize(cols, rows)?;
        self.update(id, |i| {
            i.cols = cols;
            i.rows = rows;
        })?;
        Ok(())
    }

    pub fn rename(&self, id: SessionId, title: &str) -> Result<SessionInfo> {
        let title = devbench_proto::clean_title(title).map_err(|e| anyhow!(e))?;
        self.update(id, |i| i.title = title)
    }

    pub fn kill(&self, id: SessionId) -> Result<()> {
        self.live(id)?.kill()
    }

    pub fn remove(&self, id: SessionId) -> Result<()> {
        if self.live.lock().unwrap().contains_key(&id) {
            bail!("Session {id} is still running: end it first.");
        }
        let info = self.info(id)?;
        self.vcs_forget(&info);
        self.store.remove(id)?;
        self.infos.lock().unwrap().remove(&id);
        let _ = std::fs::remove_dir_all(self.data.join("sessions").join(id.to_string()));
        let _ = self.events.send(Event::Removed { session: id });
        Ok(())
    }

    /// Ends every running session, for a clean shutdown. Their programs stop with the daemon.
    pub fn shutdown(&self) {
        let live: Vec<_> = self.live.lock().unwrap().drain().collect();
        for (id, l) in live {
            let _ = l.kill();
            if let Ok(info) = self.info(id) {
                let _ = self.set_status(id, ended_status(&info.kind));
            }
        }
    }

    pub fn set_status(&self, id: SessionId, status: Status) -> Result<SessionInfo> {
        self.update(id, |i| i.status = status)
    }

    fn update(&self, id: SessionId, change: impl FnOnce(&mut SessionInfo)) -> Result<SessionInfo> {
        let info = {
            let mut infos = self.infos.lock().unwrap();
            let info = infos.get_mut(&id).ok_or_else(|| anyhow!("There is no session {id}."))?;
            change(info);
            info.clone()
        };
        self.store.save(&info)?;
        let _ = self.events.send(Event::Updated(info.clone()));
        Ok(info)
    }

    fn ended(&self, id: SessionId, code: Option<i32>) {
        self.live.lock().unwrap().remove(&id);
        self.vcs_unwatch(id);
        self.end_isolation(id);
        self.proof_session_ended(id);
        log::info!("session {id} ended with {code:?}");
        // A shutdown sets the status itself; a session removed meanwhile has none to set.
        let Ok(info) = self.info(id) else { return };
        if info.status.is_live() {
            let status = match info.kind {
                // Claude can always continue where it left off.
                SessionKind::Claude { .. } => Status::Resumable,
                SessionKind::Shell { .. } => Status::Exited { code },
            };
            let _ = self.set_status(id, status);
        }
    }
}

/// A refused tool goes into DevBench's activity log, where the app shows what agents did.
fn record_refusal(info: &SessionInfo, tool: &str, input: &serde_json::Value, reason: &str) {
    let what = input
        .get("command")
        .or_else(|| input.get("file_path"))
        .or_else(|| input.get("path"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let short: String = what.chars().take(200).collect();
    let entry = devbench_core::activity::Entry {
        time: devbench_core::activity::now(),
        tool: format!("guard: {tool}"),
        machine: "this PC".into(),
        vm: String::new(),
        summary: format!("session {} ({}): {short}", info.id, info.title),
        ok: false,
        error: reason.to_string(),
    };
    if let Err(e) = devbench_core::activity::append(&entry) {
        log::warn!("writing the activity log: {e:#}");
    }
}

fn runner_name(runner: Runner) -> &'static str {
    match runner {
        Runner::Direct => "direct",
        Runner::ClaudeSandbox => "claude_sandbox",
        Runner::Isolated => "isolated",
    }
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// The user's shell: PowerShell 7 if installed, else Windows PowerShell; `$SHELL` elsewhere.
fn default_shell() -> Vec<String> {
    if cfg!(windows) {
        let pwsh = std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).any(|d| d.join("pwsh.exe").is_file()))
            .unwrap_or(false);
        vec![if pwsh { "pwsh.exe" } else { "powershell.exe" }.into(), "-NoLogo".into()]
    } else {
        vec![std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/bin/sh".into())]
    }
}

fn default_title(kind: &SessionKind, argv: &[String]) -> String {
    if let SessionKind::Claude { .. } = kind {
        return "claude".into();
    }
    let program = argv.first().map(String::as_str).unwrap_or("shell");
    let name = Path::new(program).file_stem().and_then(|s| s.to_str()).unwrap_or(program);
    name.to_string()
}
