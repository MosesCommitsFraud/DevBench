//! A real Claude Code session in a private devbenchd, driven the way a person would: it checks
//! the status changes and how fast they arrive, that a commit made by the agent names no agent,
//! and that an ended session continues with its history. Uses the Claude Code installed on PATH
//! and the user's own Claude account and git identity, so it is not part of CI:
//! `cargo test -p devbenchd --test real_claude -- --ignored --nocapture`

use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use devbench_client::{Connection, Incoming};
use devbench_proto::endpoint::Endpoint;
use devbench_proto::{CreateSession, Event, NewSessionKind, Request, Response, Runner, SessionId, Status};
use tokio::sync::mpsc::UnboundedReceiver;

struct Daemon {
    child: Child,
    data: std::path::PathBuf,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.data);
    }
}

fn start(endpoint: &str, data: &std::path::Path) -> Daemon {
    start_with(endpoint, data, &[])
}

fn start_with(endpoint: &str, data: &std::path::Path, env: &[(&str, std::ffi::OsString)]) -> Daemon {
    let child = Command::new(env!("CARGO_BIN_EXE_devbenchd"))
        .env("DEVBENCHD_ENDPOINT", endpoint)
        .env("DEVBENCHD_DATA", data)
        .env("DEVBENCH_CONFIG_DIR", data.join("config"))
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    Daemon { child, data: data.to_path_buf() }
}

/// Watches one session: its status events with their times, and the text of its terminal.
struct Watch {
    conn: std::sync::Arc<Connection>,
    incoming: UnboundedReceiver<Incoming>,
    id: SessionId,
    screen: String,
    status: Status,
    started: Instant,
    log: Vec<(f64, Status)>,
    /// Whether the last drawn "❯" marked a choice starting with "Yes".
    on_yes: bool,
    /// Why devbenchd woke the session for a watched pull request, once it did.
    woke: Option<String>,
}

impl Watch {
    /// Handles what arrives for up to `wait`; answers cursor queries like a terminal would.
    async fn pump(&mut self, wait: Duration) {
        let until = Instant::now() + wait;
        while let Ok(Some(msg)) =
            tokio::time::timeout(until.saturating_duration_since(Instant::now()), self.incoming.recv()).await
        {
            match msg {
                Incoming::Event(Event::Updated(i)) if i.id == self.id => {
                    if i.status != self.status {
                        let t = self.started.elapsed().as_secs_f64();
                        eprintln!("[{t:6.2}] status {:?}", i.status);
                        if !i.status.is_live() {
                            eprintln!("--- screen when it ended ---\n{}\n---", plain(&self.screen));
                        }
                        self.log.push((t, i.status));
                        self.status = i.status;
                    }
                }
                Incoming::Event(Event::PrWoke { session, reason, .. }) if session == self.id => {
                    eprintln!("[{:6.2}] woken: {reason}", self.started.elapsed().as_secs_f64());
                    self.woke = Some(reason);
                }
                Incoming::Frame { session, bytes } if session == self.id => {
                    let data = &bytes[9..];
                    if bytes[0] == 3 {
                        self.screen.clear();
                    }
                    // Like xterm.js, answer the cursor position query and nothing else. (An answer
                    // to Claude's kitty keyboard query would reach it as key presses through ConPTY.)
                    let text = String::from_utf8_lossy(data);
                    if let Some(i) = text.rfind('❯') {
                        let after = plain(&text[i..]);
                        self.on_yes = after.trim_start_matches('❯').trim_start().starts_with("Yes");
                    }
                    let has = |q: &[u8]| data.windows(q.len()).any(|w| w == q);
                    if has(b"\x1b[6n") {
                        let _ = self.conn.input(self.id, b"\x1b[1;1R");
                    }
                    self.screen.push_str(&String::from_utf8_lossy(data));
                }
                _ => {}
            }
        }
    }

