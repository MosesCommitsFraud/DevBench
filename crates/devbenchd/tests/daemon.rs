//! Runs the real devbenchd on a private endpoint and talks to it the way the app does.

use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use devbench_proto::{
    ClientMessage, CreateSession, Event, Frame, NewSessionKind, Outcome, PROTOCOL_VERSION, Request, Response, Runner,
    ServerMessage, SessionId, SessionInfo, Status,
};
use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}
type Ws = WebSocketStream<Box<dyn Io>>;

static COUNT: AtomicU32 = AtomicU32::new(0);

struct Daemon {
    child: Child,
    endpoint: String,
    data: std::path::PathBuf,
}

impl Daemon {
    fn start() -> Daemon {
        let n = COUNT.fetch_add(1, Ordering::SeqCst);
        let tag = format!("test-{}-{n}", std::process::id());
        let data = std::env::temp_dir().join(format!("devbenchd-{tag}"));
        let _ = std::fs::remove_dir_all(&data);
        let endpoint = if cfg!(windows) {
            format!(r"\\.\pipe\devbenchd-{tag}")
        } else {
            data.join("d.sock").display().to_string()
        };
        std::fs::create_dir_all(&data).unwrap();
        seed(&data, serde_json::json!({}));
        let child = spawn(&endpoint, &data);
        Daemon { child, endpoint, data }
    }

    /// Stops the daemon and starts it again on the same data, with these pull requests on GitHub.
    fn restart(&mut self, prs: serde_json::Value) {
        self.restart_with(serde_json::json!({ "prs": prs }));
    }

    /// Stops the daemon and starts it again on the same data, with more on the in-memory GitHub
    /// (`prs`, `pulls`, `line_comments`, see devbenchd's main.rs).
    fn restart_with(&mut self, more: serde_json::Value) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        seed(&self.data, more);
        self.child = spawn(&self.endpoint, &self.data);
    }
}

/// The in-memory GitHub: one open issue, and what `more` adds.
fn seed(data: &std::path::Path, more: serde_json::Value) {
    let issue = serde_json::json!({
        "number": 7, "title": "Fix the Lögin – für alle", "body": "The login fails with umlauts.",
        "url": "https://github.com/octo/devbench-test/issues/7", "state": "OPEN", "labels": [], "assignees": []
    });
    let mut all = serde_json::json!({ "issues": [issue] });
    if let Some(more) = more.as_object() {
        for (k, v) in more {
            all[k] = v.clone();
        }
    }
    std::fs::write(data.join("issues.json"), all.to_string()).unwrap();
}

fn spawn(endpoint: &str, data: &std::path::Path) -> Child {
    Command::new(env!("CARGO_BIN_EXE_devbenchd"))
        .env("DEVBENCHD_ENDPOINT", endpoint)
        .env("DEVBENCHD_DATA", data)
        .env("DEVBENCHD_LOG", "warn")
        // The activity log goes here, not into the user's own DevBench folder.
        .env("DEVBENCH_CONFIG_DIR", data.join("config"))
        .env("DEVBENCHD_FAKE_GITHUB", data.join("issues.json"))
        .env("DEVBENCHD_OFFLINE", "1")
        .env("DEVBENCHD_SANDBOX", data.join("sandbox"))
        // Proofs take pictures of this file instead of the screen.
        .env("DEVBENCHD_FAKE_SCREEN", data.join("screen.png"))
        // A stand-in for Claude Code that keeps running and ignores its arguments.
        .env("DEVBENCHD_CLAUDE", fake_claude(data))
        // Usage reads the agents' transcripts here, never the user's own.
        .env("DEVBENCHD_AGENT_HOME", data.join("home"))
        // Agent programs are looked for here: made-up ones, never the user's own.
        .env("DEVBENCHD_PROVIDERS_PATH", data.join(".bun").join("bin"))
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("CODEX_HOME")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("devbenchd starts")
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.data);
    }
}

