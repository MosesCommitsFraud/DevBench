//! The `isolated` runner: devbenchd starts the session's whole program (Claude Code with its
//! tools, or a shell) inside `srt`, Anthropic's sandbox runtime (bubblewrap on Linux). The
//! settings are made here, per session:
//!
//! - Hidden: the home folder, devbenchd's data and config, the sandbox root with every other
//!   lane, other users' homes, mounted drives and the Docker socket.
//! - Readable again inside them: the session's folder, the toolchains and caches it builds with,
//!   the agent's own state, and git's configuration.
//! - Writable: the session's folder, its temp folder, the caches, the agent's state, and the
//!   repository's git folder for commits (not its hooks or config, which would run code
//!   outside the sandbox).
//! - Network: only through srt's proxy, to the agent's API, the public package registries and
//!   the addresses in the project's `[sandbox] network`.
//! - devbenchd: only through the session's own door (door.rs), which answers its hooks and its
//!   lane's tools and nothing else. Credentials in the environment (tokens, the SSH agent) are
//!   not passed in.
//!
//! What it does not protect is in docs/sandbox.md.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result, anyhow, bail};
use devbench_proto::{Event, Refusal, RefusalKind, SandboxInfo, SessionId, SessionInfo};
use serde_json::{Value, json};

use crate::daemon::Daemon;

/// How many refusals a session keeps for the app.
const KEEP_REFUSED: usize = 100;

/// An isolated session's sandbox while devbenchd knows the session.
pub struct Isolation {
    pub places: Places,
    /// The door and the network proxy, while the session runs.
    tasks: Vec<tokio::task::AbortHandle>,
    door: PathBuf,
    refused: VecDeque<Refusal>,
}

/// Addresses every isolated session may reach: the agent's API and sign-in, and reading public
/// packages and repositories. A project adds its own in `[sandbox] network`.
pub const BASE_NETWORK: &[&str] = &[
    "api.anthropic.com",
    "*.anthropic.com",
    "claude.ai",
    "*.claude.ai",
    "claude.com",
    "*.claude.com",
    "crates.io",
    "*.crates.io",
    "static.rust-lang.org",
    "registry.npmjs.org",
    "registry.yarnpkg.com",
    "pypi.org",
    "files.pythonhosted.org",
    "github.com",
    "codeload.github.com",
    "objects.githubusercontent.com",
    "raw.githubusercontent.com",
];

/// Places hidden from every isolated session, besides the home folder and devbenchd's own. The
/// sockets among them would let a program act outside: the desktop's (X11, D-Bus, the user's
/// runtime folder) and Docker's.
const HIDDEN_SYSTEM: &[&str] = &[
    "/home",
    "/root",
    "/mnt",
    "/media",
    "/srv",
    "/run/user",
    "/run/dbus",
    "/var/run/dbus",
    "/tmp/.X11-unix",
    "/tmp/.ICE-unix",
    "/var/run/docker.sock",
    "/run/docker.sock",
];

/// What one session's sandbox is made from. Paths are absolute.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Places {
    /// Not readable, except what `read` and `write` name inside them.
    pub hidden: Vec<PathBuf>,
    pub read: Vec<PathBuf>,
    pub write: Vec<PathBuf>,
    /// Not writable even inside `write` (and not readable when hidden).
    pub locked: Vec<PathBuf>,
    pub network: Vec<String>,
    /// devbenchd's proxy for the session's HTTP and HTTPS traffic (egress.rs).
    pub http_proxy: Option<u16>,
}