    /// Waits for `status`, passing any question with Enter (the first choice: yes, trust, allow).
    async fn until(&mut self, want: Status, limit: Duration) -> f64 {
        let start = Instant::now();
        let (mut trust_seen, mut last_enter): (Option<Instant>, Option<Instant>) = (None, None);
        while self.status != want {
            assert!(
                start.elapsed() < limit,
                "no {want:?} within {limit:?}; status {:?}; log {:?}\nscreen: {}",
                self.status,
                self.log,
                plain(&self.screen)
            );
            self.pump(Duration::from_millis(300)).await;
            // The folder-trust question ("Yes, I trust this folder" is the first choice) gets an
            // Enter once it has been on screen for two seconds, and again every three seconds
            // while the session is still starting. An Enter while it is drawn gets lost.
            let asks_trust = self.status == Status::Starting && self.screen.contains("trust");
            if asks_trust && trust_seen.is_none() {
                trust_seen = Some(Instant::now());
            }
            let trust_due = trust_seen.is_some_and(|t| t.elapsed() >= Duration::from_secs(2))
                && last_enter.is_none_or(|t| t.elapsed() >= Duration::from_secs(3));
            if asks_trust && trust_due && !self.on_yes {
                // This Claude marks "No, exit" first; go down to "Yes, I trust this folder".
                self.conn.input(self.id, b"\x1b[B").unwrap();
                self.pump(Duration::from_millis(500)).await;
                continue;
            }
            if self.status == Status::Waiting || (asks_trust && trust_due) {
                last_enter = Some(Instant::now());
                eprintln!("[{:6.2}] Enter (status {:?})", self.started.elapsed().as_secs_f64(), self.status);
                self.conn.input(self.id, b"\r").unwrap();
                self.pump(Duration::from_millis(500)).await;
            }
        }
        start.elapsed().as_secs_f64()
    }

    async fn type_line(&mut self, text: &str) {
        self.conn.input(self.id, text.as_bytes()).unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        self.conn.input(self.id, b"\r").unwrap();
    }
}

fn git(repo: &std::path::Path, args: &[&str]) -> String {
    let out = Command::new("git").current_dir(repo).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn a_real_claude_session() {
    let tag = format!("real-{}", std::process::id());
    let data = std::env::temp_dir().join(format!("devbenchd-{tag}"));
    let _ = std::fs::remove_dir_all(&data);
    let endpoint_text =
        if cfg!(windows) { format!(r"\\.\pipe\devbenchd-{tag}") } else { data.join("d.sock").display().to_string() };
    let endpoint = devbench_proto::endpoint::parse(&endpoint_text);
    let mut daemon = start(&endpoint_text, &data);

    // A throwaway git repository outside the temp folder, so the guard judges it like a project.
    let repo = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(&tag);
    let _ = std::fs::remove_dir_all(&repo);
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);

    let (conn, incoming) = connect(&endpoint).await;
    let Response::Session(info) = conn
        .request(Request::Create(CreateSession {
            cwd: repo.display().to_string(),
            kind: NewSessionKind::Claude { prompt: None },
            runner: Runner::ClaudeSandbox,
            title: None,
            cols: 120,
            rows: 40,
            confirmed_direct: false,
        }))
        .await
        .unwrap()
    else {
        panic!()
    };
    conn.request(Request::Attach { session: info.id }).await.unwrap();
    let mut w = Watch {
        conn,
        incoming,
        id: info.id,
        screen: String::new(),
        status: info.status,
        started: Instant::now(),
        log: vec![],
        on_yes: false,
        woke: None,
    };

    let ready = w.until(Status::Done, Duration::from_secs(90)).await;
    eprintln!("Claude ready after {ready:.1} s");
    tokio::time::sleep(Duration::from_secs(2)).await;

    let sent = Instant::now();
    w.type_line(
        "Create a file hello.txt containing the word hello, then run: git add hello.txt && git commit -m \"add hello\". Do nothing else.",
    )
    .await;
    while w.status != Status::Working {
        assert!(sent.elapsed() < Duration::from_secs(10), "not working 10 s after the prompt; log {:?}", w.log);
        w.pump(Duration::from_millis(50)).await;
    }
    let to_working = sent.elapsed().as_secs_f64();
    let done = w.until(Status::Done, Duration::from_secs(240)).await;
    eprintln!("prompt → working in {to_working:.2} s, then done after {done:.1} s");
    eprintln!("status log (s since start): {:?}", w.log);
    assert!(to_working < 1.0, "working after {to_working:.2} s");
    // "Waiting for you": a permission question when the user's settings ask one, else Claude's
    // notification after 60 s of an idle prompt. Both arrive through the Notification hook.
    if !w.log.iter().any(|(_, s)| *s == Status::Waiting) {
        let idle = Instant::now();
        while w.status != Status::Waiting {
            assert!(idle.elapsed() < Duration::from_secs(90), "no waiting reported: {:?}", w.log);
            w.pump(Duration::from_millis(200)).await;
        }
        eprintln!("waiting for you after {:.1} s idle (Claude's idle notification)", idle.elapsed().as_secs_f64());
    }

    let message = git(&repo, &["log", "-1", "--format=%an%n%B"]);
    eprintln!("commit:\n{message}");
    let lower = message.to_lowercase();
    assert!(lower.contains("add hello"), "{message}");
    assert!(
        !lower.contains("co-authored-by") && !lower.contains("generated with") && !lower.contains("claude"),
        "{message}"
    );

    // The daemon stops (as at shutdown); the session can continue with its history.
    drop(w);
    let _ = daemon.child.kill();
    let _ = daemon.child.wait();
    let keep = std::mem::replace(&mut daemon.data, std::path::PathBuf::new());
    daemon = start(&endpoint_text, &keep);
    daemon.data = keep;
    let (conn, incoming) = connect(&endpoint).await;
    let Response::Sessions(list) = conn.request(Request::List).await.unwrap() else { panic!() };
    assert_eq!(list[0].status, Status::Resumable, "{list:?}");
    conn.request(Request::Resume { session: info.id }).await.unwrap();
    conn.request(Request::Attach { session: info.id }).await.unwrap();
    let mut w = Watch {
        conn,
        incoming,
        id: info.id,
        screen: String::new(),
        status: Status::Starting,
        started: Instant::now(),
        log: vec![],
        on_yes: false,
        woke: None,
    };
    let resumed = w.until(Status::Done, Duration::from_secs(90)).await;
    w.pump(Duration::from_secs(3)).await;
    eprintln!("resumed after {resumed:.1} s; history shown: {}", w.screen.contains("hello.txt"));
    assert!(w.screen.contains("hello.txt"), "the old conversation is not on screen");
    w.conn.request(Request::Kill { session: info.id }).await.unwrap();
    w.pump(Duration::from_secs(2)).await;
    drop(w);
    drop(daemon);
    let _ = std::fs::remove_dir_all(&repo);
}

