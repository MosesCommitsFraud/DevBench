//! `devbenchd statusline`: the status line of a DevBench session. Claude Code runs it after each
//! answer with the session's state on stdin; it reports the plan's limits (`rate_limits`) to the
//! daemon, then prints the user's own status line, if they have one, from the same input.
//!
//! - `DEVBENCH_SESSION`: the session (set by devbenchd); without it nothing is reported.
//! - `DEVBENCH_STATUSLINE`: the user's own status line command, run through the shell with the
//!   same input; its output is the status line. Without it the line stays empty, as it would be
//!   without DevBench.

use std::io::{Read, Write};
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

use devbench_client::Client;
use devbench_proto::{Request, SessionId};
use serde_json::Value;

/// The user's own status line command, from their Claude Code settings.
pub fn users_own(config_dir: &std::path::Path) -> Option<String> {
    let text = std::fs::read_to_string(config_dir.join("settings.json")).ok()?;
    let settings: Value = serde_json::from_str(&text).ok()?;
    let line = settings.get("statusLine")?;
    if line.get("type").and_then(Value::as_str).is_some_and(|t| t != "command") {
        return None;
    }
    line.get("command").and_then(Value::as_str).map(str::trim).filter(|c| !c.is_empty()).map(str::to_string)
}

pub fn run() -> ExitCode {
    let mut input = String::new();
    let _ = std::io::stdin().read_to_string(&mut input);
    if let Some(session) = std::env::var("DEVBENCH_SESSION").ok().and_then(|s| s.parse::<SessionId>().ok())
        && let Ok(state) = serde_json::from_str::<Value>(&input)
        && let Some(rate_limits) = state.get("rate_limits").filter(|r| r.is_object())
    {
        report(session, rate_limits.clone());
    }
    if let Some(own) = std::env::var("DEVBENCH_STATUSLINE").ok().filter(|c| !c.trim().is_empty()) {
        let _ = std::io::stdout().write_all(&users_line(&own, &input));
    }
    ExitCode::SUCCESS
}

/// Tells the daemon; a daemon that does not answer within 2 seconds is not waited for.
fn report(session: SessionId, rate_limits: Value) {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
    let _ = rt.block_on(async {
        tokio::time::timeout(Duration::from_secs(2), async {
            let endpoint = devbench_proto::endpoint::default();
            let mut client = Client::connect(&endpoint, "devbenchd statusline").await?;
            client.request(Request::SessionLimits { session, rate_limits }).await
        })
        .await
    });
}

/// The user's status line command, through the shell, with the same input.
fn users_line(command: &str, input: &str) -> Vec<u8> {
    let mut shell = if cfg!(windows) {
        // Git Bash where there is one, as Claude Code itself prefers it on Windows
        match which("bash") {
            Some(bash) => {
                let mut c = Command::new(bash);
                c.args(["-c", command]);
                c
            }
            None => {
                let mut c = Command::new("cmd");
                c.args(["/C", command]);
                c
            }
        }
    } else {
        let mut c = Command::new("sh");
        c.args(["-c", command]);
        c
    };
    let Ok(mut child) = shell.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else {
        return vec![];
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input.as_bytes());
    }
    child.wait_with_output().map(|o| o.stdout).unwrap_or_default()
}

fn which(program: &str) -> Option<std::path::PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|dir| dir.join(format!("{program}.exe"))).find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_users_own_status_line_is_read_from_their_settings() {
        let dir = std::env::temp_dir().join(format!("devbench-statusline-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(users_own(&dir), None, "no settings");
        std::fs::write(dir.join("settings.json"), r#"{"statusLine":{"type":"command","command":" ~/line.sh "}}"#)
            .unwrap();
        assert_eq!(users_own(&dir).as_deref(), Some("~/line.sh"));
        std::fs::write(dir.join("settings.json"), r#"{"model":"x"}"#).unwrap();
        assert_eq!(users_own(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_users_line_gets_the_same_input() {
        let echo = if cfg!(windows) && which("bash").is_none() { "more" } else { "cat" };
        let out = users_line(echo, "{\"model\":1}");
        assert_eq!(String::from_utf8_lossy(&out).trim(), "{\"model\":1}");
    }
}
