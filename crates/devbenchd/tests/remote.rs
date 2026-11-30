//! A server's devbenchd, reached the way the app reaches it: DevBench's own SSH connection to a
//! real sshd on this machine, straight to the daemon's socket, no network port of the daemon's.
//! Needs `sshd` and `ssh-keygen`; CI runs it on Linux:
//! `cargo test -p devbenchd --test remote -- --ignored --nocapture`.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use devbench_client::Client;
use devbench_core::Core;
use devbench_proto::{CreateSession, NewSessionKind, Request, Response, Runner};

struct Stop(Vec<Child>, PathBuf);

impl Drop for Stop {
    fn drop(&mut self) {
        for child in &mut self.0 {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = std::fs::remove_dir_all(&self.1);
    }
}

fn keygen(file: &Path) {
    let ok = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(file)
        .status()
        .expect("ssh-keygen")
        .success();
    assert!(ok, "ssh-keygen");
}

fn sshd() -> PathBuf {
    ["/usr/sbin/sshd", "/usr/bin/sshd", "/usr/local/sbin/sshd"]
        .iter()
        .map(PathBuf::from)
        .find(|p| p.is_file())
        .expect("sshd is installed (openssh-server)")
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "starts a real sshd and devbenchd on this machine"]
async fn the_app_reaches_a_servers_daemon_through_ssh_alone() {
    use std::os::unix::fs::PermissionsExt;
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("remote-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let run = root.join("run");
    std::fs::create_dir_all(&run).unwrap();
    std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
    keygen(&root.join("host_key"));
    keygen(&root.join("client_key"));
    std::fs::copy(root.join("client_key.pub"), root.join("authorized_keys")).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let user = String::from_utf8(Command::new("id").arg("-un").output().unwrap().stdout).unwrap().trim().to_string();

    // sshd as this user, for this user: it sets the runtime folder as a login on a server would
    let config = format!(
        "Port {port}\nListenAddress 127.0.0.1\nHostKey {r}/host_key\nPidFile {r}/sshd.pid\n\
         AuthorizedKeysFile {r}/authorized_keys\nStrictModes no\nUsePAM no\nPasswordAuthentication no\n\
         KbdInteractiveAuthentication no\nAllowStreamLocalForwarding yes\nSetEnv XDG_RUNTIME_DIR={run}\n",
        r = root.display(),
        run = run.display()
    );
    std::fs::write(root.join("sshd_config"), config).unwrap();
    let sshd = Command::new(sshd())
        .args(["-D", "-e", "-f"])
        .arg(root.join("sshd_config"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    // the server's devbenchd, listening where it would under its systemd user service
    let daemon = Command::new(env!("CARGO_BIN_EXE_devbenchd"))
        .env_remove("DEVBENCHD_ENDPOINT")
        .env("XDG_RUNTIME_DIR", &run)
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
    let _stop = Stop(vec![sshd, daemon], root.clone());
    let socket = run.join("devbench").join("devbenchd.sock");
    for _ in 0..200 {
        if socket.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(socket.exists(), "devbenchd listens at {}", socket.display());

    // the app's side: DevBench's settings name the server, and its own known_hosts trusts it
    let app = root.join("app-config");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(
        app.join("config.toml"),
        format!(
            "[[machines]]\nid = \"server\"\nname = \"Test server\"\nssh_host = \"127.0.0.1\"\nssh_port = {port}\n\
             ssh_user = \"{user}\"\nssh_key = \"{}\"\n",
            root.join("client_key").display()
        ),
    )
    .unwrap();
    let host_key = std::fs::read_to_string(root.join("host_key.pub")).unwrap();
    std::fs::write(app.join("known_hosts"), format!("[127.0.0.1]:{port} {}", host_key.trim())).unwrap();
    // SAFETY: this test file runs one test, before any thread reads the environment
    unsafe { std::env::set_var("DEVBENCH_CONFIG_DIR", &app) };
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