async fn connect(endpoint: &Endpoint) -> (std::sync::Arc<Connection>, UnboundedReceiver<Incoming>) {
    for _ in 0..100 {
        if let Ok(c) = Connection::connect(endpoint, "real-claude test").await {
            return c;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("devbenchd did not start");
}

/// The last part of the terminal's text without escape sequences, for failure messages.
fn plain(screen: &str) -> String {
    let mut out = String::new();
    let mut chars = screen.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for d in chars.by_ref() {
                    if d.is_ascii_alphabetic() || d == '~' {
                        break;
                    }
                }
            } else if chars.peek() == Some(&']') {
                for d in chars.by_ref() {
                    if d == '\x07' {
                        break;
                    }
                }
            } else {
                chars.next();
            }
        } else if c == '\r' || c == '\n' || !c.is_control() {
            out.push(if c == '\r' { '\n' } else { c });
        }
    }
    let tail: String = out.chars().rev().take(2500).collect::<String>().chars().rev().collect();
    tail.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()).collect::<Vec<_>>().join("\n")
}

/// A pull request on the in-memory GitHub, with its one check in `conclusion` (empty: running).
fn fake_github(path: &std::path::Path, conclusion: &str) {
    let status = if conclusion.is_empty() { "IN_PROGRESS" } else { "COMPLETED" };
    let pr = serde_json::json!({
        "number": 9, "title": "Probe", "url": "https://github.com/octo/devbench-test/pull/9",
        "author": { "login": "devbench-tester" }, "isDraft": true, "mergeable": "MERGEABLE",
        "headRefName": "probe", "baseRefName": "master", "updatedAt": "2026-11-30T10:00:00Z", "state": "OPEN",
        "statusCheckRollup": [{ "name": "build", "status": status, "conclusion": conclusion,
            "detailsUrl": "https://github.com/octo/devbench-test/actions/runs/7/job/8" }]
    });
    std::fs::write(path, serde_json::json!({ "issues": [], "pulls": [pr] }).to_string()).unwrap();
}

