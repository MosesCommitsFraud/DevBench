//! The agent programs on this host (Claude Code, Codex, OpenCode), as the provider page shows them:
//! installed, signed in, version, newest release, and how to update. Each program is asked itself;
//! DevBench never installs one or signs in to it.

pub mod app_server;
pub mod install;
pub mod models;
pub mod run;

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use devbench_proto::{ProviderId, ProviderInfo, SetupStep, SignIn, SignInState, UpdateState, UpdateStatus};

use crate::time::{now_ms, secs};
use install::{Program, UpdateRun, compare_versions, detect_install, program_of, version_in};
use run::{capture, run_update};

/// How long a program may take to say its version or sign-in.
const ASK: Duration = Duration::from_secs(10);
/// How long the newest release is remembered; a failed lookup is asked again after 5 minutes.
const LATEST_TTL_MS: i64 = 60 * 60_000;
const LATEST_RETRY_MS: i64 = 5 * 60_000;

/// Finds programs and runs them.
#[derive(Clone)]
pub struct Search {
    /// The folders programs are looked for in; the PATH unless another is given (tests).
    path: Option<OsString>,
}

impl Search {
    pub fn new(path: Option<OsString>) -> Search {
        Search { path }
    }

    fn dirs(&self) -> Vec<PathBuf> {
        let path = self.path.clone().or_else(|| std::env::var_os("PATH")).unwrap_or_default();
        std::env::split_paths(&path).collect()
    }

    /// The program a command names; on Windows with the PATHEXT endings.
    pub fn which(&self, command: &str) -> Option<PathBuf> {
        if command.contains(['/', '\\']) {
            return Some(PathBuf::from(command)).filter(|p| p.is_file());
        }
        let endings: Vec<String> = if cfg!(windows) && Path::new(command).extension().is_none() {
            std::env::var("PATHEXT")
                .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
                .split(';')
                .filter(|ending| !ending.is_empty())
                .map(|ending| ending.to_lowercase())
                .collect()
        } else {
            vec![String::new()]
        };
        for dir in self.dirs() {
            for ending in &endings {
                let candidate = dir.join(format!("{command}{ending}"));
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        None
    }
}

impl Search {
    /// A program that a terminal can start itself. npm puts a script on the PATH on Windows
    /// (`codex.cmd`), which only `cmd.exe` runs, reading a prompt as shell syntax; the program it
    /// calls lies in the npm package next to it and is started instead.
    pub fn startable(&self, command: &str) -> Option<PathBuf> {
        let found = self.which(command)?;
        let script = found
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| ["cmd", "bat", "ps1"].contains(&e.to_lowercase().as_str()));
        if !script {
            return Some(found);
        }
        let modules = found.parent()?.join("node_modules");
        let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };
        let cpu = if cfg!(target_arch = "aarch64") { "aarch64" } else { "x86_64" };
        let exe = format!("{command}.exe");
        let candidates: Vec<PathBuf> = match command {
            "claude" => vec![modules.join("@anthropic-ai").join("claude-code").join("bin").join(&exe)],
            "codex" => {
                let platform = format!("codex-win32-{arch}");
                let vendor =
                    |root: PathBuf| root.join("vendor").join(format!("{cpu}-pc-windows-msvc")).join("bin").join(&exe);
                let package = modules.join("@openai").join("codex");
                vec![
                    vendor(package.join("node_modules").join("@openai").join(&platform)),
                    vendor(modules.join("@openai").join(&platform)),
                    vendor(package),
                ]
            }
            "opencode" => {
                let platform = format!("opencode-windows-{arch}");
                let package = modules.join("opencode-ai");
                vec![
                    package.join("node_modules").join(&platform).join("bin").join(&exe),
                    modules.join(&platform).join("bin").join(&exe),
                    package.join("bin").join(&exe),
                ]
            }
            _ => vec![],
        };
        candidates.into_iter().find(|c| c.is_file())
    }
}