/// srt's settings file for `places`.
pub fn settings(places: &Places) -> Value {
    let list = |v: &[PathBuf]| -> Vec<String> {
        let mut s: Vec<String> = v.iter().map(|p| p.display().to_string()).collect();
        s.sort();
        s.dedup();
        s
    };
    // Whatever may be written must be readable too.
    let mut read = places.read.clone();
    read.extend(places.write.iter().cloned());
    let mut network: Vec<String> = places.network.clone();
    network.dedup();
    let mut s = json!({
        "filesystem": {
            "denyRead": list(&places.hidden),
            "allowRead": list(&read),
            "allowWrite": list(&places.write),
            "denyWrite": list(&places.locked),
        },
        "network": {
            "allowedDomains": network,
            "deniedDomains": [],
            // The door to devbenchd is a Unix socket, and srt blocks them all otherwise (on Linux
            // it cannot allow single ones). The others a session could reach are hidden above;
            // abstract sockets stay behind srt's network namespace.
            "allowAllUnixSockets": true,
        },
    });
    if let Some(port) = places.http_proxy {
        s["network"]["httpProxyPort"] = json!(port);
    }
    s
}

/// Variables that carry credentials, which an isolated session does not get. The agent's own
/// (`ANTHROPIC_*`, `CLAUDE_*`) stay.
pub fn secret_var(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    if n.starts_with("ANTHROPIC_") || n.starts_with("CLAUDE_") {
        return false;
    }
    const EXACT: &[&str] = &[
        "SSH_AUTH_SOCK",
        "SSH_AGENT_PID",
        "GPG_AGENT_INFO",
        "GH_TOKEN",
        "GITHUB_TOKEN",
        "GH_ENTERPRISE_TOKEN",
        "GITHUB_ENTERPRISE_TOKEN",
        "GOOGLE_APPLICATION_CREDENTIALS",
        "KUBECONFIG",
        "DOCKER_HOST",
        "DBUS_SESSION_BUS_ADDRESS",
        "NETRC",
    ];
    const PREFIX: &[&str] = &["AWS_", "AZURE_", "ARM_", "CLOUDSDK_", "GCLOUD_", "VAULT_", "CARGO_REGISTRIES_"];
    const SUFFIX: &[&str] = &["_TOKEN", "_SECRET", "_PASSWORD", "_PASSWD", "_API_KEY", "_ACCESS_KEY", "_PRIVATE_KEY"];
    EXACT.contains(&n.as_str())
        || PREFIX.iter().any(|p| n.starts_with(p))
        || SUFFIX.iter().any(|s| n.ends_with(s))
        || n.contains("SECRET")
}

/// srt: `DEVBENCHD_SRT`, else `srt` on PATH.
pub fn srt_program() -> Result<PathBuf> {
    if cfg!(windows) {
        bail!(
            "The isolated runner needs Linux (on Windows it comes with DevBench's own WSL distribution, which is not \
             there yet). Use the Claude sandbox runner meanwhile."
        );
    }
    if let Some(p) = std::env::var_os("DEVBENCHD_SRT").filter(|p| !p.is_empty()) {
        return Ok(PathBuf::from(p));
    }
    let path = std::env::var("PATH").unwrap_or_default();
    crate::lanes::find_program(&path, "srt").ok_or_else(|| {
        anyhow::anyhow!(
            "srt, the sandbox runtime, was not found on PATH. Install it (npm install -g \
             @anthropic-ai/sandbox-runtime) or set DEVBENCHD_SRT to its program."
        )
    })
}

impl Daemon {
    /// The command line and the extra variables of an isolated session: `argv` inside srt, its
    /// settings written next to the session's other files, its door opened.
    pub(crate) fn isolate(self: &Arc<Self>, info: &SessionInfo, argv: Vec<String>) -> Result<IsolatedStart> {
        let srt = srt_program()?;
        let dir = self.session_dir(info.id);
        let tmp = dir.join("tmp");
        std::fs::create_dir_all(&tmp).with_context(|| format!("creating {}", tmp.display()))?;
        let door = dir.join("door.sock");
        self.end_isolation(info.id);
        let mut tasks = vec![self.open_door(info.id, &door)?];

        let env: Vec<(String, String)> = crate::environment::for_session();
        let var = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| PathBuf::from(v)).filter(|p| p.is_absolute());
        let home = var("HOME").or_else(dirs::home_dir);
        let in_home = |rel: &str| home.as_ref().map(|h| h.join(rel));