/// A real Claude session watching a pull request on the in-memory GitHub: when its check fails,
/// devbenchd types the task in, and Claude takes it as one prompt and starts working on it.
/// `cargo test -p devbenchd --test real_claude -- --ignored --nocapture a_watched`
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn a_watched_pull_request_wakes_real_claude() {
    let tag = format!("wake-{}", std::process::id());
    let data = std::env::temp_dir().join(format!("devbenchd-{tag}"));
    let _ = std::fs::remove_dir_all(&data);
    std::fs::create_dir_all(&data).unwrap();
    let github = data.join("github.json");
    fake_github(&github, "");
    let endpoint_text =
        if cfg!(windows) { format!(r"\\.\pipe\devbenchd-{tag}") } else { data.join("d.sock").display().to_string() };
    let endpoint = devbench_proto::endpoint::parse(&endpoint_text);
    let env = [
        ("DEVBENCHD_FAKE_GITHUB", github.clone().into_os_string()),
        ("DEVBENCHD_OFFLINE", "1".into()),
        ("DEVBENCHD_SANDBOX", data.join("sandbox").into_os_string()),
    ];
    let daemon = start_with(&endpoint_text, &data, &env);

    let repo = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(&tag);
    let _ = std::fs::remove_dir_all(&repo);
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "probe"]);
    git(&repo, &["remote", "add", "origin", "https://github.com/octo/devbench-test.git"]);
    std::fs::write(repo.join("README.md"), "A probe.\n").unwrap();

    let (conn, incoming) = connect(&endpoint).await;
    let Response::Repo(repo_info) =
        conn.request(Request::RepoAdd { source: repo.display().to_string() }).await.unwrap()
    else {
        panic!()
    };
    let Response::Session(info) = conn
        .request(Request::Create(CreateSession {
            cwd: repo.display().to_string(),
            kind: NewSessionKind::Claude { prompt: None },
            runner: Runner::ClaudeSandbox,
            title: None,
            cols: 120,
            rows: 40,
            confirmed_direct: false,
        }))
        .await
        .unwrap()
    else {
        panic!()
    };
    conn.request(Request::Attach { session: info.id }).await.unwrap();
    let mut w = Watch {
        conn,
        incoming,
        id: info.id,
        screen: String::new(),
        status: info.status,
        started: Instant::now(),
        log: vec![],
        on_yes: false,
        woke: None,
    };
    let ready = w.until(Status::Done, Duration::from_secs(90)).await;
    eprintln!("Claude ready after {ready:.1} s");
    tokio::time::sleep(Duration::from_secs(2)).await;

    let pr = devbench_proto::PrRef { repo: repo_info.id, number: 9 };
    let Response::Message(m) =
        w.conn.request(Request::PrWatch { session: info.id, on: true, pr: Some(pr) }).await.unwrap()
    else {
        panic!()
    };
    eprintln!("{m}");

    // The check fails on GitHub; devbenchd notices on its next look (asked for here at once).
    fake_github(&github, "FAILURE");
    w.conn.request(Request::PrList { repo: Some(repo_info.id), refresh: true }).await.unwrap();
    let failed = Instant::now();
    while w.status != Status::Working {
        assert!(
            failed.elapsed() < Duration::from_secs(15),
            "Claude did not start working; log {:?}\n{}",
            w.log,
            plain(&w.screen)
        );
        w.pump(Duration::from_millis(100)).await;
    }
    let to_working = failed.elapsed().as_secs_f64();
    eprintln!("check failed → Claude working in {to_working:.2} s");
    assert_eq!(w.woke.as_deref(), Some("a check failed"));
    // The whole task arrived as one prompt: its first and its last sentence are on screen.
    w.pump(Duration::from_secs(3)).await;
    let screen = plain(&w.screen);
    // Outside a lane, the task ends with git instead of the lane's tools.
    for part in ["check failed on pull request #9", "push the branch"] {
        assert!(screen.contains(part) || w.screen.contains(part), "{part:?} is not on screen:\n{screen}");
    }
    let prompts = w.log.iter().filter(|(_, s)| *s == Status::Working).count();
    eprintln!("status log: {:?}", w.log);

    // Let it work a little, then end it; what it does with the fake log does not matter here.
    let _ = tokio::time::timeout(Duration::from_secs(60), w.until(Status::Done, Duration::from_secs(60))).await;
    eprintln!("screen at the end:\n{}", plain(&w.screen));
    assert_eq!(prompts, 1, "the task should start one turn, not several");
    w.conn.request(Request::Kill { session: info.id }).await.unwrap();
    w.pump(Duration::from_secs(2)).await;
    drop(w);
    drop(daemon);
    let _ = std::fs::remove_dir_all(&repo);
}

