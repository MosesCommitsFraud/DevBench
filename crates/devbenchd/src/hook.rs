//! `devbenchd hook <event>`: what Claude Code runs for each hook of a DevBench session. It reads
//! Claude's hook input from stdin, reports the event to the daemon, and for `pre-tool-use`
//! blocks the tool when the daemon says so (exit code 2, the reason on stderr for Claude).
//!
//! Outside a DevBench session (`DEVBENCH_SESSION` unset) it does nothing. When the daemon cannot
//! be reached, a sandboxed session's tools are refused rather than let through unchecked.

use std::io::Read;
use std::process::ExitCode;
use std::time::Duration;

use devbench_client::Client;
use devbench_proto::{HookEvent, HookVerdict, Request, Response, SessionId};
use serde_json::Value;

pub fn run(event: &str) -> ExitCode {
    let Some(session) = std::env::var("DEVBENCH_SESSION").ok().and_then(|s| s.parse::<SessionId>().ok()) else {
        return ExitCode::SUCCESS;
    };
    let mut stdin = String::new();
    let _ = std::io::stdin().read_to_string(&mut stdin);
    let input: Value = serde_json::from_str(&stdin).unwrap_or(Value::Null);
    let Some(hook) = event_from(event, &input) else {
        eprintln!("devbenchd hook: unknown event {event:?}");
        return ExitCode::SUCCESS;
    };
    let guarded = matches!(hook, HookEvent::PreToolUse { .. })
        && std::env::var("DEVBENCH_RUNNER").is_ok_and(|r| r == "claude_sandbox");

    let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(_) => return ExitCode::SUCCESS,
    };
    let answer = rt.block_on(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let endpoint = devbench_proto::endpoint::default();
            let mut client = Client::connect(&endpoint, "devbenchd hook").await?;
            client.request(Request::Hook { session, hook }).await
        })
        .await
    });
    match answer {
        Ok(Ok(Response::Hook(Some(HookVerdict::Deny { reason })))) => {
            eprintln!("{reason}");
            ExitCode::from(2)
        }
        Ok(Ok(_)) => ExitCode::SUCCESS,
        _ if guarded => {
            eprintln!("DevBench could not check this tool (devbenchd did not answer), so it is not run.");
            ExitCode::from(2)
        }
        _ => ExitCode::SUCCESS,
    }
}

fn event_from(event: &str, input: &Value) -> Option<HookEvent> {
    let text = |k: &str| input.get(k).and_then(Value::as_str).map(String::from);
    Some(match event {
        "session-start" => HookEvent::SessionStart,
        "user-prompt-submit" => HookEvent::UserPromptSubmit,
        "pre-tool-use" => HookEvent::PreToolUse {
            tool: text("tool_name").unwrap_or_default(),
            input: input.get("tool_input").cloned().unwrap_or(Value::Null),
            cwd: text("cwd"),
        },
        "post-tool-use" => HookEvent::PostToolUse,
        "notification" => HookEvent::Notification { message: text("message").unwrap_or_default() },
        "stop" => HookEvent::Stop,
        "session-end" => HookEvent::SessionEnd,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_claudes_hook_input() {
        let input = json!({
            "session_id": "x", "cwd": "/w/p", "hook_event_name": "PreToolUse",
            "tool_name": "Bash", "tool_input": { "command": "ls" }
        });
        assert_eq!(
            event_from("pre-tool-use", &input),
            Some(HookEvent::PreToolUse {
                tool: "Bash".into(),
                input: json!({ "command": "ls" }),
                cwd: Some("/w/p".into())
            })
        );
        assert_eq!(
            event_from("notification", &json!({ "message": "Claude needs your permission to use Bash" })),
            Some(HookEvent::Notification { message: "Claude needs your permission to use Bash".into() })
        );
        assert_eq!(event_from("stop", &Value::Null), Some(HookEvent::Stop));
        assert_eq!(event_from("nonsense", &Value::Null), None);
    }
}
