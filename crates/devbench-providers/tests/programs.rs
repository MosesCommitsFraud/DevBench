//! The agent programs on this computer, asked for real. Run by hand.

use devbench_providers::programs::{Programs, Search};

/// `cargo test -p devbench-providers --test programs this_hosts_programs -- --ignored --nocapture`.
/// Asks the installed programs for their version and sign-in and the npm registry for the newest
/// release; changes nothing. E-mail addresses are not printed.
#[test]
#[ignore = "asks the programs installed on this computer and the npm registry"]
fn this_hosts_programs() {
    let programs = Programs::new(Search::new(None), false);
    let started = std::time::Instant::now();
    for p in programs.list(true) {
        eprintln!(
            "{}: installed {}, version {:?}, latest {:?}, update {}, {:?} {:?} (e-mail {}), {} ({:?}), setup {:?}",
            p.name,
            p.installed,
            p.version,
            p.latest,
            p.update_available,
            p.sign_in.state,
            p.sign_in.method,
            if p.sign_in.email.is_some() { "known" } else { "none" },
            p.install.label,
            p.install.update_command,
            p.setup.iter().map(|s| &s.command).collect::<Vec<_>>()
        );
    }
    eprintln!("asked in {} ms", started.elapsed().as_millis());
}

/// `cargo test -p devbench-providers --test programs this_hosts_codex_limits -- --ignored --nocapture`.
/// Asks the installed Codex how much of its plan's limits is used; changes nothing.
#[test]
#[ignore = "asks the Codex installed on this computer"]
fn this_hosts_codex_limits() {
    let started = std::time::Instant::now();
    let limits = devbench_providers::limits::codex::codex_limits(&Search::new(None));
    eprintln!("plan {:?}, unavailable {:?}", limits.plan, limits.unavailable);
    for w in &limits.windows {
        eprintln!(
            "  {} ({:?}): {}% used, resets {:?}, {:?} min",
            w.label, w.kind, w.used_percent, w.resets_at, w.window_mins
        );
    }
    eprintln!("asked in {} ms", started.elapsed().as_millis());
}

/// `cargo test -p devbench-providers --test programs this_hosts_models -- --ignored --nocapture`.
/// Lists the installed programs' models and the program a terminal would start; changes nothing.
#[test]
#[ignore = "asks the programs installed on this computer"]
fn this_hosts_models() {
    use devbench_proto::ProviderId;
    use devbench_providers::programs::models::list_models;
    let search = Search::new(None);
    for (id, command) in
        [(ProviderId::Claude, "claude"), (ProviderId::Codex, "codex"), (ProviderId::Opencode, "opencode")]
    {
        let started = std::time::Instant::now();
        let startable = search.startable(command).map(|p| p.file_name().unwrap().to_string_lossy().into_owned());
        match list_models(&search, id) {
            Ok(models) => eprintln!(
                "{command}: starts {startable:?}; {} models in {} ms, first {:?}, efforts {:?}",
                models.len(),
                started.elapsed().as_millis(),
                models.iter().take(3).map(|m| &m.id).collect::<Vec<_>>(),
                models.first().map(|m| &m.efforts)
            ),
            Err(e) => eprintln!("{command}: starts {startable:?}; {e}"),
        }
    }
}
