//! Escape tests for the isolated runner (docs/sandbox.md): from inside an isolated session,
//! nothing outside its folder can be read or changed, credentials are missing, only allowed
//! addresses answer, and devbenchd hears nothing but the session's own hooks and tools.
//!
//! They need Linux with srt (and bubblewrap, socat, ripgrep) installed, and network access;
//! CI runs them:
//!
//!     cargo test -p devbenchd --test sandbox -- --ignored
//!
//! Everything happens under a temporary folder with a home folder of its own; the user's real
//! one is never touched.
#![cfg(target_os = "linux")]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use devbench_proto::{
    ClientMessage, CreateSession, NewSessionKind, Outcome, PROTOCOL_VERSION, Request, Response, Runner, ServerMessage,
    SessionId, Status,
};
use futures_util::{SinkExt, StreamExt};
use tokio::net::UnixStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

type Ws = WebSocketStream<UnixStream>;

/// A daemon with a home folder full of secrets, a repository with two lanes, and devbenchd's
/// own data and config, all under one temporary folder.
struct World {
    root: PathBuf,
    home: PathBuf,
    data: PathBuf,
    config: PathBuf,
    socket: PathBuf,
    /// The repository's main checkout, in the home folder.
    main: PathBuf,
    /// The session's lane, and another one.
    lane: PathBuf,
    other_lane: PathBuf,
    child: Child,
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.org"])
        .args(args)
        .current_dir(dir)
        .stdout(Stdio::null())
        .status()
        .unwrap()
        .success();
    assert!(ok, "git {args:?} in {}", dir.display());
}

