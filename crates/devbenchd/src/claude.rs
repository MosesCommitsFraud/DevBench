//! Starting Claude Code in a session: finding its program, the settings each session gets, and
//! the command line for a new session and for one that continues.
//!
//! Every session gets its own settings file, passed with `--settings` on top of the user's own:
//! - hooks that report to devbenchd (`devbenchd hook <event>`), so the list shows whether
//!   Claude is working, waiting for the user, or done;
//! - no attribution: commits and pull requests name only the user;
//! - for the `claude-sandbox` runner, Claude's own sandbox where the system has one (Linux,
//!   macOS, WSL2; not native Windows) and permission rules that keep it away from the user's keys.
//!   The guard in the pre-tool-use hook applies everywhere.

use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use devbench_proto::Runner;
use serde_json::{Value, json};

/// The events whose hooks report to the daemon, with the argument `devbenchd hook` gets.
const HOOKS: &[(&str, &str)] = &[
    ("SessionStart", "session-start"),
    ("UserPromptSubmit", "user-prompt-submit"),
    ("PreToolUse", "pre-tool-use"),
    ("PostToolUse", "post-tool-use"),
    ("Notification", "notification"),
    ("Stop", "stop"),
    ("SessionEnd", "session-end"),
];

/// Claude Code's program. `DEVBENCHD_CLAUDE` overrides the search.
///
/// On Windows the npm package installs `claude.cmd`, a batch file a pseudo terminal cannot start
/// without `cmd.exe` (which would read the prompt as shell syntax); the native `claude.exe` it
/// calls is used directly instead.
pub fn program() -> Result<PathBuf> {
    if let Some(p) = std::env::var_os("DEVBENCHD_CLAUDE").filter(|p| !p.is_empty()) {
        return Ok(PathBuf::from(p));
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
    if cfg!(windows) {
        for dir in &dirs {
            let exe = dir.join("claude.exe");
            if exe.is_file() {
                return Ok(exe);
            }
        }
        for dir in &dirs {
            if dir.join("claude.cmd").is_file() {
                let exe = dir.join(r"node_modules\@anthropic-ai\claude-code\bin\claude.exe");
                if exe.is_file() {
                    return Ok(exe);
                }
            }
        }
    } else {
        for dir in &dirs {
            let exe = dir.join("claude");
            if exe.is_file() {
                return Ok(exe);
            }
        }
    }
    bail!(
        "Claude Code was not found on PATH. Install it (https://claude.com/claude-code) or set DEVBENCHD_CLAUDE to its program."
    )
}

/// A new random session id for Claude (UUID version 4).
pub fn new_session_id() -> String {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).expect("the system has randomness");
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

/// The settings for one session. `hook_program` is devbenchd itself.
pub fn settings(runner: Runner, hook_program: &Path) -> Value {
    // Forward slashes work whether Claude runs the hook through cmd or Git Bash.
    let program = hook_program.display().to_string().replace('\\', "/");
    let mut hooks = serde_json::Map::new();
    for (event, arg) in HOOKS {
        let entry = json!({ "type": "command", "command": format!("\"{program}\" hook {arg}"), "timeout": 10 });
        let group = if matches!(*event, "PreToolUse" | "PostToolUse") {
            json!({ "matcher": "*", "hooks": [entry] })
        } else {
            json!({ "hooks": [entry] })
        };
        hooks.insert(event.to_string(), json!([group]));
    }
    let mut settings = json!({
        "attribution": { "commit": "", "pr": "", "sessionUrl": false },
        "hooks": hooks,
        // reports the plan's limits, and shows the user's own status line (statusline.rs)
        "statusLine": { "type": "command", "command": format!("\"{program}\" statusline"), "padding": 0 },
    });
    if runner == Runner::ClaudeSandbox {
        let keys = ["~/.ssh/**", "~/.aws/**", "~/.config/gh/**", "~/.gnupg/**", "~/.kube/**", "~/.docker/**"];
        let deny: Vec<String> = keys.iter().flat_map(|k| [format!("Read({k})"), format!("Edit({k})")]).collect();
        settings["permissions"] = json!({ "deny": deny, "blockReadsOutsideWorkingDirectories": true });
        if !cfg!(windows) {
            settings["sandbox"] =
                json!({ "enabled": true, "failIfUnavailable": true, "allowUnsandboxedCommands": false });
        }
    }
    settings
}

/// The MCP server of a lane's session: `devbenchd mcp`, with lane_info, ticket_create, lane_check
/// and lane_ship.
pub fn lane_mcp(devbenchd: &Path) -> Value {
    json!({ "mcpServers": { "devbench-lane": { "command": devbenchd.display().to_string(), "args": ["mcp"] } } })
}

/// Lets a lane's session use the lane's tools without asking each time.
pub fn allow_lane_tools(settings: &mut Value) {
    let tools = [
        "mcp__devbench-lane__lane_info",
        "mcp__devbench-lane__ticket_create",
        "mcp__devbench-lane__lane_check",
        "mcp__devbench-lane__lane_ship",
        "mcp__devbench-lane__pr_watch",
        "mcp__devbench-lane__pr_unwatch",
        "mcp__devbench-lane__proof_begin",
        "mcp__devbench-lane__proof_shot",
        "mcp__devbench-lane__proof_add",
        "mcp__devbench-lane__proof_end",
    ];
    let permissions = settings.as_object_mut().expect("an object").entry("permissions").or_insert_with(|| json!({}));
    let allow = permissions.as_object_mut().expect("an object").entry("allow").or_insert_with(|| json!([]));
    if let Some(list) = allow.as_array_mut() {
        list.extend(tools.iter().map(|t| json!(t)));
    }
}

/// The command line: a new session with an optional first prompt, or one that continues.
/// `system` is added to Claude's system prompt (a lane's instructions), each time it starts;
/// `mcp` names a file of MCP servers for it (a lane's tools).
pub fn argv(
    program: &Path,
    settings: &Path,
    claude_session: &str,
    start: Start<'_>,
    system: Option<&str>,
    mcp: Option<&Path>,
) -> Vec<String> {
    let mut argv = vec![program.display().to_string()];
    if let Some(m) = mcp {
        argv.extend(["--mcp-config".to_string(), m.display().to_string()]);
    }
    if let Some(s) = system.filter(|s| !s.trim().is_empty()) {
        argv.extend(["--append-system-prompt".to_string(), s.to_string()]);
    }
    match start {
        Start::New { prompt } => {
            argv.extend(["--session-id".into(), claude_session.to_string()]);
            argv.extend(["--settings".into(), settings.display().to_string()]);
            if let Some(p) = prompt.filter(|p| !p.trim().is_empty()) {
                argv.push(p.to_string());
            }
        }
        Start::Resume => {
            argv.extend(["--resume".into(), claude_session.to_string()]);
            argv.extend(["--settings".into(), settings.display().to_string()]);
        }
    }
    argv
}

pub enum Start<'a> {
    New { prompt: Option<&'a str> },
    Resume,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_ids_are_uuids() {
        let id = new_session_id();
        assert_eq!(id.len(), 36);
        assert_eq!(&id[14..15], "4");
        assert!(id.chars().all(|c| c.is_ascii_hexdigit() || c == '-'));
        assert_ne!(id, new_session_id());
    }

    #[test]
    fn settings_switch_attribution_off_and_report_every_event() {
        let s = settings(Runner::Direct, Path::new(r"C:\Program Files\DevBench\devbenchd.exe"));
        assert_eq!(s["attribution"], json!({ "commit": "", "pr": "", "sessionUrl": false }));
        for (event, arg) in HOOKS {
            let cmd = s["hooks"][event][0]["hooks"][0]["command"].as_str().unwrap();
            assert_eq!(cmd, format!("\"C:/Program Files/DevBench/devbenchd.exe\" hook {arg}"));
        }
        assert!(s.get("permissions").is_none(), "no sandbox rules without the sandbox runner");
    }

    #[test]
    fn the_sandbox_runner_adds_rules() {
        let s = settings(Runner::ClaudeSandbox, Path::new("/usr/bin/devbenchd"));
        let deny = s["permissions"]["deny"].as_array().unwrap();
        assert!(deny.contains(&json!("Read(~/.ssh/**)")));
        assert_eq!(s["permissions"]["blockReadsOutsideWorkingDirectories"], json!(true));
        assert_eq!(s.get("sandbox").is_some(), !cfg!(windows));
    }

    #[test]
    fn command_lines() {
        let p = Path::new("claude");
        let st = Path::new("s.json");
        assert_eq!(
            argv(p, st, "abc", Start::New { prompt: Some("fix the bug") }, None, None),
            ["claude", "--session-id", "abc", "--settings", "s.json", "fix the bug"]
        );
        assert_eq!(argv(p, st, "abc", Start::New { prompt: Some("  ") }, None, None).len(), 5);
        assert_eq!(
            argv(p, st, "abc", Start::Resume, None, None),
            ["claude", "--resume", "abc", "--settings", "s.json"]
        );
    }
}