/// The file a path links to, without Windows' `\\?\` prefix.
fn real_path(path: &Path) -> Option<PathBuf> {
    let real = std::fs::canonicalize(path).ok()?;
    let text = real.to_string_lossy();
    match text.strip_prefix(r"\\?\UNC\") {
        Some(rest) => Some(PathBuf::from(format!(r"\\{rest}"))),
        None => Some(text.strip_prefix(r"\\?\").map(PathBuf::from).unwrap_or(real)),
    }
}

/// Takes out terminal colours.
pub(crate) fn plain(text: &str) -> String {
    static ANSI: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    ANSI.get_or_init(|| regex::Regex::new(r"\x1b\[[0-9;?]*[A-Za-z]").unwrap()).replace_all(text, "").into_owned()
}

/// `claude auth status --text`: "Login method: …" and "Email: …".
pub fn claude_sign_in(code: Option<i32>, text: &str) -> SignIn {
    if code != Some(0) {
        return SignIn { state: SignInState::SignedOut, method: None, email: None };
    }
    let line = |prefix: &str| {
        text.lines()
            .find_map(|line| line.trim().strip_prefix(prefix))
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    let email = line("Email:").filter(|value| !value.contains(char::is_whitespace) && value.contains('@'));
    SignIn { state: SignInState::SignedIn, method: line("Login method:"), email }
}

/// `codex login status`: "Logged in using ChatGPT" (or "an API key"), an error when not.
pub fn codex_sign_in(code: Option<i32>, text: &str) -> SignIn {
    let line = text.lines().map(str::trim).find(|line| line.to_lowercase().starts_with("logged in"));
    match (code, line) {
        (Some(0), Some(line)) => {
            let method =
                line.split_once(" using ").map(|(_, how)| how.trim().to_string()).filter(|how| !how.is_empty());
            SignIn { state: SignInState::SignedIn, method, email: None }
        }
        _ => SignIn { state: SignInState::SignedOut, method: None, email: None },
    }
}

/// `opencode auth list`: one "● <provider> <kind>" line per saved sign-in, then "N credentials".
pub fn opencode_sign_in(code: Option<i32>, text: &str) -> SignIn {
    if code != Some(0) {
        return SignIn::default();
    }
    let text = plain(text);
    let methods: Vec<String> = text
        .lines()
        .filter_map(|line| line.trim().strip_prefix('●'))
        .map(|rest| rest.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|rest| !rest.is_empty())
        .collect();
    if methods.is_empty() {
        return SignIn { state: SignInState::SignedOut, method: None, email: None };
    }
    SignIn { state: SignInState::SignedIn, method: Some(methods.join(", ")), email: None }
}

/// What to run to install or sign in, for what is missing.
fn setup(p: &Program, installed: bool, sign_in: &SignIn) -> Vec<SetupStep> {
    let mut steps = vec![];
    if !installed {
        steps.push(SetupStep { label: "Install".into(), command: format!("npm install -g {}", p.package) });
    }
    if sign_in.state != SignInState::SignedIn {
        steps.push(SetupStep { label: "Sign in".into(), command: p.sign_in.into() });
    }
    steps
}

struct Latest {
    at: i64,
    version: Option<String>,
}

/// The provider page's data, and the updates DevBench runs.
pub struct Programs {
    search: Search,
    /// No lookups of the newest release (tests).
    offline: bool,
    latest: Mutex<HashMap<&'static str, Latest>>,
    updates: Mutex<HashMap<ProviderId, UpdateState>>,
    /// One update at a time per installing tool.
    locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

/// What an update reports: each line, and the program's state whenever it changes.
pub trait Updates: Send + Sync {
    fn line(&self, id: ProviderId, line: &str);
    fn changed(&self, info: ProviderInfo);
}

impl Programs {
    pub fn new(search: Search, offline: bool) -> Programs {
        Programs { search, offline, latest: Mutex::default(), updates: Mutex::default(), locks: Mutex::default() }
    }

    /// Where programs are looked for.
    pub fn search(&self) -> &Search {
        &self.search
    }

    /// Every program, asked at once. Blocks a few seconds.
    pub fn list(&self, fresh: bool) -> Vec<ProviderInfo> {
        std::thread::scope(|scope| {
            let asks: Vec<_> = ProviderId::ALL.iter().map(|id| scope.spawn(move || self.info(*id, fresh).0)).collect();
            asks.into_iter().filter_map(|ask| ask.join().ok()).collect()
        })
    }

    /// One program as it is now, and the command that updates it.
    pub fn info(&self, id: ProviderId, fresh: bool) -> (ProviderInfo, Option<UpdateRun>) {
        let base = program_of(id, None);
        let found = self.search.which(base.command);
        let ask = |args: &[&str]| found.as_ref().and_then(|program| capture(program, args, ASK));
        let version = ask(&["--version"]).and_then(|(code, out)| (code == Some(0)).then(|| version_in(&out)).flatten());
        let p = program_of(id, version.as_deref());
        let sign_in = match (&found, id) {
            (None, _) => SignIn::default(),
            (Some(_), ProviderId::Claude) => {
                ask(&["auth", "status", "--text"]).map(|(c, out)| claude_sign_in(c, &out)).unwrap_or_default()
            }
            (Some(_), ProviderId::Codex) => {
                ask(&["login", "status"]).map(|(c, out)| codex_sign_in(c, &out)).unwrap_or_default()
            }
            (Some(_), ProviderId::Opencode) => {
                ask(&["auth", "list"]).map(|(c, out)| opencode_sign_in(c, &out)).unwrap_or_default()
            }
        };
        let latest = if found.is_some() { self.latest(&p, fresh) } else { None };
        let mut paths = vec![];
        if let Some(found) = &found {
            paths.push(found.display().to_string());
            if let Some(real) = real_path(found) {
                paths.push(real.display().to_string());
            }
        }
        let program = found.as_ref().map(|f| f.display().to_string());
        let (install, run) = detect_install(&p, &paths, program.as_deref());
        let update_available = match (&version, &latest) {
            (Some(v), Some(l)) => compare_versions(l, v).is_gt(),
            _ => false,
        };
        let info = ProviderInfo {
            id,
            name: p.name.into(),
            installed: found.is_some(),
            path: program,
            version,
            latest,
            update_available,
            setup: setup(&p, found.is_some(), &sign_in),
            sign_in,
            install,
            update: self.updates.lock().unwrap().get(&id).cloned().unwrap_or_default(),
            checked_at: secs(now_ms()),
        };
        (info, run)
    }

    /// The newest release in the npm registry, remembered for an hour.
    fn latest(&self, p: &Program, fresh: bool) -> Option<String> {
        if self.offline {
            return None;
        }
        if !fresh
            && let Some(known) = self.latest.lock().unwrap().get(p.package)
            && now_ms() - known.at < LATEST_TTL_MS
        {
            return known.version.clone();
        }
        let version = registry_version(p.package);
        let at = if version.is_some() { now_ms() } else { now_ms() - LATEST_TTL_MS + LATEST_RETRY_MS };
        self.latest.lock().unwrap().insert(p.package, Latest { at, version: version.clone() });
        version
    }

    /// Updates one program, or every one with a newer release. Returns at once with their states;
    /// the updates run on threads of their own and report through `to`.
    pub fn update(
        self: &Arc<Self>,
        which: Option<ProviderId>,
        to: Arc<dyn Updates>,
    ) -> anyhow::Result<Vec<ProviderInfo>> {
        let infos = self.list(false);
        let chosen: Vec<_> = match which {
            Some(id) => infos.iter().filter(|i| i.id == id).cloned().collect(),
            None => infos.iter().filter(|i| i.update_available && i.install.can_update).cloned().collect(),
        };
        if let Some(id) = which {
            let info = chosen.first().ok_or_else(|| anyhow::anyhow!("No such program."))?;
            if !info.installed {
                anyhow::bail!("{} is not installed here.", info.name);
            }
            if !info.install.can_update {
                anyhow::bail!(
                    "DevBench cannot update {} itself ({}). Run: {}",
                    info.name,
                    info.install.label,
                    info.install.update_command.as_deref().unwrap_or("the command of the tool that installed it")
                );
            }
            if matches!(self.state(id).status, UpdateStatus::Queued | UpdateStatus::Running) {
                anyhow::bail!("{} is being updated already.", info.name);
            }
        }
        for info in chosen {
            if matches!(self.state(info.id).status, UpdateStatus::Queued | UpdateStatus::Running) {
                continue;
            }
            self.set(info.id, UpdateState { status: UpdateStatus::Queued, message: None, finished_at: None });
            let (me, to) = (self.clone(), to.clone());
            std::thread::spawn(move || me.run(info, &*to));
        }
        Ok(self.list(false))
    }

    fn state(&self, id: ProviderId) -> UpdateState {
        self.updates.lock().unwrap().get(&id).cloned().unwrap_or_default()
    }

    fn set(&self, id: ProviderId, state: UpdateState) {
        self.updates.lock().unwrap().insert(id, state);
    }

    fn run(&self, before: ProviderInfo, to: &dyn Updates) {
        let id = before.id;
        let (_, run) = self.info(id, false);
        let Some(run) = run else {
            self.finish(id, UpdateStatus::Failed, "DevBench cannot update this install itself.".into(), to);
            return;
        };
        to.changed(self.info(id, false).0);
        let lock = self.locks.lock().unwrap().entry(run.lock.clone()).or_default().clone();
        let _turn = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        self.set(id, UpdateState { status: UpdateStatus::Running, message: None, finished_at: None });
        to.changed(self.info(id, false).0);
        let Some(program) = self.search.which(&run.command) else {
            self.finish(id, UpdateStatus::Failed, format!("{} was not found on this computer.", run.command), to);
            return;
        };
        let (code, tail) = run_update(&program, &run.args, &|line| to.line(id, line));
        let after = self.info(id, true).0;
        let (status, message) = if code != Some(0) {
            let code = code.map_or("stopped".into(), |c| format!("exit code {c}"));
            (UpdateStatus::Failed, format!("The update failed ({code}). {tail}").trim().to_string())
        } else if after.version.is_some() && after.version != before.version {
            (UpdateStatus::Succeeded, format!("Now {}.", after.version.unwrap_or_default()))
        } else {
            (UpdateStatus::Unchanged, "The update ran, but the version stayed the same.".into())
        };
        self.finish(id, status, message, to);
    }

    fn finish(&self, id: ProviderId, status: UpdateStatus, message: String, to: &dyn Updates) {
        self.set(id, UpdateState { status, message: Some(message), finished_at: Some(secs(now_ms())) });
        to.changed(self.info(id, false).0);
    }
}

fn registry_version(package: &str) -> Option<String> {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(6))).build().into();
    let mut response = agent.get(&format!("https://registry.npmjs.org/{package}/latest")).call().ok()?;
    let answer: serde_json::Value = response.body_mut().read_json().ok()?;
    version_in(answer.get("version")?.as_str()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_ins_are_read_from_each_programs_words() {
        let claude = claude_sign_in(
            Some(0),
            "Login method: Claude Max account\nOrganization: x\nEmail: someone@example.com\nSign-in ends: later\n",
        );
        assert_eq!(
            (claude.state, claude.method.as_deref(), claude.email.as_deref()),
            (SignInState::SignedIn, Some("Claude Max account"), Some("someone@example.com"))
        );
        assert_eq!(claude_sign_in(Some(1), "Not logged in").state, SignInState::SignedOut);

        let codex = codex_sign_in(Some(0), "Logged in using ChatGPT\n");
        assert_eq!((codex.state, codex.method.as_deref()), (SignInState::SignedIn, Some("ChatGPT")));
        assert_eq!(codex_sign_in(Some(1), "Not logged in").state, SignInState::SignedOut);

        let listed = "\u{1b}[0m\n\u{1b}[90m┌\u{1b}[39m  Credentials \u{1b}[90m~/.local/share/opencode/auth.json\n\u{1b}[90m│\u{1b}[39m\n\u{1b}[34m●\u{1b}[39m  OpenAI \u{1b}[90moauth\n\u{1b}[90m│\u{1b}[39m\n\u{1b}[90m└\u{1b}[39m  1 credentials\n";
        let opencode = opencode_sign_in(Some(0), listed);
        assert_eq!((opencode.state, opencode.method.as_deref()), (SignInState::SignedIn, Some("OpenAI oauth")));
        assert_eq!(opencode_sign_in(Some(0), "┌  Credentials\n└  0 credentials\n").state, SignInState::SignedOut);
    }

    #[test]
    fn setup_names_only_what_is_missing() {
        let p = program_of(ProviderId::Codex, None);
        let signed_in = SignIn { state: SignInState::SignedIn, method: None, email: None };
        assert!(setup(&p, true, &signed_in).is_empty());
        let steps: Vec<_> = setup(&p, false, &SignIn::default()).into_iter().map(|s| s.command).collect();
        assert_eq!(steps, ["npm install -g @openai/codex", "codex login"]);
    }
}