        let mut p = Places::default();
        p.hidden.extend([self.data.clone(), self.sandbox_root.clone()]);
        p.hidden.extend(devbench_core::config::config_dir().ok());
        p.hidden.extend(home.clone());
        p.hidden.extend(var("XDG_RUNTIME_DIR"));
        p.hidden.extend(HIDDEN_SYSTEM.iter().map(PathBuf::from));

        let cwd = canonical(Path::new(&info.cwd));
        p.write.extend([cwd.clone(), tmp.clone(), door.clone()]);
        // Claude's settings, instructions and tools for this session: read, never changed. The
        // files, not their folder: a folder bound read-only would cover the temp folder and the
        // door in it.
        p.read.extend(["settings.json", "mcp.json", "system.md"].map(|f| dir.join(f)));
        // The programs: the one started, devbenchd for the hooks, and the user's tools.
        if let Some(first) = argv.first().map(PathBuf::from).filter(|f| f.components().count() > 1) {
            let first = canonical(&first);
            p.read.extend(first.parent().map(Path::to_path_buf));
        }
        if let Ok(me) = std::env::current_exe() {
            p.read.push(canonical(&me));
        }
        let path = env.iter().find(|(k, _)| k == "PATH").map(|(_, v)| v.clone()).unwrap_or_default();
        if let Some(home) = &home {
            p.read.extend(tool_dirs(&path, home));
        }
        // Toolchains and their caches.
        let cargo_home = var("CARGO_HOME").or_else(|| in_home(".cargo"));
        if let Some(c) = &cargo_home {
            p.read.push(c.clone());
            p.write.extend([c.join("registry"), c.join("git")]);
            p.locked.extend([c.join("credentials.toml"), c.join("credentials")]);
        }
        p.read.extend(var("RUSTUP_HOME").or_else(|| in_home(".rustup")));
        p.write.extend(var("npm_config_cache").or_else(|| in_home(".npm")));
        p.write.extend(var("SCCACHE_DIR").or_else(|| in_home(".cache/sccache")));
        // The agent's own state and sign-in, and who commits.
        p.write.extend(var("CLAUDE_CONFIG_DIR").or_else(|| in_home(".claude")));
        p.write.extend(in_home(".claude.json"));
        p.read.extend(in_home(".gitconfig"));
        p.read.extend(in_home(".config/git"));
        // Commits go into the repository's git folder; its hooks and config would run code
        // outside the sandbox the next time the user runs git there.
        if let Some(git) = git_common_dir(&cwd) {
            p.locked.extend([git.join("hooks"), git.join("config")]);
            p.write.push(git);
        }
        p.network = BASE_NETWORK.iter().map(|s| s.to_string()).collect();
        if let Some(lane) = info.lane
            && let Ok(lane) = self.lane(lane)
            && let Ok(project) = self.repo_project(lane.repo)
        {
            p.network.extend(project.sandbox.network);
        }
        p.hidden.retain(|h| h.exists());
        p.read.retain(|r| r.exists());

        // HTTP and HTTPS go through devbenchd, which reports what it refuses.
        let (listener, port) = crate::egress::bind()?;
        let runtime = tokio::runtime::Handle::try_current().context("devbenchd's runtime")?;
        let me = Arc::downgrade(self);
        let id = info.id;
        let on_refused: crate::egress::OnRefused = Arc::new(move |what| {
            if let Some(d) = me.upgrade() {
                d.refused(id, RefusalKind::Network, what);
            }
        });
        let list = Arc::new(p.network.clone());
        tasks.push(runtime.spawn(crate::egress::serve(listener, list, on_refused)).abort_handle());
        p.http_proxy = Some(port);

