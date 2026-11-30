//! Putting devbenchd on a server from DevBench, over a real sshd on this machine whose logins get a
//! test home folder: the program lands there, runs, and the setup check says what the server
//! lacks. The systemd part is left out (it would touch this user's own services). CI runs it on
//! Linux: `cargo test -p devbenchd --test remote_install -- --ignored --nocapture`.
#![cfg(unix)]

mod common;

use std::time::Duration;

use common::sshd::Sshd;
use devbench_core::Core;
use devbench_core::daemon_install::InstallOptions;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "starts a real sshd on this machine"]
async fn devbenchd_goes_on_a_server_and_the_check_says_what_it_lacks() {
    let server = Sshd::start("remote-install");
    // SAFETY: this test file runs one test, before any thread reads the environment
    unsafe { std::env::set_var("DEVBENCH_CONFIG_DIR", server.app_config()) };
    let (core, problem) = Core::load();
    assert!(problem.is_none(), "{problem:?}");

    // never into a real home folder: the login must have the test's
    let mut home = String::new();
    for _ in 0..50 {
        match core.exec("server", None, r#"printf '%s' "$HOME""#, Duration::from_secs(10)).await {
            Ok(out) => {
                home = out.stdout;
                break;
            }
            Err(e) => {
                eprintln!("not yet: {e:#}");
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
    }
    assert_eq!(home, server.home.display().to_string(), "sshd gave the login another home; not installing there");

    let before = core.daemon_status("server").await.unwrap();
    assert_eq!(before.version, None);

    let program = std::fs::read(env!("CARGO_BIN_EXE_devbenchd")).unwrap();
    let report = core.install_daemon("server", &program, InstallOptions { start: false }).await.unwrap();
    assert!(report.steps.iter().all(|s| s.ok), "{report:?}");
    assert_eq!(report.version.as_deref(), Some(env!("CARGO_PKG_VERSION")));
    assert!(server.home.join(".local/bin/devbenchd").is_file());

    // again, as an update: the new program replaces the old one in one step
    let again = core.install_daemon("server", &program, InstallOptions { start: false }).await.unwrap();
    assert_eq!(again.version.as_deref(), Some(env!("CARGO_PKG_VERSION")));
    assert!(!server.home.join(".local/bin/devbenchd.new").exists());

    let after = core.daemon_status("server").await.unwrap();
    assert_eq!(after.version.as_deref(), Some(env!("CARGO_PKG_VERSION")));
    let git = after.tools.iter().find(|t| t.name == "git").unwrap();
    assert!(git.version.is_some(), "git is on the CI machine: {after:?}");
    let claude = after.tools.iter().find(|t| t.name == "claude").unwrap();
    if claude.version.is_none() {
        assert!(claude.fix.is_some(), "a missing program says how to install it");
    }
    eprintln!("{after:#?}");
}