async fn open(endpoint: &str) -> Box<dyn Io> {
    for _ in 0..100 {
        #[cfg(windows)]
        if let Ok(p) = tokio::net::windows::named_pipe::ClientOptions::new().open(endpoint) {
            return Box::new(p);
        }
        #[cfg(unix)]
        if let Ok(s) = tokio::net::UnixStream::connect(endpoint).await {
            return Box::new(s);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("devbenchd did not open {endpoint}");
}

async fn connect_raw(endpoint: &str, protocol: u32) -> (Ws, ServerMessage) {
    let (mut ws, _) = tokio_tungstenite::client_async("ws://devbenchd/", open(endpoint).await).await.unwrap();
    send(&mut ws, &ClientMessage::Hello { protocol, client: "test".into() }).await;
    let answer = next_text(&mut ws).await;
    (ws, answer)
}

async fn connect(endpoint: &str) -> Ws {
    let (ws, answer) = connect_raw(endpoint, PROTOCOL_VERSION).await;
    assert!(matches!(answer, ServerMessage::Welcome { .. }), "{answer:?}");
    ws
}

async fn send(ws: &mut Ws, msg: &ClientMessage) {
    ws.send(Message::text(serde_json::to_string(msg).unwrap())).await.unwrap();
}

/// The next message, text or binary, within 30 seconds (CI runners can be slow under the load of many tests).
async fn next(ws: &mut Ws) -> Message {
    tokio::time::timeout(Duration::from_secs(30), ws.next()).await.expect("an answer in time").unwrap().unwrap()
}

async fn next_text(ws: &mut Ws) -> ServerMessage {
    loop {
        if let Message::Text(t) = next(ws).await {
            return serde_json::from_str(&t).unwrap();
        }
    }
}

/// Sends a request and returns its answer, skipping events and frames that come first.
async fn request(ws: &mut Ws, id: u64, request: Request) -> Outcome {
    send(ws, &ClientMessage::Request { id, request }).await;
    loop {
        if let ServerMessage::Response { id: got, outcome } = next_text(ws).await
            && got == id
        {
            return outcome;
        }
    }
}

/// Reads terminal frames of `session` until their text contains `needle`; a snapshot replaces
/// what came before. Like any terminal, it answers the program's cursor position query (ConPTY
/// asks at start and waits).
async fn read_until(ws: &mut Ws, session: SessionId, needle: &str) -> String {
    let mut seen = String::new();
    while !seen.contains(needle) {
        if let Message::Binary(b) = next(ws).await {
            match Frame::decode(&b).unwrap() {
                Frame::Snapshot { session: s, data } if s == session => seen = String::from_utf8_lossy(data).into(),
                Frame::Output { session: s, data } if s == session => {
                    if data.windows(4).any(|w| w == b"\x1b[6n") {
                        let answer = Frame::Input { session, data: b"\x1b[1;1R" }.encode();
                        ws.send(Message::binary(answer)).await.unwrap();
                    }
                    seen.push_str(&String::from_utf8_lossy(data));
                }
                _ => {}
            }
        }
    }
    seen
}

fn shell(argv_windows: &[&str], argv_unix: &[&str]) -> NewSessionKind {
    let argv = if cfg!(windows) { argv_windows } else { argv_unix };
    NewSessionKind::Shell { argv: argv.iter().map(|s| s.to_string()).collect() }
}

#[tokio::test]
async fn refuses_other_protocol_versions() {
    let d = Daemon::start();
    let (_, answer) = connect_raw(&d.endpoint, PROTOCOL_VERSION + 1).await;
    match answer {
        ServerMessage::Rejected { protocol, message } => {
            assert_eq!(protocol, PROTOCOL_VERSION);
            assert!(message.contains("newer"), "{message}");
        }
        other => panic!("{other:?}"),
    }
}

/// What the app does with a devbenchd too old to understand it: find the process behind the
/// endpoint and end it, but never a process that is not devbenchd.
#[tokio::test]
async fn an_outdated_daemon_is_found_and_ended() {
    let mut d = Daemon::start();
    let _ = connect(&d.endpoint).await;
    let endpoint = devbench_proto::endpoint::parse(&d.endpoint);
    assert_eq!(devbench_client::server_pid(&endpoint).await.unwrap(), Some(d.child.id()));
    let refused = devbench_client::daemon::stop(std::process::id()).expect_err("this test is not devbenchd");
    assert!(format!("{refused:#}").contains("is not devbenchd"), "{refused:#}");
    devbench_client::daemon::stop(d.child.id()).unwrap();
    assert!(d.child.try_wait().unwrap().is_some(), "devbenchd ended");
    assert_eq!(devbench_client::server_pid(&endpoint).await.unwrap(), None);
}

#[tokio::test]
async fn a_second_daemon_refuses_to_start() {
    let d = Daemon::start();
    let _ = connect(&d.endpoint).await; // the first one is up
    let second = spawn(&d.endpoint, &d.data.join("second")).wait_with_output().unwrap();
    assert!(!second.status.success());
    let err = String::from_utf8_lossy(&second.stderr);
    assert!(err.contains("already running"), "{err}");
}

#[tokio::test]
async fn a_second_daemon_on_another_endpoint_refuses_the_same_data_folder() {
    let d = Daemon::start();
    let _ = connect(&d.endpoint).await; // the first one is up
    let other =
        if cfg!(windows) { format!("{}-other", d.endpoint) } else { d.data.join("other.sock").display().to_string() };
    let second = spawn(&other, &d.data).wait_with_output().unwrap();
    assert!(!second.status.success());
    let err = String::from_utf8_lossy(&second.stderr);
    assert!(err.contains("already uses the data folder"), "{err}");
    // The first one goes on.
    let mut ws = connect(&d.endpoint).await;
    assert!(matches!(request(&mut ws, 1, Request::List).await, Outcome::Ok(Response::Sessions(_))));
}

#[tokio::test]
async fn a_session_outlives_its_client() {
    let d = Daemon::start();
    let cwd = std::env::temp_dir().display().to_string();
    let mut a = connect(&d.endpoint).await;
    let create = CreateSession {
        cwd,
        kind: shell(&["cmd.exe", "/k", "echo hello-devbench"], &["sh", "-c", "echo hello-devbench; exec cat"]),
        runner: Runner::Direct,
        title: Some("test".into()),
        cols: 80,
        rows: 24,
        confirmed_direct: false,
    };
    let Outcome::Ok(Response::Session(info)) = request(&mut a, 1, Request::Create(create)).await else {
        panic!("session not created")
    };
    assert_eq!(info.status, Status::Running);
    let id = info.id;

    // A new title is kept and told to every client; an empty one is refused.
    let renamed = request(&mut a, 10, Request::Rename { session: id, title: "  build server  ".into() }).await;
    assert!(matches!(&renamed, Outcome::Ok(Response::Session(i)) if i.title == "build server"), "{renamed:?}");
    assert!(matches!(request(&mut a, 11, Request::Rename { session: id, title: " ".into() }).await, Outcome::Err(_)));

    assert!(matches!(request(&mut a, 2, Request::Attach { session: id }).await, Outcome::Ok(Response::Session(_))));
    read_until(&mut a, id, "hello-devbench").await;
    let input = if cfg!(windows) { "echo second-line\r" } else { "second-line\n" };
    a.send(Message::binary(Frame::Input { session: id, data: input.as_bytes() }.encode())).await.unwrap();
    read_until(&mut a, id, "second-line").await;
    drop(a); // the window closes

    // A new client finds the session running and its screen as it was.
    let mut b = connect(&d.endpoint).await;
    let Outcome::Ok(Response::Sessions(list)) = request(&mut b, 1, Request::List).await else { panic!() };
    assert_eq!(list.iter().map(|s: &SessionInfo| (s.id, s.status)).collect::<Vec<_>>(), [(id, Status::Running)]);
    assert_eq!(list[0].title, "build server");
    assert!(matches!(request(&mut b, 2, Request::Attach { session: id }).await, Outcome::Ok(_)));
    let screen = read_until(&mut b, id, "second-line").await;
    assert!(screen.contains("hello-devbench"), "{screen:?}");

    // Running sessions cannot be removed; ended ones can.
    assert!(matches!(request(&mut b, 3, Request::Remove { session: id }).await, Outcome::Err(_)));
    let killed = request(&mut b, 4, Request::Kill { session: id }).await;
    assert!(matches!(killed, Outcome::Ok(Response::Done)), "{killed:?}");
    loop {
        if let ServerMessage::Event { event: Event::Updated(i) } = next_text(&mut b).await
            && i.id == id
            && !i.status.is_live()
        {
            break;
        }
    }
    assert!(matches!(request(&mut b, 5, Request::Remove { session: id }).await, Outcome::Ok(Response::Done)));
    let Outcome::Ok(Response::Sessions(list)) = request(&mut b, 6, Request::List).await else { panic!() };
    assert!(list.is_empty());
}

#[tokio::test]
async fn agents_without_a_sandbox_need_confirmation() {
    let d = Daemon::start();
    let mut a = connect(&d.endpoint).await;
    let create = CreateSession {
        cwd: std::env::temp_dir().display().to_string(),
        kind: NewSessionKind::Claude { prompt: None },
        runner: Runner::Direct,
        title: None,
        cols: 80,
        rows: 24,
        confirmed_direct: false,
    };
    match request(&mut a, 1, Request::Create(create)).await {
        Outcome::Err(e) => assert!(e.message.contains("Confirm"), "{}", e.message),
        other => panic!("{other:?}"),
    }
}

/// On Windows `cmd.exe`, which starts and waits whatever its arguments; elsewhere a script that
/// does the same.
fn fake_claude(data: &std::path::Path) -> std::path::PathBuf {
    if cfg!(windows) {
        return std::path::PathBuf::from(std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".into()));
    }
    let path = data.join("fake-claude");
    std::fs::create_dir_all(data).unwrap();
    std::fs::write(&path, "#!/bin/sh\nexec cat\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    path
}

/// Waits up to 20 seconds for the session's status, asking the daemon: its event may have come
/// before the answer to the request that caused it, and been skipped.
async fn wait_for_status(ws: &mut Ws, id: SessionId, want: Status) {
    let mut last = None;
    for n in 0..400 {
        let Outcome::Ok(Response::Sessions(all)) = request(ws, 1_000_000 + n, Request::List).await else { panic!() };
        last = all.into_iter().find(|s| s.id == id).map(|s| s.status);
        if last == Some(want) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("session {id} is {last:?}, not {want:?}");
}

#[tokio::test]
async fn a_claude_session_reports_its_status_and_the_guard_refuses_paths_outside() {
    let d = Daemon::start();
    // Outside the temp folder, which the guard allows as a whole.
    let project = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("guard-{}", std::process::id()));
    std::fs::create_dir_all(project.join("src")).unwrap();
    let mut a = connect(&d.endpoint).await;
    let create = CreateSession {
        cwd: project.display().to_string(),
        kind: NewSessionKind::Claude { prompt: Some("hello".into()) },
        runner: Runner::ClaudeSandbox,
        title: None,
        cols: 80,
        rows: 24,
        confirmed_direct: false,
    };
    let Outcome::Ok(Response::Session(info)) = request(&mut a, 1, Request::Create(create)).await else {
        panic!("session not created")
    };
    let id = info.id;
    let devbench_proto::SessionKind::Claude { claude_session } = &info.kind else { panic!("{info:?}") };
    assert_eq!(info.status, Status::Starting);

    // The session's settings switch attribution off and send every hook to devbenchd.
    let settings: serde_json::Value =
        serde_json::from_slice(&std::fs::read(d.data.join(format!("sessions/{id}/settings.json"))).unwrap()).unwrap();
    assert_eq!(settings["attribution"]["commit"], "");
    assert!(settings["hooks"]["PreToolUse"][0]["hooks"][0]["command"].as_str().unwrap().ends_with("hook pre-tool-use"));

    let hook = |hook| Request::Hook { session: id, hook };
    use devbench_proto::{HookEvent, HookVerdict};
    let pre = |tool: &str, input: serde_json::Value| HookEvent::PreToolUse { tool: tool.into(), input, cwd: None };

    assert!(matches!(request(&mut a, 2, hook(HookEvent::SessionStart)).await, Outcome::Ok(Response::Hook(None))));
    wait_for_status(&mut a, id, Status::Done).await;
    request(&mut a, 3, hook(HookEvent::UserPromptSubmit)).await;
    wait_for_status(&mut a, id, Status::Working).await;

    let inside = request(&mut a, 4, hook(pre("Edit", serde_json::json!({ "file_path": "src/main.rs" })))).await;
    assert!(matches!(inside, Outcome::Ok(Response::Hook(None))), "{inside:?}");
    let outside = request(&mut a, 5, hook(pre("Bash", serde_json::json!({ "command": "rm -rf ../elsewhere" })))).await;
    let Outcome::Ok(Response::Hook(Some(HookVerdict::Deny { reason }))) = outside else { panic!("{outside:?}") };
    assert!(reason.contains("outside this session's folder"), "{reason}");
    let log = std::fs::read_to_string(d.data.join("config/activity.log")).unwrap();
    assert!(log.contains("guard: Bash") && log.contains("rm -rf ../elsewhere"), "{log}");

    request(&mut a, 6, hook(HookEvent::Notification { message: "Claude needs your permission".into() })).await;
    wait_for_status(&mut a, id, Status::Waiting).await;
    request(&mut a, 7, hook(HookEvent::Stop)).await;
    wait_for_status(&mut a, id, Status::Done).await;

    // Ended, a Claude session can continue where it left off, with the same Claude session.
    request(&mut a, 8, Request::Kill { session: id }).await;
    wait_for_status(&mut a, id, Status::Resumable).await;
    let Outcome::Ok(Response::Session(resumed)) = request(&mut a, 9, Request::Resume { session: id }).await else {
        panic!("not resumed")
    };
    assert_eq!(resumed.status, Status::Starting);
    assert_eq!(resumed.kind, devbench_proto::SessionKind::Claude { claude_session: claude_session.clone() });
    request(&mut a, 10, Request::Kill { session: id }).await;
    wait_for_status(&mut a, id, Status::Resumable).await;
    let _ = std::fs::remove_dir_all(&project);
}

#[tokio::test]
async fn two_clients_see_the_same_session_and_both_can_type() {
    let d = Daemon::start();
    let mut a = connect(&d.endpoint).await;
    let mut b = connect(&d.endpoint).await;
    let create = CreateSession {
        cwd: std::env::temp_dir().display().to_string(),
        kind: shell(&["cmd.exe", "/k", "echo ready"], &["sh", "-c", "echo ready; exec cat"]),
        runner: Runner::Direct,
        title: None,
        cols: 80,
        rows: 24,
        confirmed_direct: false,
    };
    let Outcome::Ok(Response::Session(info)) = request(&mut a, 1, Request::Create(create)).await else { panic!() };
    let id = info.id;
    request(&mut a, 2, Request::Attach { session: id }).await;
    read_until(&mut a, id, "ready").await;
    request(&mut b, 1, Request::Attach { session: id }).await;
    read_until(&mut b, id, "ready").await;
    let line = |who: &str| if cfg!(windows) { format!("echo from-{who}\r") } else { format!("from-{who}\n") };
    a.send(Message::binary(Frame::Input { session: id, data: line("a").as_bytes() }.encode())).await.unwrap();
    read_until(&mut a, id, "from-a").await;
    read_until(&mut b, id, "from-a").await;
    b.send(Message::binary(Frame::Input { session: id, data: line("b").as_bytes() }.encode())).await.unwrap();
    read_until(&mut b, id, "from-b").await;
    read_until(&mut a, id, "from-b").await;
}

/// The daemon's resident memory in MB.
fn memory_mb(pid: u32) -> f64 {
    if cfg!(windows) {
        let out =
            Command::new("tasklist").args(["/fi", &format!("PID eq {pid}"), "/fo", "csv", "/nh"]).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        let kb: String = text.rsplit(",\"").next().unwrap_or("").chars().filter(char::is_ascii_digit).collect();
        kb.parse::<f64>().unwrap() / 1024.0
    } else {
        let status = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
        let line = status.lines().find(|l| l.starts_with("VmRSS:")).unwrap();
        line.split_whitespace().nth(1).unwrap().parse::<f64>().unwrap() / 1024.0
    }
}

/// 100,000 lines of output: the daemon keeps up and stays well under 200 MB. Slow through
/// ConPTY, so not part of every CI run: `cargo test -p devbenchd --test daemon -- --ignored`.
#[tokio::test]
#[ignore]
async fn a_hundred_thousand_lines() {
    let d = Daemon::start();
    let mut a = connect(&d.endpoint).await;
    let create = CreateSession {
        cwd: std::env::temp_dir().display().to_string(),
        kind: shell(
            &["powershell.exe", "-NoProfile", "-Command", "1..100000 | ForEach-Object { \"line $_\" }; 'all-done'"],
            &["sh", "-c", "seq 1 100000 | sed 's/^/line /'; echo all-done; exec cat"],
        ),
        runner: Runner::Direct,
        title: None,
        cols: 120,
        rows: 40,
        confirmed_direct: false,
    };
    let Outcome::Ok(Response::Session(info)) = request(&mut a, 1, Request::Create(create)).await else { panic!() };
    let started = std::time::Instant::now();
    request(&mut a, 2, Request::Attach { session: info.id }).await;
    // The output may end before attach; a snapshot then holds the end.
    tokio::time::timeout(Duration::from_secs(300), read_until(&mut a, info.id, "all-done"))
        .await
        .expect("done within five minutes");
    let mb = memory_mb(d.child.id());
    eprintln!("100,000 lines in {:.1} s, devbenchd at {mb:.0} MB", started.elapsed().as_secs_f64());
    assert!(mb < 200.0, "{mb} MB");
}

#[tokio::test]
async fn repositories_are_added_once_and_read_with_their_project() {
    let d = Daemon::start();
    // Outside the temp folder like a real project; with a GitHub origin that is never contacted.
    let repo = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("repo test {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&repo);
    std::fs::create_dir_all(repo.join("src")).unwrap();
    let git = |args: &[&str]| assert!(Command::new("git").current_dir(&repo).args(args).status().unwrap().success());
    git(&["init", "--quiet", "-b", "main"]);
    git(&["remote", "add", "origin", "https://github.com/octo/devbench-test.git"]);
    std::fs::write(repo.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();

    let mut a = connect(&d.endpoint).await;
    let source = repo.join("src").display().to_string(); // any folder inside the repository
    let Outcome::Ok(Response::Repo(info)) = request(&mut a, 1, Request::RepoAdd { source: source.clone() }).await
    else {
        panic!("not added")
    };
    assert_eq!(info.github.as_deref(), Some("octo/devbench-test"));
    assert!(!info.has_project_file);
    let Outcome::Ok(Response::Repo(again)) = request(&mut a, 2, Request::RepoAdd { source }).await else { panic!() };
    assert_eq!(again.id, info.id, "the same repository is added once");

    let Outcome::Ok(Response::Project(p)) = request(&mut a, 3, Request::RepoProject { repo: info.id }).await else {
        panic!()
    };
    assert_eq!(p.base, "main");
    assert!(p.checks.iter().any(|c| c == "cargo test"), "{:?}", p.checks);
    let Outcome::Ok(Response::Issues(issues)) = request(&mut a, 4, Request::RepoIssues { repo: info.id }).await else {
        panic!()
    };
    assert_eq!(issues.iter().map(|i| i.number).collect::<Vec<_>>(), [7], "the one issue the test GitHub holds");

    let wrong = request(&mut a, 5, Request::RepoAdd { source: "not a folder or slug".into() }).await;
    assert!(matches!(wrong, Outcome::Err(_)), "{wrong:?}");

    assert!(matches!(request(&mut a, 6, Request::RepoRemove { repo: info.id }).await, Outcome::Ok(Response::Done)));
    let Outcome::Ok(Response::Repos(list)) = request(&mut a, 7, Request::RepoList).await else { panic!() };
    assert!(list.is_empty());
    let _ = std::fs::remove_dir_all(&repo);
}

/// A repository with one commit on master, an origin on GitHub that is never contacted (the
/// daemon runs offline) and a project file: a web app on port 3000, a linked local file and a
/// setup line.
fn lane_repo(name: &str) -> std::path::PathBuf {
    lane_repo_with(name, "")
}

/// [`lane_repo`] with more lines for its project file.
fn lane_repo_with(name: &str, more: &str) -> std::path::PathBuf {
    let repo = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name} {}", std::process::id()));
    let _ = std::fs::remove_dir_all(&repo);
    std::fs::create_dir_all(repo.join(".devbench")).unwrap();
    let git = |args: &[&str]| {
        assert!(Command::new("git").current_dir(&repo).args(args).status().unwrap().success(), "{args:?}")
    };
    git(&["init", "--quiet", "-b", "master"]);
    git(&["config", "user.name", "Test"]);
    git(&["config", "user.email", "test@example.com"]);
    std::fs::write(
        repo.join(".devbench/project.toml"),
        format!(
            "link = [\".env.local\"]\nsetup = [\"echo setup-ran\"]\n{more}\n[[app]]\nname = \"web\"\nport = 3000\ndev = \"npm run dev -- --port {{port}}\"\n"
        ),
    )
    .unwrap();
    std::fs::write(repo.join(".gitignore"), ".env.local\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "--quiet", "-m", "first"]);
    git(&["remote", "add", "origin", "https://github.com/octo/devbench-test.git"]);
    git(&["update-ref", "refs/remotes/origin/master", "HEAD"]);
    std::fs::write(repo.join(".env.local"), "SECRET=shared\n").unwrap();
    repo
}

#[tokio::test]
async fn lanes_from_an_issue_and_a_name() {
    let d = Daemon::start();
    let repo = lane_repo("lane repo");
    let mut a = connect(&d.endpoint).await;
    let Outcome::Ok(Response::Repo(info)) =
        request(&mut a, 1, Request::RepoAdd { source: repo.display().to_string() }).await
    else {
        panic!()
    };
    let create = |from| {
        Request::LaneCreate(devbench_proto::CreateLane {
            repo: info.id,
            from,
            agent: Some(Runner::ClaudeSandbox),
            confirmed_direct: false,
            cols: 80,
            rows: 24,
        })
    };

    // From an issue: branch with its number, worktree under the sandbox root, the agent with its task.
    let started = std::time::Instant::now();
    let Outcome::Ok(Response::Lane(lane)) =
        request(&mut a, 2, create(devbench_proto::LaneFrom::Issue { number: 7 })).await
    else {
        panic!("no lane")
    };
    assert!(started.elapsed() < Duration::from_secs(30));
    assert_eq!(lane.branch, "7-fix-the-loegin-fuer-alle");
    let path = std::path::PathBuf::from(&lane.path);
    assert!(path.starts_with(d.data.join("sandbox")), "{}", lane.path);
    assert!(path.join(".devbench/project.toml").is_file());
    assert_eq!(
        std::fs::read_to_string(path.join(".env.local")).unwrap(),
        "SECRET=shared\n",
        "linked from the main checkout"
    );
    assert_eq!(lane.ports, [devbench_proto::AppPort { app: "web".into(), port: 3010 }]);
    let agent = lane.session.expect("an agent");
    let rules = std::fs::read_to_string(d.data.join(format!("sessions/{agent}/system.md"))).unwrap();
    assert!(rules.contains("Closes #7") && rules.contains("web on port 3010"), "{rules}");
    assert!(lane.setup_session.is_some(), "the project has a setup line");
    let Outcome::Ok(Response::Sessions(sessions)) = request(&mut a, 3, Request::List).await else { panic!() };
    assert!(sessions.iter().any(|s| s.id == agent && s.lane == Some(lane.id) && s.cwd == lane.path));

    // The same issue again: the lane it has.
    let Outcome::Ok(Response::Lane(again)) =
        request(&mut a, 4, create(devbench_proto::LaneFrom::Issue { number: 7 })).await
    else {
        panic!()
    };
    assert_eq!(again.id, lane.id);

    // A free lane next to it: its own branch and the next ports.
    let free = Request::LaneCreate(devbench_proto::CreateLane {
        repo: info.id,
        from: devbench_proto::LaneFrom::Free { name: "Try things".into() },
        agent: None,
        confirmed_direct: false,
        cols: 80,
        rows: 24,
    });
    let Outcome::Ok(Response::Lane(other)) = request(&mut a, 5, free).await else { panic!() };
    assert_eq!(other.branch, "try-things");
    assert_eq!(other.ports[0].port, 3020);
    assert!(other.session.is_none());

    // An agent's attribution line is dropped from commits by the hook.
    let git = |dir: &std::path::Path, args: &[&str]| {
        let out = Command::new("git").current_dir(dir).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    std::fs::write(path.join("fix.txt"), "fixed\n").unwrap();
    git(&path, &["add", "fix.txt"]);
    git(&path, &["commit", "--quiet", "-m", "Fix it", "-m", "Co-Authored-By: Claude <noreply@anthropic.com>"]);
    let message = git(&path, &["log", "-1", "--format=%B"]);
    assert!(message.contains("Fix it") && !message.to_lowercase().contains("co-authored"), "{message:?}");

    // Both lanes in the list; the first one is ahead with a commit on no remote.
    let Outcome::Ok(Response::Lanes(lanes)) = request(&mut a, 6, Request::LaneList).await else { panic!() };
    let first = lanes.iter().find(|l| l.lane.id == lane.id).unwrap();
    assert_eq!((first.ahead, first.unpushed), (1, 1));

    // A lane that would lose work is kept; a clean one goes with its branch.
    let refused = request(&mut a, 7, Request::LaneRemove { lane: lane.id, force: false }).await;
    let Outcome::Err(e) = refused else { panic!("{refused:?}") };
    assert!(e.message.contains("commits that are on no remote"), "{}", e.message);
    assert!(matches!(request(&mut a, 8, Request::LaneRemove { lane: other.id, force: false }).await, Outcome::Ok(_)));
    assert!(!std::path::Path::new(&other.path).exists());
    assert!(git(&repo, &["branch", "--list", "try-things"]).trim().is_empty(), "its branch is gone");
    let forced = request(&mut a, 9, Request::LaneRemove { lane: lane.id, force: true }).await;
    assert!(matches!(forced, Outcome::Ok(_)), "{forced:?}");
    assert!(!git(&repo, &["branch", "--list", &lane.branch]).trim().is_empty(), "unpushed commits stay on the branch");
    let _ = std::fs::remove_dir_all(&repo);
}

/// Calls tools of `devbenchd mcp` as Claude would, for the session `session`; returns each
/// answer's text.
fn mcp_calls(d: &Daemon, session: SessionId, calls: &[(&str, serde_json::Value)]) -> Vec<String> {
    use std::io::{BufRead, BufReader, Write};
    let mut child = Command::new(env!("CARGO_BIN_EXE_devbenchd"))
        .arg("mcp")
        .env("DEVBENCHD_ENDPOINT", &d.endpoint)
        .env("DEVBENCH_SESSION", session.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut send = |v: serde_json::Value| writeln!(stdin, "{v}").unwrap();
    send(serde_json::json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
        "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "0"}}}));
    let _ = lines.next();
    send(serde_json::json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
    let mut answers = Vec::new();
    for (i, (name, args)) in calls.iter().enumerate() {
        send(
            serde_json::json!({"jsonrpc": "2.0", "id": i + 1, "method": "tools/call", "params": {"name": name, "arguments": args}}),
        );
        let line = lines.next().expect("an answer").unwrap();
        let v: serde_json::Value = serde_json::from_str(&line).unwrap();
        answers.push(v["result"]["content"][0]["text"].as_str().unwrap_or(&line).to_string());
    }
    drop(send);
    let _ = child.kill();
    let _ = child.wait();
    answers
}

fn describe(repo: devbench_proto::RepoId, text: &str) -> Request {
    Request::LaneCreate(devbench_proto::CreateLane {
        repo,
        from: devbench_proto::LaneFrom::Describe { text: text.into() },
        agent: Some(Runner::ClaudeSandbox),
        confirmed_direct: false,
        cols: 80,
        rows: 24,
    })
}

#[tokio::test]
async fn a_described_lane_files_its_ticket_at_once_through_the_agents_tool() {
    let d = Daemon::start();
    let repo =
        lane_repo_with("ticket now", "\n[ticket]\ncreate = \"now\"\nreview = false\nlabels = [\"devbench-test\"]\n");
    let mut a = connect(&d.endpoint).await;
    let Outcome::Ok(Response::Repo(info)) =
        request(&mut a, 1, Request::RepoAdd { source: repo.display().to_string() }).await
    else {
        panic!()
    };
    let text = "Make the export remember its folder\nIt forgets it after a restart.";
    let Outcome::Ok(Response::Lane(lane)) = request(&mut a, 2, describe(info.id, text)).await else { panic!() };
    assert_eq!((lane.branch.as_str(), lane.issue), ("make-the-export-remember-its-folder", None));
    let agent = lane.session.unwrap();
    let mcp = std::fs::read_to_string(d.data.join(format!("sessions/{agent}/mcp.json"))).unwrap();
    assert!(mcp.contains("devbench-lane"), "{mcp}");

    let ticket = serde_json::json!({
        "title": "Remember the export folder", "goal": "The export dialog opens in the folder used last time.",
        "done_when": ["The folder survives a restart", "A test covers it"] });
    let answers = mcp_calls(&d, agent, &[("lane_info", serde_json::json!({})), ("ticket_create", ticket)]);
    assert!(answers[0].contains("make-the-export-remember-its-folder"), "{}", answers[0]);
    assert!(answers[1].starts_with("Filed as issue #2"), "{}", answers[1]);

    let Outcome::Ok(Response::Lanes(lanes)) = request(&mut a, 3, Request::LaneList).await else { panic!() };
    let filed = &lanes.iter().find(|l| l.lane.id == lane.id).unwrap().lane;
    assert_eq!(filed.issue, Some(2));
    assert_eq!(filed.branch, "2-make-the-export-remember-its-folder");
    assert_eq!(filed.title, "Remember the export folder");
    let branch = Command::new("git").current_dir(&lane.path).args(["branch", "--show-current"]).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&branch.stdout).trim(), "2-make-the-export-remember-its-folder");
    let _ = std::fs::remove_dir_all(&repo);
}

#[tokio::test]
async fn a_reviewed_ticket_becomes_an_issue_before_the_pull_request() {
    let d = Daemon::start();
    let repo = lane_repo_with("ticket pr", "\n[ticket]\ncreate = \"pr\"\nreview = true\n");
    let mut a = connect(&d.endpoint).await;
    let Outcome::Ok(Response::Repo(info)) =
        request(&mut a, 1, Request::RepoAdd { source: repo.display().to_string() }).await
    else {
        panic!()
    };
    let Outcome::Ok(Response::Lane(lane)) = request(&mut a, 2, describe(info.id, "Tidy up the logs")).await else {
        panic!()
    };
    let s = lane.session.unwrap();
    let bash = |command: &str| Request::Hook {
        session: s,
        hook: devbench_proto::HookEvent::PreToolUse {
            tool: "Bash".into(),
            input: serde_json::json!({ "command": command }),
            cwd: None,
        },
    };
    let deny = |o: Outcome| match o {
        Outcome::Ok(Response::Hook(Some(devbench_proto::HookVerdict::Deny { reason }))) => reason,
        other => panic!("not refused: {other:?}"),
    };

    // No ticket: no pull request.
    assert!(deny(request(&mut a, 3, bash("gh pr create --fill")).await).contains("no ticket yet"));

    let brief = devbench_proto::Brief {
        title: "Tidy logs".into(),
        goal: "Fewer lines.".into(),
        done_when: vec!["Quiet".into()],
    };
    let Outcome::Ok(Response::Message(m)) = request(&mut a, 4, Request::LaneTicket { session: s, brief }).await else {
        panic!()
    };
    assert!(m.contains("waits for the user's review"), "{m}");
    // Pushing is fine before the ticket under the "pr" rule; the pull request waits for the review.
    assert!(matches!(request(&mut a, 5, bash("git push -u origin HEAD")).await, Outcome::Ok(Response::Hook(None))));
    assert!(deny(request(&mut a, 6, bash("gh pr create --fill")).await).contains("review"));

    let edited = devbench_proto::Brief {
        title: "Tidy up the logs".into(),
        goal: "Fewer lines.".into(),
        done_when: vec!["Quiet".into()],
    };
    let review = Request::LaneReview { lane: lane.id, approve: true, brief: Some(edited) };
    let Outcome::Ok(Response::Lane(accepted)) = request(&mut a, 7, review).await else { panic!() };
    assert!(accepted.brief_approved && accepted.issue.is_none());

    // Now the pull request files the issue, and the agent is told to name it.
    let reason = deny(request(&mut a, 8, bash("gh pr create --fill")).await);
    assert!(reason.contains("is now issue #2") && reason.contains("Closes #2"), "{reason}");
    assert!(matches!(
        request(&mut a, 9, bash("gh pr create --title 'Tidy up the logs' --body 'Closes #2'")).await,
        Outcome::Ok(Response::Hook(None))
    ));
    let Outcome::Ok(Response::Lanes(lanes)) = request(&mut a, 10, Request::LaneList).await else { panic!() };
    let filed = &lanes[0].lane;
    assert_eq!((filed.issue, filed.title.as_str()), (Some(2), "Tidy up the logs"));
    assert!(filed.branch.starts_with("2-"), "{}", filed.branch);
    let _ = std::fs::remove_dir_all(&repo);
}

fn git_in(dir: &str, args: &[&str]) -> String {
    let out = Command::new("git").current_dir(dir).args(args).output().unwrap();
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn pr(branch: &str, number: u64, state: &str, head: &str) -> serde_json::Value {
    serde_json::json!({ "branch": branch, "pr": {
        "number": number, "url": format!("https://github.com/octo/devbench-test/pull/{number}"), "title": branch,
        "state": state, "isDraft": false, "headRefOid": head,
        "statusCheckRollup": [{ "name": "build", "status": "COMPLETED", "conclusion": "SUCCESS" },
                              { "name": "lint", "status": "IN_PROGRESS" }] } })
}

#[tokio::test]
async fn merged_lanes_go_unless_something_would_be_lost_and_a_lane_can_take_an_issue() {
    let mut d = Daemon::start();
    let repo = lane_repo("merged lanes");
    let mut a = connect(&d.endpoint).await;
    let Outcome::Ok(Response::Repo(info)) =
        request(&mut a, 1, Request::RepoAdd { source: repo.display().to_string() }).await
    else {
        panic!()
    };
    let mut lanes = Vec::new();
    for (i, from) in [
        devbench_proto::LaneFrom::Issue { number: 7 },
        devbench_proto::LaneFrom::Free { name: "Keep me".into() },
        devbench_proto::LaneFrom::Free { name: "Not merged".into() },
        devbench_proto::LaneFrom::Free { name: "Later work".into() },
    ]
    .into_iter()
    .enumerate()
    {
        let create = devbench_proto::CreateLane {
            repo: info.id,
            from,
            agent: None,
            confirmed_direct: false,
            cols: 80,
            rows: 24,
        };
        let Outcome::Ok(Response::Lane(l)) = request(&mut a, 10 + i as u64, Request::LaneCreate(create)).await else {
            panic!()
        };
        lanes.push(l);
    }
    let [done, keep, open, later] = &lanes[..] else { panic!() };
    // Merged with its one commit; GitHub deleted the remote branch, as it does.
    git_in(&done.path, &["commit", "--quiet", "--allow-empty", "-m", "the fix"]);
    let done_head = git_in(&done.path, &["rev-parse", "HEAD"]);
    std::fs::write(std::path::Path::new(&keep.path).join("notes.txt"), "not committed").unwrap();
    let keep_head = git_in(&keep.path, &["rev-parse", "HEAD"]);
    // Merged, but a commit came after the pull request.
    git_in(&later.path, &["commit", "--quiet", "--allow-empty", "-m", "merged part"]);
    let later_head = git_in(&later.path, &["rev-parse", "HEAD"]);
    git_in(&later.path, &["commit", "--quiet", "--allow-empty", "-m", "after the merge"]);
    drop(a);

    d.restart(serde_json::json!([
        pr(&done.branch, 40, "MERGED", &done_head),
        pr(&keep.branch, 41, "MERGED", &keep_head),
        pr(&open.branch, 42, "OPEN", "0000000000000000000000000000000000000000"),
        pr(&later.branch, 43, "MERGED", &later_head),
    ]));
    let mut a = connect(&d.endpoint).await;
    let Outcome::Ok(Response::Cleanup(cleanup)) = request(&mut a, 20, Request::LaneRemoveMerged).await else {
        panic!()
    };
    let kept = |id| cleanup.iter().find(|c| c.lane == id).map(|c| c.kept.clone());
    assert_eq!(kept(done.id), Some(None), "{cleanup:?}");
    assert!(kept(keep.id).flatten().unwrap().contains("1 new files"), "{cleanup:?}");
    assert!(kept(later.id).flatten().unwrap().contains("1 commits"), "{cleanup:?}");
    assert_eq!(kept(open.id), None, "an open pull request is not touched");
    assert!(!std::path::Path::new(&done.path).exists());
    assert_eq!(git_in(&repo.display().to_string(), &["branch", "--list", &done.branch]), "");

    // The overview has each lane's pull request and checks.
    let Outcome::Ok(Response::Lanes(left)) = request(&mut a, 21, Request::LaneList).await else { panic!() };
    assert_eq!(left.iter().map(|l| l.lane.id).collect::<Vec<_>>(), [keep.id, open.id, later.id]);
    let open_pr = left[1].lane.pr.clone().unwrap();
    assert_eq!((open_pr.number, open_pr.state), (42, devbench_proto::PrState::Open));
    assert_eq!(open_pr.checks, devbench_proto::Checks { passed: 1, failed: 0, pending: 1 });
    let cli = Command::new(env!("CARGO_BIN_EXE_devbenchd"))
        .arg("lanes")
        .env("DEVBENCHD_ENDPOINT", &d.endpoint)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&cli.stdout);
    assert!(text.contains("not-merged") && text.contains("PR #42 open, checks 1 passed 0 failed 1 running"), "{text}");

    // Issue 7 is free again: the lane without an issue takes it.
    let attach = Request::LaneAttach { lane: open.id, issue: 7 };
    let Outcome::Ok(Response::Lane(attached)) = request(&mut a, 22, attach).await else { panic!() };
    assert_eq!((attached.issue, attached.branch.as_str()), (Some(7), "7-not-merged"));
    assert_eq!(attached.title, "Fix the Lögin – für alle");
    assert_eq!(git_in(&attached.path, &["branch", "--show-current"]), "7-not-merged");
    let again = request(&mut a, 23, Request::LaneAttach { lane: keep.id, issue: 7 }).await;
    assert!(matches!(&again, Outcome::Err(e) if e.message.contains("has a lane already")), "{again:?}");
    let _ = std::fs::remove_dir_all(&repo);
}

#[tokio::test]
async fn a_rust_lane_starts_with_the_main_checkouts_target() {
    let d = Daemon::start();
    let repo = lane_repo_with("prewarm", "\n[cargo]\nprewarm = \"copy\"\n");
    std::fs::write(repo.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
    std::fs::write(repo.join(".gitignore"), ".env.local\ntarget/\n").unwrap();
    git_in(&repo.display().to_string(), &["add", "."]);
    git_in(&repo.display().to_string(), &["commit", "--quiet", "-m", "a Rust project"]);
    git_in(&repo.display().to_string(), &["update-ref", "refs/remotes/origin/master", "HEAD"]);
    std::fs::create_dir_all(repo.join("target/debug/deps")).unwrap();
    std::fs::write(repo.join("target/debug/deps/libdep.rlib"), "built once").unwrap();
    let mut a = connect(&d.endpoint).await;
    let Outcome::Ok(Response::Repo(info)) =
        request(&mut a, 1, Request::RepoAdd { source: repo.display().to_string() }).await
    else {
        panic!()
    };
    let create = devbench_proto::CreateLane {
        repo: info.id,
        from: devbench_proto::LaneFrom::Free { name: "Warm".into() },
        agent: None,
        confirmed_direct: false,
        cols: 80,
        rows: 24,
    };
    let Outcome::Ok(Response::Lane(lane)) = request(&mut a, 2, Request::LaneCreate(create)).await else { panic!() };
    let copied = std::path::Path::new(&lane.path).join("target/debug/deps/libdep.rlib");
    assert_eq!(std::fs::read_to_string(copied).unwrap(), "built once");
    let Outcome::Ok(Response::Project(p)) = request(&mut a, 3, Request::RepoProject { repo: info.id }).await else {
        panic!()
    };
    assert_eq!((p.cargo.prewarm, p.cargo.sccache), (devbench_proto::Prewarm::Copy, true));
    // Removing the lane takes its target/ along.
    let removed = request(&mut a, 4, Request::LaneRemove { lane: lane.id, force: false }).await;
    assert!(matches!(removed, Outcome::Ok(Response::Done)), "{removed:?}");
    assert!(!std::path::Path::new(&lane.path).exists());
    let _ = std::fs::remove_dir_all(&repo);
}

#[tokio::test]
async fn the_issue_tracker_lists_changes_and_links_issues() {
    use devbench_proto::{IssueDetail, IssueEdit, IssueRef, IssueStates, NewIssue};
    let d = Daemon::start();
    let repo = lane_repo("issue tracker");
    let mut a = connect(&d.endpoint).await;
    let Outcome::Ok(Response::Repo(info)) =
        request(&mut a, 1, Request::RepoAdd { source: repo.display().to_string() }).await
    else {
        panic!()
    };
    let list = |state| Request::IssueList { repo: None, state, refresh: false };
    let Outcome::Ok(Response::IssueList(open)) = request(&mut a, 2, list(IssueStates::Open)).await else { panic!() };
    assert_eq!(open.issues.iter().map(|i| i.number).collect::<Vec<_>>(), [7]);
    assert_eq!(open.login.as_deref(), Some("devbench-tester"));
    assert_eq!(open.issues[0].repo, info.id);

    let detail = |o: Outcome| match o {
        Outcome::Ok(Response::Issue(d)) => *d,
        other => panic!("{other:?}"),
    };
    let new = NewIssue {
        repo: info.id,
        title: "Export forgets its folder".into(),
        body: "Every time.".into(),
        labels: vec!["bug".into()],
        assignees: vec!["someone".into()],
    };
    let made: IssueDetail = detail(request(&mut a, 3, Request::IssueCreate(new)).await);
    let issue = IssueRef { repo: info.id, number: made.issue.number };
    assert!(made.issue.open);
    assert_eq!(
        (made.issue.author.as_str(), made.issue.assignees.as_slice()),
        ("devbench-tester", &["someone".to_string()][..])
    );

    let commented = detail(request(&mut a, 4, Request::IssueComment { issue, body: "Seen it too.".into() }).await);
    assert_eq!(commented.comments.len(), 1);
    assert_eq!(commented.comments[0].author, "devbench-tester");
    let edit = IssueEdit { add_labels: vec!["ui".into()], remove_labels: vec!["bug".into()], ..Default::default() };
    let edited = detail(request(&mut a, 5, Request::IssueEdit { issue, edit }).await);
    assert_eq!(edited.issue.labels, ["ui"]);

    // Closed, it leaves the open list at once (the list was kept, but the change forgets it).
    let closed = detail(request(&mut a, 6, Request::IssueSetOpen { issue, open: false }).await);
    assert!(!closed.issue.open);
    let Outcome::Ok(Response::IssueList(open)) = request(&mut a, 7, list(IssueStates::Open)).await else { panic!() };
    assert_eq!(open.issues.iter().map(|i| i.number).collect::<Vec<_>>(), [7]);
    let Outcome::Ok(Response::IssueList(all)) = request(&mut a, 8, list(IssueStates::All)).await else { panic!() };
    assert_eq!(all.issues[0].number, issue.number, "last changed first");
    detail(request(&mut a, 9, Request::IssueSetOpen { issue, open: true }).await);

    // Who works on issue 7: its lane with the lane's agent, and a session it was attached to.
    let create = devbench_proto::CreateLane {
        repo: info.id,
        from: devbench_proto::LaneFrom::Issue { number: 7 },
        agent: Some(Runner::ClaudeSandbox),
        confirmed_direct: false,
        cols: 80,
        rows: 24,
    };
    let Outcome::Ok(Response::Lane(lane)) = request(&mut a, 10, Request::LaneCreate(create)).await else { panic!() };
    let shell_session = CreateSession {
        cwd: std::env::temp_dir().display().to_string(),
        kind: shell(&["cmd.exe", "/k", "echo hi"], &["sh", "-c", "echo hi; exec cat"]),
        runner: Runner::Direct,
        title: None,
        cols: 80,
        rows: 24,
        confirmed_direct: false,
    };
    let Outcome::Ok(Response::Session(free)) = request(&mut a, 11, Request::Create(shell_session)).await else {
        panic!()
    };
    let seven = IssueRef { repo: info.id, number: 7 };
    let attach = |issue| Request::SessionIssue { session: free.id, issue };
    assert!(matches!(request(&mut a, 12, attach(Some(seven))).await, Outcome::Ok(Response::Done)));
    let view = detail(request(&mut a, 13, Request::IssueView { issue: seven, refresh: false }).await);
    assert_eq!(view.issue.lanes, [lane.id]);
    let mut want = vec![lane.session.unwrap(), free.id];
    want.sort_unstable();
    assert_eq!(view.issue.sessions, want);
    request(&mut a, 14, attach(None)).await;
    let view = detail(request(&mut a, 15, Request::IssueView { issue: seven, refresh: false }).await);
    assert_eq!(view.issue.sessions, [lane.session.unwrap()]);
    request(&mut a, 16, Request::Kill { session: free.id }).await;
    let _ = std::fs::remove_dir_all(&repo);
}

/// A lane repository whose pushes go to a bare repository next to it instead of GitHub.
fn ship_repo(name: &str, checks: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let repo = lane_repo_with(name, &format!("checks = {checks}\n"));
    let remote = repo.with_extension("remote.git");
    let _ = std::fs::remove_dir_all(&remote);
    git_in(&repo.display().to_string(), &["init", "--quiet", "--bare", &remote.display().to_string()]);
    git_in(&repo.display().to_string(), &["remote", "set-url", "--push", "origin", &remote.display().to_string()]);
    (repo, remote)
}

fn issue_lane(repo: devbench_proto::RepoId, agent: Option<Runner>) -> Request {
    Request::LaneCreate(devbench_proto::CreateLane {
        repo,
        from: devbench_proto::LaneFrom::Issue { number: 7 },
        agent,
        confirmed_direct: false,
        cols: 80,
        rows: 24,
    })
}

#[tokio::test]
async fn shipping_pushes_and_opens_a_draft_pull_request_once() {
    use devbench_proto::CheckResult;
    let d = Daemon::start();
    let (repo, remote) = ship_repo("ship", "[\"echo checked\"]");
    let mut a = connect(&d.endpoint).await;
    let Outcome::Ok(Response::Repo(info)) =
        request(&mut a, 1, Request::RepoAdd { source: repo.display().to_string() }).await
    else {
        panic!()
    };
    let Outcome::Ok(Response::Lane(lane)) = request(&mut a, 2, issue_lane(info.id, None)).await else { panic!() };
    let ship = Request::LaneShip { lane: lane.id };
    let refused = |o: Outcome| match o {
        Outcome::Err(e) => e.message,
        other => panic!("not refused: {other:?}"),
    };
    assert!(refused(request(&mut a, 3, ship.clone()).await).contains("nothing to ship"));

    std::fs::write(std::path::Path::new(&lane.path).join("fix.txt"), "fixed\n").unwrap();
    git_in(&lane.path, &["add", "fix.txt"]);
    git_in(&lane.path, &["commit", "-q", "-m", "Fix the login"]);
    std::fs::write(std::path::Path::new(&lane.path).join("fix.txt"), "changed again\n").unwrap();
    assert!(refused(request(&mut a, 4, ship.clone()).await).contains("not committed"));
    git_in(&lane.path, &["checkout", "--", "fix.txt"]);

    let Outcome::Ok(Response::Ship(first)) = request(&mut a, 5, ship.clone()).await else { panic!() };
    assert!(first.pushed && first.created, "{first:?}");
    assert_eq!(first.checks.checks[0].result, CheckResult::Passed);
    let pr = first.pr.clone().unwrap();
    assert!(pr.draft && pr.number == 100, "{pr:?}");
    assert!(first.message.contains("draft pull request #100 for issue #7"), "{}", first.message);
    let pushed = git_in(&remote.display().to_string(), &["log", "-1", "--format=%s", &lane.branch]);
    assert_eq!(pushed, "Fix the login");

    // Again with one more commit: pushed, the same pull request.
    git_in(&lane.path, &["commit", "-q", "--allow-empty", "-m", "Add a test"]);
    let Outcome::Ok(Response::Ship(second)) = request(&mut a, 6, ship.clone()).await else { panic!() };
    assert!(second.pushed && !second.created, "{second:?}");
    assert_eq!(second.pr.map(|p| p.number), Some(100));
    assert_eq!(git_in(&remote.display().to_string(), &["log", "-1", "--format=%s", &lane.branch]), "Add a test");
    let Outcome::Ok(Response::Lanes(lanes)) = request(&mut a, 7, Request::LaneList).await else { panic!() };
    assert_eq!(lanes[0].lane.pr.as_ref().map(|p| p.number), Some(100));
    let _ = std::fs::remove_dir_all(&repo);
    let _ = std::fs::remove_dir_all(&remote);
}

#[tokio::test]
async fn a_failing_check_stops_shipping_and_agents_cannot_merge() {
    use devbench_proto::{CheckResult, HookEvent, HookVerdict};
    let d = Daemon::start();
    let (repo, remote) = ship_repo("ship fails", "[\"echo first\", \"echo broken && exit 3\", \"echo never\"]");
    let mut a = connect(&d.endpoint).await;
    let Outcome::Ok(Response::Repo(info)) =
        request(&mut a, 1, Request::RepoAdd { source: repo.display().to_string() }).await
    else {
        panic!()
    };
    let Outcome::Ok(Response::Lane(lane)) = request(&mut a, 2, issue_lane(info.id, Some(Runner::ClaudeSandbox))).await
    else {
        panic!()
    };
    let Outcome::Ok(Response::Checks(report)) = request(&mut a, 3, Request::LaneCheck { lane: lane.id }).await else {
        panic!()
    };
    let results: Vec<_> = report.checks.iter().map(|c| c.result).collect();
    assert_eq!(results, [CheckResult::Passed, CheckResult::Failed { code: Some(3) }, CheckResult::NotRun]);
    assert!(!report.passed && report.checks[1].output.contains("broken"));

    git_in(&lane.path, &["commit", "-q", "--allow-empty", "-m", "Work"]);
    let Outcome::Ok(Response::Ship(shipped)) = request(&mut a, 4, Request::LaneShip { lane: lane.id }).await else {
        panic!()
    };
    assert!(!shipped.pushed && shipped.pr.is_none());
    assert!(shipped.message.contains("echo broken && exit 3"), "{}", shipped.message);
    let branches = git_in(&remote.display().to_string(), &["branch", "--list"]);
    assert_eq!(branches, "", "nothing pushed");

    // The agent may push its branch, but not merge, mark ready or push to the base.
    let s = lane.session.unwrap();
    let bash = |command: &str| Request::Hook {
        session: s,
        hook: HookEvent::PreToolUse {
            tool: "Bash".into(),
            input: serde_json::json!({ "command": command }),
            cwd: Some(lane.path.clone()),
        },
    };
    for (n, command) in
        ["gh pr merge 100 --squash", "gh pr ready 100", "git push origin master", "git push origin HEAD:master"]
            .into_iter()
            .enumerate()
    {
        let answer = request(&mut a, 10 + n as u64, bash(command)).await;
        assert!(matches!(answer, Outcome::Ok(Response::Hook(Some(HookVerdict::Deny { .. })))), "{command}: {answer:?}");
    }
    let own = request(&mut a, 20, bash("git push -u origin HEAD")).await;
    assert!(matches!(own, Outcome::Ok(Response::Hook(None))), "{own:?}");
    let _ = std::fs::remove_dir_all(&repo);
    let _ = std::fs::remove_dir_all(&remote);
}

#[tokio::test]
async fn sessions_show_their_changes_and_what_a_prompt_changed() {
    use devbench_proto::{ChangeKind, CommitRequest, DiffScope, HookEvent};
    let d = Daemon::start();
    let repo = lane_repo("changes");
    let mut a = connect(&d.endpoint).await;
    let free = CreateSession {
        cwd: repo.display().to_string(),
        kind: shell(&["cmd.exe", "/k", "echo hi"], &["sh", "-c", "echo hi; exec cat"]),
        runner: Runner::Direct,
        title: None,
        cols: 80,
        rows: 24,
        confirmed_direct: false,
    };
    let Outcome::Ok(Response::Session(free)) = request(&mut a, 1, Request::Create(free)).await else { panic!() };
    let Outcome::Ok(Response::Vcs(Some(st))) = request(&mut a, 2, Request::VcsState { session: free.id }).await else {
        panic!()
    };
    assert_eq!((st.branch.as_deref(), st.base.as_deref(), st.files.len()), (Some("master"), Some("master"), 0));

    // A file changes: the watcher notices, and clients hear of it.
    std::fs::write(repo.join("notes.md"), "one\ntwo\n").unwrap();
    let mut seen = None;
    for _ in 0..20 {
        if let ServerMessage::Event { event: Event::VcsUpdated(s) } = next_text(&mut a).await
            && s.session == free.id
            && !s.files.is_empty()
        {
            seen = Some(s);
            break;
        }
    }
    let seen = seen.expect("vcs.updated after a file changed");
    let f = &seen.files[0];
    assert_eq!((f.path.as_str(), f.kind, f.added), ("notes.md", ChangeKind::Untracked, Some(2)));

    // A prompt in a Claude session takes a snapshot; "last prompt" shows only what came after.
    let claude = CreateSession {
        cwd: repo.display().to_string(),
        kind: NewSessionKind::Claude { prompt: None },
        runner: Runner::ClaudeSandbox,
        title: None,
        cols: 80,
        rows: 24,
        confirmed_direct: false,
    };
    let Outcome::Ok(Response::Session(agent)) = request(&mut a, 3, Request::Create(claude)).await else { panic!() };
    let hook = |hook| Request::Hook { session: agent.id, hook };
    request(&mut a, 4, hook(HookEvent::UserPromptSubmit)).await;
    std::fs::write(repo.join("agent.rs"), "fn main() {}\n").unwrap();
    request(&mut a, 5, hook(HookEvent::Stop)).await;
    let Outcome::Ok(Response::Diff(last)) = request(&mut a, 6, diff_of(agent.id, DiffScope::LastPrompt)).await else {
        panic!()
    };
    assert_eq!(last.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["agent.rs"]);
    assert!(last.files[0].patch.contains("+fn main() {}"));
    let Outcome::Ok(Response::Diff(all)) = request(&mut a, 7, diff_of(agent.id, DiffScope::Uncommitted)).await else {
        panic!()
    };
    assert_eq!(all.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["agent.rs", "notes.md"]);

    // A commit from the app takes only the chosen file.
    let commit =
        CommitRequest { session: free.id, paths: vec!["notes.md".into()], message: "Add notes".into(), push: false };
    let Outcome::Ok(Response::Vcs(Some(after))) = request(&mut a, 8, Request::VcsCommit(commit)).await else {
        panic!()
    };
    assert_eq!(after.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["agent.rs"]);
    assert_eq!(after.ahead_base, 1);
    let log = Command::new("git").current_dir(&repo).args(["log", "-1", "--format=%s"]).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&log.stdout).trim(), "Add notes");

    for (n, s) in [(9, free.id), (10, agent.id)] {
        request(&mut a, n, Request::Kill { session: s }).await;
    }
    let _ = std::fs::remove_dir_all(&repo);
}

fn diff_of(session: SessionId, scope: devbench_proto::DiffScope) -> Request {
    Request::VcsDiff { session, scope, ignore_whitespace: false }
}

/// A pull request as `gh pr view --json` gives it, for the in-memory GitHub.
fn pull(
    number: u64,
    author: &str,
    head: &str,
    draft: bool,
    check: (&str, &str),
    more: serde_json::Value,
) -> serde_json::Value {
    let mut p = serde_json::json!({
        "number": number, "title": format!("Pull request {number}"),
        "url": format!("https://github.com/octo/devbench-test/pull/{number}"),
        "author": { "login": author }, "isDraft": draft, "reviewDecision": "", "mergeable": "MERGEABLE",
        "mergeStateStatus": "CLEAN", "headRefName": head, "baseRefName": "master", "additions": 3, "deletions": 1,
        "updatedAt": format!("2026-11-30T10:00:{number:02}Z"), "reviewRequests": [], "labels": [], "state": "OPEN",
        "statusCheckRollup": [{ "name": "build", "status": check.0, "conclusion": check.1,
                                "detailsUrl": "https://github.com/octo/devbench-test/actions/runs/1" }],
        "body": "What it does.", "comments": [], "reviews": [],
        "commits": [{ "oid": "abc123", "messageHeadline": "Do the thing" }]
    });
    for (k, v) in more.as_object().unwrap() {
        p[k] = v.clone();
    }
    p
}

#[tokio::test]
async fn pull_requests_list_view_comment_and_merge_only_when_green() {
    use devbench_proto::{CheckState, Mergeable, PrAction, PrRef};
    let mut d = Daemon::start();
    let repo = lane_repo("pull requests");
    let mut a = connect(&d.endpoint).await;
    let Outcome::Ok(Response::Repo(info)) =
        request(&mut a, 1, Request::RepoAdd { source: repo.display().to_string() }).await
    else {
        panic!()
    };
    let free = devbench_proto::CreateLane {
        repo: info.id,
        from: devbench_proto::LaneFrom::Free { name: "Try things".into() },
        agent: None,
        confirmed_direct: false,
        cols: 80,
        rows: 24,
    };
    let Outcome::Ok(Response::Lane(lane)) = request(&mut a, 2, Request::LaneCreate(free)).await else { panic!() };
    drop(a);
    d.restart_with(serde_json::json!({
        "pulls": [
            pull(5, "devbench-tester", "try-things", true, ("COMPLETED", "SUCCESS"), serde_json::json!({})),
            pull(6, "someone-else", "their-branch", false, ("IN_PROGRESS", ""), serde_json::json!({
                "mergeable": "CONFLICTING", "mergeStateStatus": "BEHIND",
                "reviewRequests": [{ "login": "devbench-tester" }] })),
        ],
        "line_comments": [{ "pr": 5, "comment": {
            "id": 1, "body": "Why this way?", "path": "README.md", "line": 1, "user": { "login": "someone-else" } } }],
    }));
    let mut a = connect(&d.endpoint).await;

    let Outcome::Ok(Response::Prs(list)) = request(&mut a, 3, Request::PrList { repo: None, refresh: false }).await
    else {
        panic!()
    };
    assert_eq!(list.login.as_deref(), Some("devbench-tester"));
    assert_eq!(list.prs.iter().map(|p| p.number).collect::<Vec<_>>(), [6, 5], "last changed first");
    let (theirs, mine) = (&list.prs[0], &list.prs[1]);
    assert_eq!((mine.lane, mine.draft, mine.checks.passed), (Some(lane.id), true, 1));
    assert_eq!((theirs.mergeable, theirs.behind, theirs.checks.pending), (Mergeable::Conflicting, true, 1));
    assert_eq!(theirs.review_requests, ["devbench-tester"]);

    let five = PrRef { repo: info.id, number: 5 };
    let detail = |o: Outcome| match o {
        Outcome::Ok(Response::Pr(d)) => *d,
        other => panic!("{other:?}"),
    };
    let view = detail(request(&mut a, 4, Request::PrView { pr: five }).await);
    assert_eq!((view.body.as_str(), view.commits[0].subject.as_str()), ("What it does.", "Do the thing"));
    assert_eq!(view.checks[0].result, CheckState::Passed);
    assert_eq!(
        view.files.iter().map(|f| (f.path.as_str(), f.added, f.removed)).collect::<Vec<_>>(),
        [("README.md", 1, 1)]
    );
    assert_eq!(view.review_comments[0].body, "Why this way?");

    let reply = Request::PrComment { pr: five, body: "It is simpler.".into(), reply_to: Some(1) };
    let view = detail(request(&mut a, 5, reply).await);
    assert_eq!(view.review_comments.iter().map(|c| c.reply_to).collect::<Vec<_>>(), [None, Some(1)]);
    let view =
        detail(request(&mut a, 6, Request::PrComment { pr: five, body: "Ready soon.".into(), reply_to: None }).await);
    assert_eq!(view.comments[0].body, "Ready soon.");

    // Merging: not a draft, not with checks running or conflicts.
    let merge = |pr| Request::PrAction { pr, action: PrAction::SquashMerge };
    let refused = |o: Outcome| match o {
        Outcome::Err(e) => e.message,
        other => panic!("not refused: {other:?}"),
    };
    assert!(refused(request(&mut a, 7, merge(five)).await).contains("draft"));
    let six = PrRef { repo: info.id, number: 6 };
    assert!(refused(request(&mut a, 8, merge(six)).await).contains("1 still running"));
    let ready = detail(request(&mut a, 9, Request::PrAction { pr: five, action: PrAction::Ready }).await);
    assert!(!ready.pr.draft);
    detail(request(&mut a, 10, merge(five)).await);
    let Outcome::Ok(Response::Prs(list)) =
        request(&mut a, 11, Request::PrList { repo: Some(info.id), refresh: false }).await
    else {
        panic!()
    };
    assert_eq!(list.prs.iter().map(|p| p.number).collect::<Vec<_>>(), [6], "the merged one is gone");
    let _ = std::fs::remove_dir_all(&repo);
}

/// The next `pr.woke` within three seconds, if one comes.
async fn woke(ws: &mut Ws) -> Option<String> {
    loop {
        match tokio::time::timeout(Duration::from_secs(3), next_text(ws)).await {
            Ok(ServerMessage::Event { event: Event::PrWoke { reason, .. } }) => return Some(reason),
            Ok(_) => continue,
            Err(_) => return None,
        }
    }
}

#[tokio::test]
async fn a_watched_pull_request_wakes_its_agent() {
    use devbench_proto::{HookEvent, PrRef};
    let d = Daemon::start();
    let repo = lane_repo("watch");
    let mut a = connect(&d.endpoint).await;
    let mut events = connect(&d.endpoint).await;
    let Outcome::Ok(Response::Repo(info)) =
        request(&mut a, 1, Request::RepoAdd { source: repo.display().to_string() }).await
    else {
        panic!()
    };
    let Outcome::Ok(Response::Lane(lane)) = request(&mut a, 2, issue_lane(info.id, Some(Runner::ClaudeSandbox))).await
    else {
        panic!()
    };
    let agent = lane.session.unwrap();
    let hook = |hook| Request::Hook { session: agent, hook };
    request(&mut a, 3, hook(HookEvent::Stop)).await;

    // GitHub's side, changed while devbenchd runs.
    let github = |check: (&str, &str), more: serde_json::Value, lines: serde_json::Value| {
        let mut pr = pull(9, "devbench-tester", &lane.branch, true, check, more);
        pr["statusCheckRollup"][0]["detailsUrl"] = "https://github.com/octo/devbench-test/actions/runs/7/job/8".into();
        seed(&d.data, serde_json::json!({ "pulls": [pr], "line_comments": lines }));
    };
    let refresh = || Request::PrList { repo: Some(info.id), refresh: true };
    github(("IN_PROGRESS", ""), serde_json::json!({}), serde_json::json!([]));

    let no_pr = request(&mut a, 4, Request::PrWatch { session: agent, on: true, pr: None }).await;
    assert!(matches!(&no_pr, Outcome::Err(e) if e.message.contains("no pull request yet")), "{no_pr:?}");
    let nine = PrRef { repo: info.id, number: 9 };
    let Outcome::Ok(Response::Message(m)) =
        request(&mut a, 5, Request::PrWatch { session: agent, on: true, pr: Some(nine) }).await
    else {
        panic!()
    };
    assert!(m.starts_with("Watching pull request #9"), "{m}");
    let Outcome::Ok(Response::Prs(list)) = request(&mut a, 6, refresh()).await else { panic!() };
    assert_eq!(list.prs[0].watchers, [agent]);

    // A check fails: the agent is woken, with the log.
    github(("COMPLETED", "FAILURE"), serde_json::json!({}), serde_json::json!([]));
    request(&mut a, 7, refresh()).await;
    assert_eq!(woke(&mut events).await.as_deref(), Some("a check failed"));

    // Comments by others wake it three times in a row, not a fourth.
    let comment = |n: u64| {
        serde_json::json!({ "pr": 9, "comment": {
        "id": n, "body": format!("Point {n}"), "path": "src/lib.rs", "line": n, "user": { "login": "a-bot" } } })
    };
    let mut lines = Vec::new();
    for n in 1..=4u64 {
        lines.push(comment(n));
        github(("COMPLETED", "FAILURE"), serde_json::json!({}), serde_json::json!(lines));
        request(&mut a, 10 + n, refresh()).await;
        let got = woke(&mut events).await;
        assert_eq!(got.as_deref(), (n <= 3).then_some("new comments"), "comment {n}");
    }
    // The user writes in the session: comments may wake it again.
    request(&mut a, 20, hook(HookEvent::UserPromptSubmit)).await; // the last task devbenchd typed in
    request(&mut a, 21, hook(HookEvent::UserPromptSubmit)).await; // the user's own
    request(&mut a, 22, hook(HookEvent::Stop)).await;
    lines.push(comment(5));
    github(("COMPLETED", "FAILURE"), serde_json::json!({}), serde_json::json!(lines));
    request(&mut a, 23, refresh()).await;
    assert_eq!(woke(&mut events).await.as_deref(), Some("new comments"));

    // While the agent works, a conflict waits for the end of its turn.
    request(&mut a, 24, hook(HookEvent::UserPromptSubmit)).await;
    request(&mut a, 25, hook(HookEvent::UserPromptSubmit)).await;
    github(("COMPLETED", "FAILURE"), serde_json::json!({ "mergeable": "CONFLICTING" }), serde_json::json!(lines));
    request(&mut a, 26, refresh()).await;
    assert_eq!(woke(&mut events).await, None, "not while it works");
    request(&mut a, 27, hook(HookEvent::Stop)).await;
    assert_eq!(woke(&mut events).await.as_deref(), Some("a conflict with the base"));

    // Merged: the watch ends.
    github(("COMPLETED", "SUCCESS"), serde_json::json!({ "state": "MERGED" }), serde_json::json!(lines));
    let Outcome::Ok(Response::Prs(list)) = request(&mut a, 28, refresh()).await else { panic!() };
    assert!(list.prs.is_empty());
    github(("COMPLETED", "FAILURE"), serde_json::json!({}), serde_json::json!(lines));
    let Outcome::Ok(Response::Prs(list)) = request(&mut a, 29, refresh()).await else { panic!() };
    assert!(list.prs[0].watchers.is_empty(), "no longer watched");
    let _ = std::fs::remove_dir_all(&repo);
}

#[tokio::test]
async fn pull_request_work_is_handed_to_agents() {
    use devbench_proto::{HookEvent, PrRef, PrTask};
    let d = Daemon::start();
    let repo = lane_repo("hand off");
    // A pull request's branch, on the remote only.
    let r = repo.display().to_string();
    git_in(&r, &["checkout", "-q", "-b", "feature"]);
    std::fs::write(repo.join("feature.txt"), "the feature\n").unwrap();
    git_in(&r, &["add", "feature.txt"]);
    git_in(&r, &["commit", "-q", "-m", "Add the feature"]);
    git_in(&r, &["checkout", "-q", "master"]);
    git_in(&r, &["update-ref", "refs/remotes/origin/feature", "feature"]);
    git_in(&r, &["branch", "-q", "-D", "feature"]);
    seed(
        &d.data,
        serde_json::json!({
            "pulls": [pull(12, "someone-else", "feature", false, ("COMPLETED", "FAILURE"),
                serde_json::json!({ "body": "Adds the feature.\n\nCloses #7", "mergeable": "CONFLICTING" }))],
            "line_comments": [{ "pr": 12, "comment": {
                "id": 1, "body": "Name this better.", "path": "feature.txt", "line": 1, "user": { "login": "a-reviewer" } } }],
        }),
    );
    let mut a = connect(&d.endpoint).await;
    let Outcome::Ok(Response::Repo(info)) =
        request(&mut a, 1, Request::RepoAdd { source: repo.display().to_string() }).await
    else {
        panic!()
    };
    let pr = PrRef { repo: info.id, number: 12 };
    let hand = |task| Request::PrHand { pr, task, runner: Some(Runner::ClaudeSandbox) };
    let handed = |o: Outcome| match o {
        Outcome::Ok(Response::HandOff(h)) => *h,
        other => panic!("{other:?}"),
    };

    // Checkout: a lane on the pull request's branch, with its pull request and the issue it closes.
    let out = handed(request(&mut a, 2, hand(PrTask::Checkout)).await);
    let lane = out.lane.clone().unwrap();
    assert_eq!((lane.branch.as_str(), lane.issue, lane.pr.as_ref().map(|p| p.number)), ("feature", Some(7), Some(12)));
    assert!(std::path::Path::new(&lane.path).join("feature.txt").is_file());
    assert_eq!(git_in(&lane.path, &["rev-parse", "--abbrev-ref", "@{upstream}"]), "origin/feature");
    let agent = out.session.unwrap();
    assert_eq!((lane.session, out.text.as_deref()), (Some(agent), None));
    let again = handed(request(&mut a, 3, hand(PrTask::Checkout)).await);
    assert_eq!(again.lane.map(|l| l.id), Some(lane.id), "the same lane");

    // Prepared tasks for the lane's agent.
    let fix = handed(request(&mut a, 4, hand(PrTask::FixCi)).await);
    let text = fix.text.unwrap();
    assert_eq!(fix.session, Some(agent));
    assert!(text.contains("A check failed on pull request #12: build") && text.contains("lane_check"), "{text}");
    let comments = handed(request(&mut a, 5, hand(PrTask::AddressComments)).await).text.unwrap();
    assert!(comments.contains("a-reviewer on feature.txt:1: Name this better."), "{comments}");
    let conflicts = handed(request(&mut a, 6, hand(PrTask::ResolveConflicts)).await).text.unwrap();
    assert!(conflicts.contains("Merge origin/master into the branch"), "{conflicts}");

    // A question: a session of its own in the same folder, with the context.
    let q = handed(request(&mut a, 7, hand(PrTask::Question)).await);
    assert_ne!(q.session, Some(agent));
    let text = q.text.unwrap();
    assert!(
        text.contains("Adds the feature.") && text.contains("- README.md") && text.ends_with("My question: "),
        "{text}"
    );

    // The text goes into the agent's input once it is ready, and is not sent.
    let mut watch = connect(&d.endpoint).await;
    request(&mut watch, 1, Request::Attach { session: agent }).await;
    request(&mut a, 8, Request::Hook { session: agent, hook: HookEvent::Stop }).await;
    read_until(&mut watch, agent, "Merge origin/master into the branch").await;

    // Without conflicts there is nothing to hand over for them.
    seed(
        &d.data,
        serde_json::json!({ "pulls": [pull(12, "someone-else", "feature", false, ("COMPLETED", "SUCCESS"),
            serde_json::json!({ "body": "Closes #7" }))] }),
    );
    let none = request(&mut a, 9, hand(PrTask::ResolveConflicts)).await;
    assert!(matches!(&none, Outcome::Err(e) if e.message.contains("no conflicts")), "{none:?}");
    let green = request(&mut a, 10, hand(PrTask::FixCi)).await;
    assert!(matches!(&green, Outcome::Err(e) if e.message.contains("No check")), "{green:?}");
    for (n, s) in [(11, agent), (12, q.session.unwrap())] {
        request(&mut a, n, Request::Kill { session: s }).await;
    }
    let _ = std::fs::remove_dir_all(&repo);
}

/// A PNG of `w` × `h` pixels in one color.
fn png_of(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().unwrap();
    writer.write_image_data(&rgba.repeat((w * h) as usize)).unwrap();
    drop(writer);
    out
}

#[tokio::test]
async fn a_lane_proves_its_change_and_ship_wants_a_proof_of_the_latest_commit() {
    use base64::Engine;
    use devbench_proto::{IssueRef, Verdict};
    let d = Daemon::start();
    let repo = lane_repo_with(
        "proof",
        "checks = [\"echo checked\"]\n[proof]\ntarget = \"local\"\nrequired = true\nwait = 0\n",
    );
    let remote = repo.with_extension("remote.git");
    let _ = std::fs::remove_dir_all(&remote);
    git_in(&repo.display().to_string(), &["init", "--quiet", "--bare", &remote.display().to_string()]);
    git_in(&repo.display().to_string(), &["remote", "set-url", "--push", "origin", &remote.display().to_string()]);
    let mut a = connect(&d.endpoint).await;
    let Outcome::Ok(Response::Repo(info)) =
        request(&mut a, 1, Request::RepoAdd { source: repo.display().to_string() }).await
    else {
        panic!()
    };
    let Outcome::Ok(Response::Lane(lane)) = request(&mut a, 2, issue_lane(info.id, Some(Runner::ClaudeSandbox))).await
    else {
        panic!()
    };
    let session = lane.session.expect("the lane's agent");
    std::fs::write(std::path::Path::new(&lane.path).join("fix.txt"), "fixed\n").unwrap();
    git_in(&lane.path, &["add", "fix.txt"]);
    git_in(&lane.path, &["commit", "-q", "-m", "Fix the login"]);
    let ship = Request::LaneShip { lane: lane.id };
    let refused = |o: Outcome| match o {
        Outcome::Err(e) => e.message,
        other => panic!("not refused: {other:?}"),
    };
    assert!(refused(request(&mut a, 3, ship.clone()).await).contains("requires a proof"));

    // The agent proves: begin, a screenshot, the end.
    std::fs::write(d.data.join("screen.png"), png_of(40, 30, [10, 200, 30, 255])).unwrap();
    let said = mcp_calls(
        &d,
        session,
        &[
            ("proof_end", serde_json::json!({ "pass": true, "note": "early" })),
            ("proof_begin", serde_json::json!({})),
            ("proof_end", serde_json::json!({ "pass": true, "note": "nothing shown" })),
            ("proof_shot", serde_json::json!({ "label": "The login works" })),
            ("proof_end", serde_json::json!({ "pass": true, "note": "Umlauts log in." })),
        ],
    );
    assert!(said[0].contains("no proof going on"), "{said:?}");
    assert!(said[1].contains("began on this PC"), "{said:?}");
    assert!(said[2].contains("take a screenshot"), "a passing proof shows something: {said:?}");
    assert!(said[3].contains("Picture 1 of the proof: The login works"), "{said:?}");
    assert!(said[4].contains("passed, 1 pictures") && said[4].contains("issue has a comment"), "{said:?}");

    let Outcome::Ok(Response::Proofs(proofs)) = request(&mut a, 4, Request::ProofList { lane: Some(lane.id) }).await
    else {
        panic!()
    };
    let p = &proofs[0];
    assert_eq!((p.verdict, p.shots.len(), p.stale, p.posted), (Some(Verdict::Pass), 1, false, true), "{p:?}");
    assert_eq!(p.target, "local");
    let Outcome::Ok(Response::ProofImage(img)) = request(&mut a, 5, Request::ProofImage { proof: p.id, n: 1 }).await
    else {
        panic!()
    };
    let png = base64::engine::general_purpose::STANDARD.decode(&img.png_base64).unwrap();
    assert_eq!(png, png_of(40, 30, [10, 200, 30, 255]), "kept as taken");
    let issue = IssueRef { repo: info.id, number: 7 };
    let Outcome::Ok(Response::Issue(detail)) = request(&mut a, 6, Request::IssueView { issue, refresh: true }).await
    else {
        panic!()
    };
    let comment = detail.comments.iter().map(|c| c.body.clone()).find(|b| b.contains("Proof passed")).expect("told");
    assert!(comment.contains("Umlauts log in.") && !comment.contains(&lane.path), "{comment}");

    let Outcome::Ok(Response::Ship(shipped)) = request(&mut a, 7, ship.clone()).await else { panic!() };
    assert!(shipped.pushed, "{shipped:?}");

    // A newer commit makes the proof stale, and shipping waits for a new one.
    git_in(&lane.path, &["commit", "-q", "--allow-empty", "-m", "One more thing"]);
    let Outcome::Ok(Response::Proofs(proofs)) = request(&mut a, 8, Request::ProofList { lane: Some(lane.id) }).await
    else {
        panic!()
    };
    assert!(proofs[0].stale);
    assert!(refused(request(&mut a, 9, ship).await).contains("older than the latest commit"));

    // While this lane proves, another lane of the repository finds the target busy.
    let said = mcp_calls(&d, session, &[("proof_begin", serde_json::json!({}))]);
    assert!(said[0].contains("began"), "{said:?}");
    let other = devbench_proto::CreateLane {
        repo: info.id,
        from: devbench_proto::LaneFrom::Free { name: "other".into() },
        agent: Some(Runner::ClaudeSandbox),
        confirmed_direct: false,
        cols: 80,
        rows: 24,
    };
    let Outcome::Ok(Response::Lane(other)) = request(&mut a, 10, Request::LaneCreate(other)).await else { panic!() };
    let said = mcp_calls(&d, other.session.unwrap(), &[("proof_begin", serde_json::json!({}))]);
    assert!(said[0].contains("this PC is busy"), "{said:?}");
    let Outcome::Ok(Response::ProofLeases(leases)) = request(&mut a, 11, Request::ProofLeases).await else { panic!() };
    assert_eq!(leases.iter().map(|l| l.lane).collect::<Vec<_>>(), [lane.id]);
    // The user frees it; then the other lane may prove.
    request(&mut a, 12, Request::ProofRelease { target: "local".into() }).await;
    let said = mcp_calls(&d, other.session.unwrap(), &[("proof_begin", serde_json::json!({}))]);
    assert!(said[0].contains("began"), "{said:?}");
    for (n, s) in [(13, session), (14, other.session.unwrap())] {
        request(&mut a, n, Request::Kill { session: s }).await;
    }
    let _ = std::fs::remove_dir_all(&repo);
    let _ = std::fs::remove_dir_all(&remote);
}

#[tokio::test]
async fn a_proof_role_points_where_the_user_says() {
    use devbench_proto::{ProofAt, ProofPlace};
    let d = Daemon::start();
    let repo = lane_repo_with("proof role", "[proof]\ntarget = \"windows-desktop\"\n");
    let mut a = connect(&d.endpoint).await;
    let Outcome::Ok(Response::Repo(info)) =
        request(&mut a, 1, Request::RepoAdd { source: repo.display().to_string() }).await
    else {
        panic!()
    };
    let Outcome::Ok(Response::Lane(lane)) = request(&mut a, 2, issue_lane(info.id, Some(Runner::ClaudeSandbox))).await
    else {
        panic!()
    };
    let session = lane.session.unwrap();
    // The role points nowhere yet: the agent hears that the user chooses once.
    let said = mcp_calls(&d, session, &[("proof_begin", serde_json::json!({}))]);
    assert!(said[0].contains("`windows-desktop` points nowhere"), "{said:?}");

    // A machine DevBench does not know, and a snapshot for a desktop, are refused.
    let vm = ProofPlace {
        role: "windows-desktop".into(),
        at: ProofAt::Vm { machine: "nowhere".into(), vm: "win".into() },
        reset: false,
    };
    assert!(matches!(request(&mut a, 3, Request::ProofPlaceSet { place: vm }).await, Outcome::Err(_)));
    let desktop =
        ProofPlace { role: "windows-desktop".into(), at: ProofAt::Desktop { machine: "nowhere".into() }, reset: true };
    assert!(matches!(request(&mut a, 4, Request::ProofPlaceSet { place: desktop }).await, Outcome::Err(_)));

    // Pointed at this PC, the proof goes there.
    let here = ProofPlace { role: "windows-desktop".into(), at: ProofAt::Local, reset: false };
    let Outcome::Ok(Response::ProofPlaces(places)) = request(&mut a, 5, Request::ProofPlaceSet { place: here }).await
    else {
        panic!()
    };
    assert_eq!(places.len(), 1);
    let said = mcp_calls(&d, session, &[("proof_begin", serde_json::json!({}))]);
    assert!(said[0].contains("began on this PC (windows-desktop)"), "{said:?}");
    let Outcome::Ok(Response::ProofPlaces(places)) =
        request(&mut a, 6, Request::ProofPlaceRemove { role: "windows-desktop".into() }).await
    else {
        panic!()
    };
    assert!(places.is_empty());
    request(&mut a, 7, Request::Kill { session }).await;
    let _ = std::fs::remove_dir_all(&repo);
}

#[tokio::test]
async fn usage_counts_the_agents_transcripts_once_and_prices_them() {
    use devbench_proto::{UsageProvider, UsageResolution, UsageSourceStatus, UsageWindow};
    let d = Daemon::start();
    let mut ws = connect(&d.endpoint).await;
    // a repository DevBench knows: Claude worked in its checkout, Codex in a lane of it that is gone
    let source = lane_repo("usage");
    let Outcome::Ok(Response::Repo(repo)) =
        request(&mut ws, 10, Request::RepoAdd { source: source.display().to_string() }).await
    else {
        panic!("no repository")
    };
    let safe: String =
        repo.name.chars().map(|c| if c.is_alphanumeric() || "-_.".contains(c) { c } else { '-' }).collect();
    let old_lane = d.data.join("sandbox").join(safe).join("7-gone");
    // and DevBench started that Claude session
    let create = CreateSession {
        cwd: source.display().to_string(),
        kind: NewSessionKind::Claude { prompt: None },
        runner: Runner::ClaudeSandbox,
        title: None,
        cols: 80,
        rows: 24,
        confirmed_direct: false,
    };
    let Outcome::Ok(Response::Session(agent)) = request(&mut ws, 11, Request::Create(create)).await else {
        panic!("no session")
    };
    let devbench_proto::SessionKind::Claude { claude_session } = agent.kind.clone() else { panic!("not Claude") };
    let home = d.data.join("home");
    let claude = home.join(".claude").join("projects").join("some-project");
    let codex = home.join(".codex").join("sessions").join("2026").join("03").join("01");
    std::fs::create_dir_all(&claude).unwrap();
    std::fs::create_dir_all(&codex).unwrap();
    let answer = |id: &str, at: &str, output: u64| {
        serde_json::json!({
            "type": "assistant", "timestamp": at, "sessionId": claude_session, "requestId": format!("req-{id}"),
            "cwd": source.join("src").display().to_string(),
            "message": { "id": id, "model": "claude-test", "usage": { "input_tokens": 100, "cache_read_input_tokens": 1000, "output_tokens": output } }
        })
        .to_string()
    };
    // a streamed answer is written once per block, the last with all of its output
    let lines = [
        answer("m1", "2026-03-01T10:00:00Z", 5),
        answer("m1", "2026-03-01T10:00:00Z", 50),
        answer("m2", "2026-02-27T10:00:00Z", 7),
    ];
    std::fs::write(
        claude.join("a.jsonl"),
        lines.join(
            "
",
        ) + "
",
    )
    .unwrap();
    let rollout = [
        serde_json::json!({ "type": "session_meta", "timestamp": "2026-03-01T11:00:00Z", "payload": { "id": "thread-1", "cwd": old_lane.display().to_string() } }),
        serde_json::json!({ "type": "turn_context", "timestamp": "2026-03-01T11:00:01Z", "payload": { "model": "gpt-test" } }),
        serde_json::json!({ "type": "event_msg", "timestamp": "2026-03-01T11:00:05Z", "payload": { "type": "token_count", "info": {
            "last_token_usage": { "input_tokens": 30, "cached_input_tokens": 10, "output_tokens": 3, "total_tokens": 33 },
            "total_token_usage": { "input_tokens": 30, "cached_input_tokens": 10, "output_tokens": 3, "total_tokens": 33 } } } }),
    ];
    let rollout: Vec<String> = rollout.iter().map(|l| l.to_string()).collect();
    std::fs::write(
        codex.join("rollout-1.jsonl"),
        rollout.join(
            "
",
        ) + "
",
    )
    .unwrap();
    // a price table fetched just now: nothing is downloaded
    let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
    let table = serde_json::json!({ "fetchedAt": now_ms, "document": {
        "anthropic/claude-test": { "input_cost_per_token": 0.000001, "output_cost_per_token": 0.000002, "cache_read_input_token_cost": 0.0000001 }
    } });
    std::fs::write(d.data.join("usage-rates.json"), table.to_string()).unwrap();

    let window = UsageWindow {
        since_day: "2026-03-01".into(),
        until_day: "2026-03-01".into(),
        time_zone: "UTC".into(),
        resolution: UsageResolution::Day,
        since: None,
        until: None,
    };
    let Outcome::Ok(Response::Usage(usage)) =
        request(&mut ws, 1, Request::UsageSummary { window: window.clone() }).await
    else {
        panic!("no usage")
    };
    let rows: Vec<_> =
        usage.buckets.iter().map(|b| (b.day.as_str(), b.provider, b.model.as_str(), b.records)).collect();
    assert_eq!(
        rows,
        [("2026-03-01", UsageProvider::Claude, "claude-test", 1), ("2026-03-01", UsageProvider::Codex, "gpt-test", 1)]
    );
    let claude_row = &usage.buckets[0];
    assert_eq!(
        (claude_row.tokens.uncached_input, claude_row.tokens.cache_read, claude_row.tokens.output),
        (100, 1000, 50)
    );
    // 100 input at $1/M, 1000 cache reads at $0.10/M, 50 output at $2/M
    assert!((claude_row.cost_usd - 0.0003).abs() < 1e-9, "{}", claude_row.cost_usd);
    let codex_row = &usage.buckets[1];
    assert_eq!((codex_row.tokens.uncached_input, codex_row.tokens.cache_read, codex_row.unpriced_records), (20, 10, 1));
    let status: Vec<_> = usage.sources.iter().map(|s| (s.provider, s.status, s.sessions)).collect();
    assert_eq!(
        status,
        [(UsageProvider::Claude, UsageSourceStatus::Ok, 1), (UsageProvider::Codex, UsageSourceStatus::Ok, 1)]
    );

    // by session, the most expensive first, each tied to the repository its folder belongs to
    let sessions: Vec<_> = usage
        .sessions
        .iter()
        .map(|s| (s.provider, s.session.as_str(), s.records, s.repo, s.lane, s.devbench_session))
        .collect();
    assert_eq!(
        sessions,
        [
            (UsageProvider::Claude, claude_session.as_str(), 1, Some(repo.id), None, Some(agent.id)),
            (UsageProvider::Codex, "thread-1", 1, Some(repo.id), None, None),
        ]
    );
    assert_eq!(usage.sessions[0].tokens.output, 50);
    assert!((usage.sessions[0].cost_usd - 0.0003).abs() < 1e-9);

    // again: the same numbers, from what was kept
    let Outcome::Ok(Response::Usage(again)) =
        request(&mut ws, 2, Request::UsageSummary { window: window.clone() }).await
    else {
        panic!("no usage")
    };
    assert_eq!(again.buckets, usage.buckets);

    let wrong = UsageWindow { since_day: "2026-03-02".into(), ..window };
    let Outcome::Err(e) = request(&mut ws, 3, Request::UsageSummary { window: wrong }).await else {
        panic!("a backwards window")
    };
    assert!(e.message.contains("first not after the last"), "{}", e.message);
}

/// Made-up agent programs in a Bun folder: a Claude Code that is signed in and reads its version
/// from a file, a Codex that is signed out, and a `bun` whose "update" writes a newer version.
fn fake_programs(dir: &std::path::Path) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join("version.txt"), "9.1.0 (Claude Code)\n").unwrap();
    let scripts: [(&str, &str, &str); 3] = [
        (
            "claude",
            "@echo off\r\nif \"%~1\"==\"--version\" (type \"%~dp0version.txt\" & exit /b 0)\r\nif \"%~1\"==\"auth\" (echo Login method: Claude Max account& echo Email: someone@example.com& exit /b 0)\r\nexit /b 2\r\n",
            "#!/bin/sh\nd=$(dirname \"$0\")\ncase \"$1\" in\n--version) cat \"$d/version.txt\";;\nauth) echo 'Login method: Claude Max account'; echo 'Email: someone@example.com';;\n*) exit 2;;\nesac\n",
        ),
        (
            "codex",
            "@echo off\r\nif \"%~1\"==\"--version\" (echo codex-cli 0.1.0& exit /b 0)\r\necho Not logged in\r\nexit /b 1\r\n",
            "#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'codex-cli 0.1.0'; exit 0; fi\necho 'Not logged in'\nexit 1\n",
        ),
        (
            "bun",
            "@echo off\r\necho resolving packages\r\necho 9.2.0 (Claude Code)> \"%~dp0version.txt\"\r\necho installed @anthropic-ai/claude-code@9.2.0\r\n",
            "#!/bin/sh\necho 'resolving packages'\necho '9.2.0 (Claude Code)' > \"$(dirname \"$0\")/version.txt\"\necho 'installed @anthropic-ai/claude-code@9.2.0'\n",
        ),
    ];
    for (name, windows, unix) in scripts {
        if cfg!(windows) {
            std::fs::write(dir.join(format!("{name}.cmd")), windows).unwrap();
        } else {
            let path = dir.join(name);
            std::fs::write(&path, unix).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
    }
}

#[tokio::test]
async fn the_agent_programs_show_their_sign_in_and_one_updates_through_its_installer() {
    use devbench_proto::{InstallKind, ProviderId, SignInState, UpdateStatus};
    let d = Daemon::start();
    fake_programs(&d.data.join(".bun").join("bin"));
    let mut ws = connect(&d.endpoint).await;

    let Outcome::Ok(Response::Providers(all)) = request(&mut ws, 1, Request::Providers { fresh: false }).await else {
        panic!("no programs")
    };
    let ids: Vec<_> = all.iter().map(|p| p.id).collect();
    assert_eq!(ids, [ProviderId::Claude, ProviderId::Codex, ProviderId::Opencode]);
    let claude = &all[0];
    assert!(claude.installed);
    assert_eq!(claude.version.as_deref(), Some("9.1.0"));
    assert_eq!(claude.sign_in.state, SignInState::SignedIn);
    assert_eq!(claude.sign_in.method.as_deref(), Some("Claude Max account"));
    assert_eq!(claude.sign_in.email.as_deref(), Some("someone@example.com"));
    assert_eq!((claude.install.kind, claude.install.can_update), (InstallKind::Bun, true));
    assert_eq!(claude.latest, None, "offline: no newest release is looked up");
    assert!(claude.setup.is_empty());
    let codex = &all[1];
    assert_eq!((codex.installed, codex.sign_in.state), (true, SignInState::SignedOut));
    assert_eq!(codex.setup.iter().map(|s| s.command.as_str()).collect::<Vec<_>>(), ["codex login"]);
    let opencode = &all[2];
    assert!(!opencode.installed);
    assert_eq!(opencode.setup.len(), 2, "install and sign in");

    // not installed: nothing to update
    let Outcome::Err(e) = request(&mut ws, 2, Request::ProviderUpdate { provider: Some(ProviderId::Opencode) }).await
    else {
        panic!("updated what is not there")
    };
    assert!(e.message.contains("not installed"), "{}", e.message);

    // the update runs through Bun, says each line, and ends with the new version
    send(
        &mut ws,
        &ClientMessage::Request { id: 3, request: Request::ProviderUpdate { provider: Some(ProviderId::Claude) } },
    )
    .await;
    let (mut lines, mut answered, mut done) = (vec![], false, None);
    while !(answered && done.is_some()) {
        match next_text(&mut ws).await {
            ServerMessage::Response { id: 3, outcome } => {
                assert!(matches!(outcome, Outcome::Ok(Response::Providers(_))), "{outcome:?}");
                answered = true;
            }
            ServerMessage::Event { event: Event::ProviderLog { provider: ProviderId::Claude, line } } => {
                lines.push(line)
            }
            ServerMessage::Event { event: Event::ProviderUpdated(info) }
                if info.id == ProviderId::Claude
                    && !matches!(info.update.status, UpdateStatus::Queued | UpdateStatus::Running) =>
            {
                done = Some(info)
            }
            _ => {}
        }
    }
    let done = done.unwrap();
    assert_eq!(done.update.status, UpdateStatus::Succeeded, "{:?}", done.update.message);
    assert_eq!(done.version.as_deref(), Some("9.2.0"));
    assert!(lines.iter().any(|l| l == "resolving packages"), "{lines:?}");
}

#[tokio::test]
async fn a_sessions_status_line_reports_claudes_limits_and_shows_the_users_own() {
    use devbench_proto::{LimitKind, UsageProvider};
    let mut d = Daemon::start();
    let mut ws = connect(&d.endpoint).await;
    let create = CreateSession {
        cwd: std::env::temp_dir().display().to_string(),
        kind: NewSessionKind::Claude { prompt: None },
        runner: Runner::ClaudeSandbox,
        title: None,
        cols: 80,
        rows: 24,
        confirmed_direct: false,
    };
    let Outcome::Ok(Response::Session(agent)) = request(&mut ws, 1, Request::Create(create)).await else {
        panic!("no session")
    };
    let settings: serde_json::Value = serde_json::from_slice(
        &std::fs::read(d.data.join("sessions").join(agent.id.to_string()).join("settings.json")).unwrap(),
    )
    .unwrap();
    assert!(settings["statusLine"]["command"].as_str().unwrap().ends_with("statusline"), "{settings}");

    // nothing reported yet: no number, a reason
    let Outcome::Ok(Response::Limits(before)) = request(&mut ws, 2, Request::UsageLimits).await else { panic!() };
    assert_eq!(before.iter().map(|l| l.provider).collect::<Vec<_>>(), [UsageProvider::Claude, UsageProvider::Codex]);
    assert!(before.iter().all(|l| l.windows.is_empty() && l.unavailable.is_some()), "{before:?}");

    // Claude Code runs the status line with the session's state, as it does after each answer
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let state = serde_json::json!({
        "model": { "display_name": "Test" },
        "rate_limits": {
            "five_hour": { "used_percentage": 23.5, "resets_at": now + 3600 },
            "seven_day": { "used_percentage": 41.2, "resets_at": now + 86400 },
        },
    });
    let mut line = Command::new(env!("CARGO_BIN_EXE_devbenchd"))
        .arg("statusline")
        .env("DEVBENCH_SESSION", agent.id.to_string())
        .env("DEVBENCHD_ENDPOINT", &d.endpoint)
        .env("DEVBENCH_STATUSLINE", "echo line-from-the-user")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::Write;
        line.stdin.take().unwrap().write_all(state.to_string().as_bytes()).unwrap();
    }
    let out = line.wait_with_output().unwrap();
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "line-from-the-user");

    let claude_windows = |all: &[devbench_proto::ProviderLimits]| -> Vec<(LimitKind, f64)> {
        all[0].windows.iter().map(|w| (w.kind, w.used_percent)).collect()
    };
    let Outcome::Ok(Response::Limits(after)) = request(&mut ws, 3, Request::UsageLimits).await else { panic!() };
    assert_eq!(claude_windows(&after), [(LimitKind::Session, 23.5), (LimitKind::Weekly, 41.2)]);
    assert_eq!(after[0].windows[0].resets_at, Some(now + 3600));
    assert!(after[1].unavailable.as_deref().unwrap().contains("not installed"), "{:?}", after[1]);

    // the latest report outlives a restart
    drop(ws);
    d.restart(serde_json::json!([]));
    let mut ws = connect(&d.endpoint).await;
    let Outcome::Ok(Response::Limits(again)) = request(&mut ws, 4, Request::UsageLimits).await else { panic!() };
    assert_eq!(claude_windows(&again), [(LimitKind::Session, 23.5), (LimitKind::Weekly, 41.2)]);
}

#[tokio::test]
async fn a_session_starts_the_chosen_agent_model_and_effort_unless_the_user_turned_them_off() {
    use devbench_proto::{ProviderId, ProviderSettings, SessionKind};
    let d = Daemon::start();
    // a made-up Codex a terminal can start: on Windows a program (cmd.exe), elsewhere a script
    let bin = d.data.join(".bun").join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    if cfg!(windows) {
        std::fs::copy(fake_claude(&d.data), bin.join("codex.exe")).unwrap();
    } else {
        let path = bin.join("codex");
        std::fs::write(&path, "#!/bin/sh\nexec cat\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    let mut ws = connect(&d.endpoint).await;
    let agent = |provider, model: Option<&str>, effort: Option<&str>, runner, confirmed_direct| CreateSession {
        cwd: std::env::temp_dir().display().to_string(),
        kind: NewSessionKind::Agent {
            provider,
            model: model.map(str::to_string),
            effort: effort.map(str::to_string),
            prompt: Some("hi".into()),
        },
        runner,
        title: None,
        cols: 80,
        rows: 24,
        confirmed_direct,
    };
    let refused = |outcome: Outcome| match outcome {
        Outcome::Err(e) => e.message,
        other => panic!("not refused: {other:?}"),
    };

    // every program is on until the user says otherwise
    let Outcome::Ok(Response::ProviderSettings(all)) = request(&mut ws, 1, Request::ProviderSettings).await else {
        panic!()
    };
    assert!(all.iter().all(|s| s.enabled) && all.len() == 3, "{all:?}");

    // a full model name as favourite, an alias hidden
    let claude = ProviderSettings {
        provider: ProviderId::Claude,
        enabled: true,
        favorites: vec!["claude-full-name".into(), " claude-full-name ".into()],
        hidden: vec!["haiku".into()],
    };
    let Outcome::Ok(Response::ProviderSettings(saved)) =
        request(&mut ws, 2, Request::ProviderSettingsSet { settings: claude }).await
    else {
        panic!()
    };
    assert_eq!(saved[0].favorites, ["claude-full-name"], "trimmed, once");
    let Outcome::Ok(Response::Models(models)) =
        request(&mut ws, 3, Request::ProviderModels { provider: ProviderId::Claude, fresh: false }).await
    else {
        panic!()
    };
    let marks: Vec<_> = models.iter().map(|m| (m.id.as_str(), m.favorite, m.hidden)).collect();
    assert_eq!(marks[0], ("claude-full-name", true, false));
    assert!(marks.contains(&("haiku", false, true)), "{marks:?}");

    // a hidden model, an effort Claude Code does not know
    let hidden = refused(
        request(
            &mut ws,
            4,
            Request::Create(agent(ProviderId::Claude, Some("haiku"), None, Runner::ClaudeSandbox, false)),
        )
        .await,
    );
    assert!(hidden.contains("hidden"), "{hidden}");
    let effort = refused(
        request(
            &mut ws,
            5,
            Request::Create(agent(ProviderId::Claude, None, Some("turbo"), Runner::ClaudeSandbox, false)),
        )
        .await,
    );
    assert!(effort.contains("effort"), "{effort}");

    // Claude Code with a model and effort: a Claude session that keeps them for resuming
    let Outcome::Ok(Response::Session(s)) = request(
        &mut ws,
        6,
        Request::Create(agent(ProviderId::Claude, Some("opus"), Some("high"), Runner::ClaudeSandbox, false)),
    )
    .await
    else {
        panic!("no Claude session")
    };
    assert!(matches!(s.kind, SessionKind::Claude { .. }));
    let kept: serde_json::Value = serde_json::from_slice(
        &std::fs::read(d.data.join("sessions").join(s.id.to_string()).join("agent.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(kept, serde_json::json!({ "model": "opus", "effort": "high" }));

    // Codex: not in the Claude guard, and not when turned off
    let guard = refused(
        request(&mut ws, 7, Request::Create(agent(ProviderId::Codex, None, None, Runner::ClaudeSandbox, false))).await,
    );
    assert!(guard.contains("hooks"), "{guard}");
    let off = ProviderSettings { enabled: false, ..ProviderSettings::default_for(ProviderId::Codex) };
    request(&mut ws, 8, Request::ProviderSettingsSet { settings: off }).await;
    let turned_off =
        refused(request(&mut ws, 9, Request::Create(agent(ProviderId::Codex, None, None, Runner::Direct, true))).await);
    assert!(turned_off.contains("turned off"), "{turned_off}");
    request(&mut ws, 10, Request::ProviderSettingsSet { settings: ProviderSettings::default_for(ProviderId::Codex) })
        .await;

    // on again: Codex runs in the terminal with the model, the effort and the prompt
    let Outcome::Ok(Response::Session(codex)) = request(
        &mut ws,
        11,
        Request::Create(agent(ProviderId::Codex, Some("gpt-a"), Some("high"), Runner::Direct, true)),
    )
    .await
    else {
        panic!("no Codex session")
    };
    let SessionKind::Shell { argv } = &codex.kind else { panic!("not a program: {:?}", codex.kind) };
    assert_eq!(argv[1..], ["-m", "gpt-a", "-c", "model_reasoning_effort=\"high\"", "hi"]);
    assert_eq!(codex.title, "codex");
}