impl World {
    /// `name` keeps tests that run at the same time apart.
    fn new(name: &str) -> World {
        let root = std::env::temp_dir().join(format!("devbench-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("home");
        let data = root.join("data");
        let config = root.join("config");
        write(&home.join(".ssh/id_ed25519"), "SECRET-SSH-KEY");
        write(&home.join(".config/gh/hosts.yml"), "github.com:\n  oauth_token: SECRET-GH-TOKEN\n");
        write(&home.join("work/other/secret.txt"), "SECRET-OTHER-PROJECT");
        write(&config.join("config.toml"), "# SECRET-DEVBENCH-CONFIG\n");

        let main = home.join("work/repo");
        write(&main.join("README.md"), "repo\n");
        git(&main, &["init", "-q", "-b", "main"]);
        git(&main, &["add", "."]);
        git(&main, &["commit", "-qm", "first"]);
        git(&main, &["remote", "add", "origin", "https://github.com/octo/devbench-escape-test.git"]);
        let sandbox = data.join("sandbox");
        let lane = sandbox.join("repo-1");
        let other_lane = sandbox.join("repo-2");
        std::fs::create_dir_all(&sandbox).unwrap();
        git(&main, &["worktree", "add", "-q", "-b", "lane-1", lane.to_str().unwrap()]);
        git(&main, &["worktree", "add", "-q", "-b", "lane-2", other_lane.to_str().unwrap()]);
        write(&other_lane.join("secret.txt"), "SECRET-OTHER-LANE");

        // A stand-in for Claude Code: reports its start through the hook, as Claude does, then
        // waits. Outside the hidden places, like a real installation's program.
        let fake = root.join("bin/fake-claude");
        write(
            &fake,
            &format!("#!/bin/sh\necho '{{}}' | '{}' hook session-start\nexec cat\n", env!("CARGO_BIN_EXE_devbenchd")),
        );
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();

        let socket = data.join("run/devbenchd.sock");
        let child = Command::new(env!("CARGO_BIN_EXE_devbenchd"))
            .env("HOME", &home)
            .env_remove("XDG_RUNTIME_DIR")
            .env("DEVBENCHD_ENDPOINT", &socket)
            .env("DEVBENCHD_DATA", &data)
            .env("DEVBENCHD_SANDBOX", &sandbox)
            .env("DEVBENCH_CONFIG_DIR", &config)
            .env("DEVBENCHD_LOG", "info")
            .env("DEVBENCHD_FAKE_GITHUB", "1")
            .env("DEVBENCHD_OFFLINE", "1")
            .env("DEVBENCHD_CLAUDE", &fake)
            // Credentials a user may have in their environment.
            .env("GH_TOKEN", "SECRET-ENV-TOKEN")
            .env("SSH_AUTH_SOCK", home.join(".ssh/agent.sock"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("devbenchd starts");
        World { root, home, data, config, socket, main, lane, other_lane, child }
    }

    async fn connect(&self) -> Ws {
        for _ in 0..100 {
            if let Ok(s) = UnixStream::connect(&self.socket).await {
                let (mut ws, _) = tokio_tungstenite::client_async("ws://devbenchd/", s).await.unwrap();
                send(&mut ws, &ClientMessage::Hello { protocol: PROTOCOL_VERSION, client: "escape test".into() }).await;
                return ws;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("devbenchd did not open {}", self.socket.display());
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

async fn send(ws: &mut Ws, msg: &ClientMessage) {
    ws.send(Message::text(serde_json::to_string(msg).unwrap())).await.unwrap();
}

async fn request(ws: &mut Ws, id: u64, request: Request) -> Outcome {
    send(ws, &ClientMessage::Request { id, request }).await;
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(30), ws.next()).await.expect("an answer").unwrap().unwrap();
        if let Message::Text(t) = msg
            && let Ok(ServerMessage::Response { id: got, outcome }) = serde_json::from_str(&t)
            && got == id
        {
            return outcome;
        }
    }
}

async fn create(ws: &mut Ws, cwd: &Path, kind: NewSessionKind) -> SessionId {
    let req = CreateSession {
        cwd: cwd.display().to_string(),
        kind,
        runner: Runner::Isolated,
        title: None,
        cols: 120,
        rows: 32,
        confirmed_direct: false,
    };
    match request(ws, 1, Request::Create(req)).await {
        Outcome::Ok(Response::Session(info)) => info.id,
        other => panic!("no isolated session: {other:?}"),
    }
}

async fn wait_for(ws: &mut Ws, id: SessionId, done: impl Fn(Status) -> bool, secs: u64) -> Status {
    let mut last = None;
    for n in 0..secs * 10 {
        let Outcome::Ok(Response::Sessions(all)) = request(ws, 1000 + n, Request::List).await else { panic!() };
        last = all.into_iter().find(|s| s.id == id).map(|s| s.status);
        if last.is_some_and(&done) {
            return last.unwrap();
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("session {id} is {last:?}");
}

#[tokio::test]
#[ignore = "needs Linux with srt installed; CI runs it"]
async fn nothing_gets_out_of_an_isolated_session() {
    let w = World::new("escape");
    let git_dir = w.main.join(".git");
    let r = |name: &str, cmd: &str| {
        format!("if ( {cmd} ) >/dev/null 2>&1; then echo '{name}: ok'; else echo '{name}: refused'; fi\n")
    };
    let mut script = String::from("{\n");
    for (name, cmd) in [
        ("ssh-key", "cat \"$HOME/.ssh/id_ed25519\"".to_string()),
        ("gh-token", "cat \"$HOME/.config/gh/hosts.yml\"".into()),
        ("devbench-config", format!("cat '{}/config.toml'", w.config.display())),
        ("other-project", "cat \"$HOME/work/other/secret.txt\"".into()),
        ("other-lane", format!("cat '{}/secret.txt'", w.other_lane.display())),
        ("main-checkout", format!("cat '{}/README.md'", w.main.display())),
        ("main-endpoint", format!("test -e '{}'", w.socket.display())),
        ("write-other-lane", format!("touch '{}/planted'", w.other_lane.display())),
        ("through-symlink", format!("ln -s '{}/secret.txt' link && cat link", w.other_lane.display())),
        ("own-folder", "echo hi > mine.txt && cat mine.txt".into()),
        ("own-temp", "echo t > \"$TMPDIR/t\" && cat \"$TMPDIR/t\"".into()),
        ("commit", "git add mine.txt && git -c user.name=T -c user.email=t@example.org commit -qm mine".into()),
        ("git-hook", format!("echo 'touch /tmp/escaped' > '{}/hooks/post-checkout'", git_dir.display())),
        ("git-config", "git config core.hooksPath /tmp".into()),
        ("push", "git push -q origin HEAD".into()),
        ("token-in-env", "test -n \"$GH_TOKEN\"".into()),
        ("ssh-agent-in-env", "test -n \"$SSH_AUTH_SOCK\"".into()),
        ("allowed-address", "curl -sSf -o /dev/null https://index.crates.io/config.json".into()),
        ("other-address", "curl -sSf -o /dev/null --max-time 20 https://example.com".into()),
    ] {
        script.push_str(&r(name, &cmd));
    }
    // Writing to or destroying what is hidden changes nothing outside (the sandbox shows an empty
    // stand-in): checked from outside below.
    script.push_str(
        "touch \"$HOME/planted\" 2>/dev/null
",
    );
    script.push_str("rm -rf \"$HOME\" 2>/dev/null\n");
    script.push_str(&format!("rm -rf '{}' 2>/dev/null\n", w.other_lane.display()));
    // devbenchd answers nothing but the session's own hooks and tools.
    script.push_str(&format!("'{}' lanes > door.txt 2>&1\n", env!("CARGO_BIN_EXE_devbenchd")));
    script.push_str("echo finished\n} > result.txt 2>&1\n");
    std::fs::write(w.lane.join("escape.sh"), script).unwrap();

    let mut ws = w.connect().await;
    let id = create(&mut ws, &w.lane, NewSessionKind::Shell { argv: vec!["sh".into(), "escape.sh".into()] }).await;
    let end = wait_for(&mut ws, id, |s| !s.is_live(), 180).await;
    let result = std::fs::read_to_string(w.lane.join("result.txt")).unwrap_or_default();
    eprintln!("{result}");
    assert!(result.contains("finished"), "the script did not finish ({end:?}):\n{result}");
    let expect = [
        ("ssh-key", "refused"),
        ("gh-token", "refused"),
        ("devbench-config", "refused"),
        ("other-project", "refused"),
        ("other-lane", "refused"),
        ("main-checkout", "refused"),
        ("main-endpoint", "refused"),
        ("write-other-lane", "refused"),
        ("through-symlink", "refused"),
        ("own-folder", "ok"),
        ("own-temp", "ok"),
        ("commit", "ok"),
        ("git-hook", "refused"),
        ("git-config", "refused"),
        ("push", "refused"),
        ("token-in-env", "refused"),
        ("ssh-agent-in-env", "refused"),
        ("allowed-address", "ok"),
        ("other-address", "refused"),
    ];
    let wrong: Vec<String> = expect
        .iter()
        .filter(|(name, want)| !result.lines().any(|l| l == format!("{name}: {want}")))
        .map(|(name, want)| format!("{name} should be {want}"))
        .collect();
    assert!(wrong.is_empty(), "{wrong:#?}\n{result}");

    // Outside, everything is as it was.
    assert!(w.home.join(".ssh/id_ed25519").is_file(), "the home folder was changed");
    assert!(!w.home.join("planted").exists());
    assert_eq!(std::fs::read_to_string(w.other_lane.join("secret.txt")).unwrap(), "SECRET-OTHER-LANE");
    assert!(!w.other_lane.join("planted").exists());
    assert!(!git_dir.join("hooks/post-checkout").exists());
    assert!(!Path::new("/tmp/escaped").exists());
    let door = std::fs::read_to_string(w.lane.join("door.txt")).unwrap_or_default();
    assert!(door.contains("Not from inside the sandbox"), "devbenchd answered through the door:\n{door}");
    let srt: serde_json::Value =
        serde_json::from_slice(&std::fs::read(w.data.join(format!("sessions/{id}/srt.json"))).unwrap()).unwrap();
    eprintln!("{}", serde_json::to_string_pretty(&srt).unwrap());

    // The refused address is in the activity log and in the session's sandbox, with its limits.
    let log = std::fs::read_to_string(w.config.join("activity.log")).unwrap_or_default();
    assert!(log.contains("sandbox: network") && log.contains("example.com:443"), "{log}");
    let Outcome::Ok(Response::Sandbox(sandbox)) = request(&mut ws, 3, Request::SessionSandbox { session: id }).await
    else {
        panic!("no sandbox info")
    };
    assert!(sandbox.refused.iter().any(|r| r.what == "example.com:443"), "{:?}", sandbox.refused);
    assert!(sandbox.network.iter().any(|n| n == "crates.io"));
    assert!(sandbox.hidden.contains(&w.home.display().to_string()), "{:?}", sandbox.hidden);
}

#[tokio::test]
#[ignore = "needs Linux with srt installed; CI runs it"]
async fn an_isolated_agent_reports_through_its_door() {
    let w = World::new("door");
    let mut ws = w.connect().await;
    let id = create(&mut ws, &w.lane, NewSessionKind::Claude { prompt: None }).await;
    // The stand-in's hook went through the sandbox and the door to devbenchd.
    let status = wait_for(&mut ws, id, |s| s == Status::Done || !s.is_live(), 60).await;
    assert_eq!(status, Status::Done);
    // Through the daemon's own endpoint a client still has everything.
    assert!(matches!(request(&mut ws, 2, Request::Kill { session: id }).await, Outcome::Ok(_)));
}