/// "Question about the pull request" with a real Claude: a new session in the pull request's lane
/// gets the context in its input once it is ready, and nothing is sent (no turn starts).
/// `cargo test -p devbenchd --test real_claude -- --ignored --nocapture a_question`
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn a_question_about_a_pull_request_waits_in_real_claudes_input() {
    let tag = format!("ask-{}", std::process::id());
    let data = std::env::temp_dir().join(format!("devbenchd-{tag}"));
    let _ = std::fs::remove_dir_all(&data);
    std::fs::create_dir_all(&data).unwrap();
    let github = data.join("github.json");
    fake_github(&github, "SUCCESS");
    let endpoint_text =
        if cfg!(windows) { format!(r"\\.\pipe\devbenchd-{tag}") } else { data.join("d.sock").display().to_string() };
    let endpoint = devbench_proto::endpoint::parse(&endpoint_text);
    let env = [
        ("DEVBENCHD_FAKE_GITHUB", github.clone().into_os_string()),
        ("DEVBENCHD_OFFLINE", "1".into()),
        ("DEVBENCHD_SANDBOX", data.join("sandbox").into_os_string()),
    ];
    let daemon = start_with(&endpoint_text, &data, &env);

    // The pull request's branch "probe", on the remote only.
    let repo = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(&tag);
    let _ = std::fs::remove_dir_all(&repo);
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "master"]);
    git(&repo, &["config", "user.name", "Test"]);
    git(&repo, &["config", "user.email", "test@example.com"]);
    git(&repo, &["remote", "add", "origin", "https://github.com/octo/devbench-test.git"]);
    std::fs::write(repo.join("README.md"), "A probe.\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "first"]);
    git(&repo, &["update-ref", "refs/remotes/origin/master", "HEAD"]);
    git(&repo, &["update-ref", "refs/remotes/origin/probe", "HEAD"]);

    let (conn, incoming) = connect(&endpoint).await;
    let Response::Repo(repo_info) =
        conn.request(Request::RepoAdd { source: repo.display().to_string() }).await.unwrap()
    else {
        panic!()
    };
    let pr = devbench_proto::PrRef { repo: repo_info.id, number: 9 };
    let Response::HandOff(out) = conn
        .request(Request::PrHand { pr, task: devbench_proto::PrTask::Question, runner: Some(Runner::ClaudeSandbox) })
        .await
        .unwrap()
    else {
        panic!()
    };
    let session = out.session.unwrap();
    conn.request(Request::Attach { session }).await.unwrap();
    let mut w = Watch {
        conn,
        incoming,
        id: session,
        screen: String::new(),
        status: Status::Starting,
        started: Instant::now(),
        log: vec![],
        on_yes: false,
        woke: None,
    };
    let ready = w.until(Status::Done, Duration::from_secs(90)).await;
    eprintln!("Claude ready after {ready:.1} s");
    // The text appears in the input (Claude Code folds a long paste into "[Pasted text #1 +n
    // lines]"; sending sends all of it); no turn starts.
    let since = Instant::now();
    let in_input = |s: &str| s.contains("My question:") || s.contains("[Pasted text");
    while !(in_input(&plain(&w.screen)) || in_input(&w.screen)) {
        assert!(since.elapsed() < Duration::from_secs(15), "the question is not in the input:\n{}", plain(&w.screen));
        w.pump(Duration::from_millis(200)).await;
    }
    eprintln!("context in the input after {:.1} s", since.elapsed().as_secs_f64());
    w.pump(Duration::from_secs(5)).await;
    assert!(!w.log.iter().any(|(_, s)| *s == Status::Working), "it was sent: {:?}", w.log);
    eprintln!("screen:\n{}", plain(&w.screen));
    w.conn.request(Request::Kill { session }).await.unwrap();
    w.pump(Duration::from_secs(2)).await;
    drop(w);
    drop(daemon);
    let _ = std::fs::remove_dir_all(&repo);
}