        let file = dir.join("srt.json");
        std::fs::write(&file, serde_json::to_vec_pretty(&settings(&p))?)
            .with_context(|| format!("writing {}", file.display()))?;
        let mut wrapped = vec![srt.display().to_string(), "--settings".into(), file.display().to_string(), "--".into()];
        wrapped.extend(argv);
        let tmp = tmp.display().to_string();
        let env = vec![
            // srt sets TMPDIR from this one for the program inside.
            ("CLAUDE_CODE_TMPDIR".into(), tmp.clone()),
            ("TMPDIR".into(), tmp.clone()),
            ("TMP".into(), tmp.clone()),
            ("TEMP".into(), tmp),
            // Git asks nobody for a password: the sandbox has none to give.
            ("GIT_TERMINAL_PROMPT".into(), "0".into()),
            // The hooks and the lane's tools reach devbenchd through the door alone.
            (devbench_proto::endpoint::ENV_OVERRIDE.into(), door.display().to_string()),
        ];
        let mut all = self.isolations.lock().unwrap();
        let refused = all.remove(&info.id).map(|i| i.refused).unwrap_or_default();
        all.insert(info.id, Isolation { places: p, tasks, door, refused });
        Ok(IsolatedStart { argv: wrapped, env })
    }

    /// Closes an isolated session's door and proxy once it ended; its limits and refusals stay
    /// for the app.
    pub(crate) fn end_isolation(&self, session: SessionId) {
        if let Some(i) = self.isolations.lock().unwrap().get_mut(&session) {
            for t in i.tasks.drain(..) {
                t.abort();
            }
            let _ = std::fs::remove_file(&i.door);
        }
    }

    /// The sandbox refused `what`: kept for the app, told to it, and written to the activity log.
    pub(crate) fn refused(&self, session: SessionId, kind: RefusalKind, what: String) {
        let refusal = Refusal { time: crate::daemon::now(), kind, what };
        if let Some(i) = self.isolations.lock().unwrap().get_mut(&session) {
            i.refused.push_back(refusal.clone());
            while i.refused.len() > KEEP_REFUSED {
                i.refused.pop_front();
            }
        }
        let title = self.info(session).map(|i| i.title).unwrap_or_default();
        log::info!("session {session}: sandbox refused {}", refusal.what);
        let entry = devbench_core::activity::Entry {
            time: devbench_core::activity::now(),
            tool: "sandbox: network".into(),
            machine: "this PC".into(),
            vm: String::new(),
            summary: format!("session {session} ({title}): {}", refusal.what),
            ok: false,
            error: "not on the session's list of addresses".into(),
        };
        if let Err(e) = devbench_core::activity::append(&entry) {
            log::warn!("writing the activity log: {e:#}");
        }
        let _ = self.events.send(Event::Refused { session, refusal });
    }

    /// What `session`'s sandbox lets it do and what it refused.
    pub(crate) fn sandbox_info(&self, session: SessionId) -> Result<SandboxInfo> {
        let info = self.info(session)?;
        let all = self.isolations.lock().unwrap();
        let i = all.get(&session).ok_or_else(|| {
            anyhow!("Session {session} ({}) runs without the isolated runner: it has no sandbox to show.", info.title)
        })?;
        let strings = |v: &[PathBuf]| v.iter().map(|p| p.display().to_string()).collect();
        Ok(SandboxInfo {
            session,
            hidden: strings(&i.places.hidden),
            read: strings(&i.places.read),
            write: strings(&i.places.write),
            locked: strings(&i.places.locked),
            network: i.places.network.clone(),
            refused: i.refused.iter().cloned().collect(),
        })
    }
}

pub struct IsolatedStart {
    pub argv: Vec<String>,
    pub env: Vec<(String, String)>,
}

