//! The wire format is fixed here: a test that fails means older peers would misread the change,
//! so bump PROTOCOL_VERSION along with it.

use super::*;
use serde_json::json;

fn roundtrip<T: Serialize + for<'de> Deserialize<'de> + PartialEq + std::fmt::Debug>(
    value: &T,
    wire: serde_json::Value,
) {
    assert_eq!(serde_json::to_value(value).unwrap(), wire, "serialized form");
    let back: T = serde_json::from_value(wire).unwrap();
    assert_eq!(&back, value, "parsed back");
}

fn info(status: Status) -> SessionInfo {
    SessionInfo {
        id: 7,
        title: "claude".into(),
        cwd: "/work/demo".into(),
        kind: SessionKind::Claude { claude_session: "0b1f".into() },
        runner: Runner::ClaudeSandbox,
        status,
        cols: 120,
        rows: 40,
        created: 1_800_000_000,
        lane: None,
    }
}

#[test]
fn hello_and_welcome() {
    roundtrip(
        &ClientMessage::Hello { protocol: 1, client: "test".into() },
        json!({"type": "hello", "protocol": 1, "client": "test"}),
    );
    roundtrip(
        &ServerMessage::Welcome { protocol: 1, server: "0.5.0".into() },
        json!({"type": "welcome", "protocol": 1, "server": "0.5.0"}),
    );
}

#[test]
fn titles_are_trimmed_and_checked() {
    assert_eq!(clean_title("  Fix login  ").unwrap(), "Fix login");
    assert!(clean_title("   ").is_err());
    assert!(clean_title("two\nlines").is_err());
    assert!(clean_title(&"x".repeat(MAX_TITLE + 1)).is_err());
    assert!(clean_title(&"ü".repeat(MAX_TITLE)).is_ok());
}

#[test]
fn requests() {
    roundtrip(
        &ClientMessage::Request { id: 3, request: Request::Rename { session: 7, title: "Fix login".into() } },
        json!({"type": "request", "id": 3, "request": {"method": "session.rename", "params": {"session": 7, "title": "Fix login"}}}),
    );
    roundtrip(
        &ClientMessage::Request { id: 1, request: Request::List },
        json!({"type": "request", "id": 1, "request": {"method": "session.list"}}),
    );
    roundtrip(
        &ClientMessage::Request { id: 2, request: Request::Resize { session: 7, cols: 80, rows: 24 } },
        json!({"type": "request", "id": 2, "request": {"method": "session.resize", "params": {"session": 7, "cols": 80, "rows": 24}}}),
    );
    roundtrip(
        &Request::Create(CreateSession {
            cwd: "/work/demo".into(),
            kind: NewSessionKind::Claude { prompt: Some("hi".into()) },
            runner: Runner::ClaudeSandbox,
            title: None,
            cols: 120,
            rows: 40,
            confirmed_direct: false,
        }),
        json!({"method": "session.create", "params": {
            "cwd": "/work/demo", "kind": {"kind": "claude", "prompt": "hi"}, "runner": "claude_sandbox",
            "title": null, "cols": 120, "rows": 40, "confirmed_direct": false}}),
    );
    roundtrip(
        &Request::Hook {
            session: 7,
            hook: HookEvent::PreToolUse { tool: "Bash".into(), input: json!({"command": "ls"}), cwd: None },
        },
        json!({"method": "hook.report", "params": {"session": 7, "hook": {"hook": "pre_tool_use", "tool": "Bash", "input": {"command": "ls"}}}}),
    );
}

