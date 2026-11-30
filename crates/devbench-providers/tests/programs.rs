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
