//! A server's devbenchd, reached the way the app reaches it: DevBench's own SSH connection to a
//! real sshd on this machine, straight to the daemon's socket, no network port of the daemon's.
//! Needs `sshd` and `ssh-keygen`; CI runs it on Linux:
//! `cargo test -p devbenchd --test remote -- --ignored --nocapture`.
#![cfg(unix)]

mod common;

use std::process::{Command, Stdio};
use std::time::Duration;

use common::sshd::Sshd;
use devbench_client::Client;
use devbench_core::Core;
use devbench_proto::{CreateSession, NewSessionKind, Request, Response, Runner};

#[tokio::test(flavor = "multi_thread")]
#[ignore = "starts a real sshd and devbenchd on this machine"]
async fn the_app_reaches_a_servers_daemon_through_ssh_alone() {
    let mut server = Sshd::start("remote");
    let root = server.root.clone();
    // the server's devbenchd, listening where it would under its systemd user service
    let daemon = Command::new(env!("CARGO_BIN_EXE_devbenchd"))
        .env_remove("DEVBENCHD_ENDPOINT")
        .env("XDG_RUNTIME_DIR", &server.run)
        .env("DEVBENCHD_DATA", root.join("data"))
        .env("DEVBENCH_CONFIG_DIR", root.join("server-config"))
        .env("DEVBENCHD_LOG", "warn")
        .env("DEVBENCHD_OFFLINE", "1")
        .env("DEVBENCHD_FAKE_GITHUB", root.join("issues.json"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    server.children.push(daemon);
    let socket = server.run.join("devbench").join("devbenchd.sock");
    for _ in 0..200 {
        if socket.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(socket.exists(), "devbenchd listens at {}", socket.display());

    // SAFETY: this test file runs one test, before any thread reads the environment
    unsafe { std::env::set_var("DEVBENCH_CONFIG_DIR", server.app_config()) };
    let (core, problem) = Core::load();
    assert!(problem.is_none(), "{problem:?}");

    let mut link = None;
    for _ in 0..50 {
        match core.daemon_link("server").await {
            Ok(l) => {
                link = Some(l);
                break;
            }
            Err(e) => {
                eprintln!("not yet: {e:#}");
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
    }
    let link = link.expect("a link to the server's devbenchd");
    let mut client = Client::over(Box::new(link), "remote test").await.unwrap();

    let Response::Sessions(sessions) = client.request(Request::List).await.unwrap() else { panic!("no list") };
    assert!(sessions.is_empty());
    // a session made over the link runs on the server, in the server's folder
    let create = CreateSession {
        cwd: root.display().to_string(),
        kind: NewSessionKind::Shell { argv: vec!["sh".into(), "-c".into(), "sleep 30".into()] },
        runner: Runner::Direct,
        title: Some("over ssh".into()),
        cols: 80,
        rows: 24,
        confirmed_direct: false,
    };
    let Response::Session(made) = client.request(Request::Create(create)).await.unwrap() else { panic!("no session") };
    assert_eq!(made.title, "over ssh");
    let Response::Sessions(sessions) = client.request(Request::List).await.unwrap() else { panic!("no list") };
    assert_eq!(sessions.iter().map(|s| s.id).collect::<Vec<_>>(), [made.id]);
}