/// The user's own tool folders on PATH inside the home folder (`~/.cargo/bin`, a Node version
/// manager's `bin`), with what their programs link to. `~/.local/bin` stays without the rest of
/// `~/.local`, which holds other programs' data.
pub fn tool_dirs(path: &str, home: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    for dir in std::env::split_paths(path) {
        if !dir.is_absolute() || !dir.starts_with(home) || dir == home {
            continue;
        }
        let dir = canonical(&dir);
        // A version manager's `.../v22/bin` needs the `lib` beside it.
        match dir.parent() {
            Some(parent)
                if dir.file_name().is_some_and(|n| n == "bin")
                    && parent != home
                    && !parent.ends_with(".local")
                    && parent.join("lib").is_dir() =>
            {
                out.push(parent.to_path_buf())
            }
            _ => out.push(dir.clone()),
        }
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|t| t.is_symlink())
                && let Ok(target) = std::fs::canonicalize(entry.path())
                && let Some(parent) = target.parent()
                && parent != home
            {
                out.push(parent.to_path_buf());
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// The repository's shared git folder of a checkout or worktree.
fn git_common_dir(dir: &Path) -> Option<PathBuf> {
    let out = std::process::Command::new("git")
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .current_dir(dir)
        .output()
        .ok()?;
    let s = String::from_utf8(out.stdout).ok()?;
    let p = PathBuf::from(s.trim());
    (out.status.success() && p.is_absolute()).then(|| canonical(&p))
}

fn canonical(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_stay_outside() {
        for v in ["GH_TOKEN", "GITHUB_TOKEN", "SSH_AUTH_SOCK", "AWS_SECRET_ACCESS_KEY", "NPM_TOKEN", "MY_API_KEY"] {
            assert!(secret_var(v), "{v}");
        }
        for v in ["PATH", "HOME", "ANTHROPIC_API_KEY", "CLAUDE_CONFIG_DIR", "CARGO_HOME", "TERM", "LANG"] {
            assert!(!secret_var(v), "{v}");
        }
    }

    #[test]
    fn settings_hide_read_write_and_lock() {
        let p = Places {
            hidden: vec!["/h".into()],
            read: vec!["/h/.rustup".into()],
            write: vec!["/w".into(), "/h/.claude".into()],
            locked: vec!["/w/.git/hooks".into()],
            network: vec!["example.org".into()],
            http_proxy: Some(4000),
        };
        let s = settings(&p);
        assert_eq!(s["filesystem"]["denyRead"], json!(["/h"]));
        assert_eq!(s["filesystem"]["allowRead"], json!(["/h/.claude", "/h/.rustup", "/w"]));
        assert_eq!(s["filesystem"]["allowWrite"], json!(["/h/.claude", "/w"]));
        assert_eq!(s["filesystem"]["denyWrite"], json!(["/w/.git/hooks"]));
        assert_eq!(s["network"]["allowedDomains"], json!(["example.org"]));
        assert_eq!(s["network"]["httpProxyPort"], json!(4000));
    }

    #[cfg(unix)]
    #[test]
    fn tool_folders_in_home_with_their_lib_but_not_all_of_local() {
        let home = std::env::temp_dir().join(format!("tools-{}", std::process::id()));
        let node = home.join(".nvm/versions/node/v22");
        std::fs::create_dir_all(node.join("bin")).unwrap();
        std::fs::create_dir_all(node.join("lib")).unwrap();
        let local_bin = home.join(".local/bin");
        let versions = home.join(".local/share/claude/versions");
        std::fs::create_dir_all(&local_bin).unwrap();
        std::fs::create_dir_all(&versions).unwrap();
        std::fs::write(versions.join("2.0.0"), "").unwrap();
        std::os::unix::fs::symlink(versions.join("2.0.0"), local_bin.join("claude")).unwrap();
        let path = std::env::join_paths([node.join("bin"), local_bin.clone(), "/usr/bin".into()]).unwrap();
        let dirs = tool_dirs(path.to_str().unwrap(), &home);
        let home = canonical(&home);
        assert_eq!(
            dirs,
            [home.join(".local/bin"), home.join(".local/share/claude/versions"), home.join(".nvm/versions/node/v22")]
        );
        let _ = std::fs::remove_dir_all(&home);
    }
}