#[test]
fn a_list_request_parses_without_params() {
    let r: Request = serde_json::from_str(r#"{"method":"session.list"}"#).unwrap();
    assert_eq!(r, Request::List);
}

#[test]
fn optional_fields_have_defaults() {
    let c: CreateSession = serde_json::from_value(json!({
        "cwd": "/x", "kind": {"kind": "shell"}, "runner": "direct", "title": null, "cols": 80, "rows": 24}))
    .unwrap();
    assert_eq!(c.kind, NewSessionKind::Shell { argv: vec![] });
    assert!(!c.confirmed_direct);
}

#[test]
fn responses_and_events() {
    roundtrip(
        &ServerMessage::Response { id: 3, outcome: Outcome::Ok(Response::Done) },
        json!({"type": "response", "id": 3, "outcome": {"ok": {"kind": "done"}}}),
    );
    roundtrip(
        &ServerMessage::Response { id: 4, outcome: Outcome::Err(ErrorInfo { message: "no".into() }) },
        json!({"type": "response", "id": 4, "outcome": {"err": {"message": "no"}}}),
    );
    roundtrip(
        &ServerMessage::Event { event: Event::Updated(info(Status::Exited { code: Some(0) })) },
        json!({"type": "event", "event": {"event": "session.updated", "params": {
            "id": 7, "title": "claude", "cwd": "/work/demo",
            "kind": {"kind": "claude", "claude_session": "0b1f"}, "runner": "claude_sandbox",
            "status": {"state": "exited", "code": 0}, "cols": 120, "rows": 40, "created": 1_800_000_000u64}}}),
    );
    roundtrip(
        &Response::Hook(Some(HookVerdict::Deny { reason: "outside".into() })),
        json!({"kind": "hook", "value": {"decision": "deny", "reason": "outside"}}),
    );
}

#[test]
fn version_check() {
    assert_eq!(
        welcome(PROTOCOL_VERSION, "0.5.0"),
        ServerMessage::Welcome { protocol: PROTOCOL_VERSION, server: "0.5.0".into() }
    );
    match welcome(PROTOCOL_VERSION + 1, "0.5.0") {
        ServerMessage::Rejected { protocol, message } => {
            assert_eq!(protocol, PROTOCOL_VERSION);
            assert!(message.contains("the app is newer"), "{message}");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn frames() {
    for frame in [
        Frame::Output { session: 1, data: b"hello" },
        Frame::Input { session: u64::MAX, data: b"\x03" },
        Frame::Snapshot { session: 42, data: b"" },
    ] {
        let bytes = frame.encode();
        assert_eq!(bytes.len(), 9 + frame.data().len());
        assert_eq!(Frame::decode(&bytes).unwrap(), frame);
    }
    assert_eq!(Frame::decode(&[1, 2, 3]), Err(FrameError::TooShort(3)));
    assert_eq!(Frame::decode(&[9, 0, 0, 0, 0, 0, 0, 0, 0]), Err(FrameError::UnknownKind(9)));
}

#[test]
fn status_follows_hooks() {
    let prompt = HookEvent::UserPromptSubmit;
    let tool = HookEvent::PreToolUse { tool: "Edit".into(), input: json!({}), cwd: None };
    let ask = HookEvent::Notification { message: "Claude needs your permission".into() };
    assert_eq!(Status::Starting.after_hook(&HookEvent::SessionStart), Status::Done);
    assert_eq!(Status::Done.after_hook(&prompt), Status::Working);
    assert_eq!(Status::Working.after_hook(&tool), Status::Working);
    assert_eq!(Status::Working.after_hook(&ask), Status::Waiting);
    assert_eq!(Status::Waiting.after_hook(&HookEvent::PostToolUse), Status::Working);
    assert_eq!(Status::Working.after_hook(&HookEvent::Stop), Status::Done);
    assert_eq!(Status::Done.after_hook(&HookEvent::SessionEnd), Status::Done);
    // An ended session does not come back to life from a late hook.
    assert_eq!(Status::Exited { code: Some(0) }.after_hook(&prompt), Status::Exited { code: Some(0) });
    assert_eq!(Status::Resumable.after_hook(&HookEvent::Stop), Status::Resumable);
}

#[test]
fn create_rules() {
    let base = CreateSession {
        cwd: "/work".into(),
        kind: NewSessionKind::Claude { prompt: None },
        runner: Runner::ClaudeSandbox,
        title: None,
        cols: 80,
        rows: 24,
        confirmed_direct: false,
    };
    assert!(base.validate().is_ok());
    let direct = CreateSession { runner: Runner::Direct, ..base.clone() };
    assert!(direct.validate().unwrap_err().contains("Confirm"));
    assert!(CreateSession { confirmed_direct: true, ..direct }.validate().is_ok());
    let shell = CreateSession { kind: NewSessionKind::Shell { argv: vec![] }, ..base.clone() };
    assert!(shell.validate().is_err(), "the Claude sandbox is not for shells");
    assert!(CreateSession { runner: Runner::Direct, ..shell }.validate().is_ok(), "a shell needs no confirmation");
    assert!(CreateSession { cwd: " ".into(), ..base.clone() }.validate().is_err());
    assert!(CreateSession { cols: 0, ..base }.validate().is_err());
}

#[test]
fn repository_messages() {
    roundtrip(
        &Request::RepoAdd { source: "octo/repo".into() },
        json!({"method": "repo.add", "params": {"source": "octo/repo"}}),
    );
    roundtrip(&Request::RepoList, json!({"method": "repo.list"}));
    roundtrip(
        &Event::RepoAdded(RepoInfo {
            id: 3,
            name: "repo".into(),
            path: "/work/repo".into(),
            github: Some("octo/repo".into()),
            has_project_file: false,
        }),
        json!({"event": "repo.added", "params": {"id": 3, "name": "repo", "path": "/work/repo", "github": "octo/repo", "has_project_file": false}}),
    );
    let project = Project { name: "x".into(), checks: vec!["cargo test".into()], ..Project::default() };
    let wire = serde_json::to_value(Response::Project(Box::new(project.clone()))).unwrap();
    assert_eq!(wire["kind"], "project");
    assert_eq!(wire["value"]["ticket"]["create"], "now");
    assert_eq!(serde_json::from_value::<Response>(wire).unwrap(), Response::Project(Box::new(project)));
}
