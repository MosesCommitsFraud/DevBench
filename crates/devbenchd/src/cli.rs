//! `devbenchd lanes`: the lanes from a terminal, asking the running daemon.
//!
//! ```text
//! devbenchd lanes                  every lane: branch, issue, changes, pull request and checks
//! devbenchd lanes rm --merged      remove the lanes whose pull request is merged
//! devbenchd lanes rm <id> [--force]
//! devbenchd lanes check <id>       run the project's checks in the lane (exit code 1 if one fails)
//! devbenchd lanes ship <id>        check, push and open the draft pull request
//! ```

use anyhow::{Result, anyhow, bail};
use devbench_client::Client;
use devbench_proto::{CheckReport, CheckResult, LaneState, PrState, Request, Response};

pub fn lanes(args: &[String]) -> Result<()> {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    rt.block_on(async {
        let mut client = Client::connect(&devbench_proto::endpoint::default(), "devbenchd lanes").await?;
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        match args.as_slice() {
            [] | ["list"] => {
                let Response::Lanes(lanes) = client.request(Request::LaneRefresh).await? else {
                    bail!("devbenchd answered something else");
                };
                if lanes.is_empty() {
                    println!("No lanes.");
                }
                for l in &lanes {
                    println!("{}", line(l));
                }
            }
            ["rm", "--merged"] => {
                let Response::Cleanup(all) = client.request(Request::LaneRemoveMerged).await? else {
                    bail!("devbenchd answered something else");
                };
                if all.is_empty() {
                    println!("No lane has a merged pull request.");
                }
                for c in all {
                    match c.kept {
                        None => println!("removed  {}", c.branch),
                        Some(why) => println!("kept     {}: {why}", c.branch),
                    }
                }
            }
            ["rm", id, rest @ ..] => {
                let lane = id.parse().map_err(|_| anyhow!("{id:?} is not a lane's number"))?;
                let force = rest == ["--force"];
                client.request(Request::LaneRemove { lane, force }).await?;
                println!("removed");
            }
            ["check", id] => {
                let lane = id.parse().map_err(|_| anyhow!("{id:?} is not a lane's number"))?;
                let Response::Checks(report) = client.request(Request::LaneCheck { lane }).await? else {
                    bail!("devbenchd answered something else");
                };
                println!("{}", checks_text(&report));
                if !report.passed {
                    bail!("a check failed");
                }
            }
            ["ship", id] => {
                let lane = id.parse().map_err(|_| anyhow!("{id:?} is not a lane's number"))?;
                let Response::Ship(report) = client.request(Request::LaneShip { lane }).await? else {
                    bail!("devbenchd answered something else");
                };
                println!("{}\n{}", checks_text(&report.checks), report.message);
                if !report.pushed {
                    bail!("nothing was shipped");
                }
            }
            _ => bail!("usage: devbenchd lanes [rm --merged | rm <id> [--force] | check <id> | ship <id>]"),
        }
        Ok(())
    })
}

/// One lane in a line: `3  12-fix-login  #12  2 changed  ↑1 ↓0  PR #40 open, checks 4✓ 1✗ 0…`
fn line(s: &LaneState) -> String {
    let l = &s.lane;
    let issue = l.issue.map(|n| format!("#{n}")).unwrap_or_else(|| "no issue".into());
    let changes = match (s.changed, s.untracked) {
        (0, 0) => "clean".to_string(),
        (c, u) => format!("{c} changed, {u} new"),
    };
    let pr = match &l.pr {
        None => "no pull request".to_string(),
        Some(p) => {
            let state = match (p.state, p.draft) {
                (PrState::Open, true) => "draft",
                (PrState::Open, false) => "open",
                (PrState::Merged, _) => "merged",
                (PrState::Closed, _) => "closed",
            };
            let c = p.checks;
            format!("PR #{} {state}, checks {} passed {} failed {} running", p.number, c.passed, c.failed, c.pending)
        }
    };
    format!("{:>3}  {}  {issue}  {changes}  ahead {} behind {}  {pr}", l.id, l.branch, s.ahead, s.behind)
}

/// A check report as text: one line per check, and the output of the one that failed.
pub fn checks_text(r: &CheckReport) -> String {
    let mut t = String::new();
    for c in &r.checks {
        let result = match c.result {
            CheckResult::Passed => "passed".to_string(),
            CheckResult::Failed { code: Some(n) } => format!("FAILED (exit code {n})"),
            CheckResult::Failed { code: None } => "FAILED".to_string(),
            CheckResult::TimedOut => "TIMED OUT".to_string(),
            CheckResult::NotRun => "not run".to_string(),
        };
        t.push_str(&format!("{result:<22} {:>6.1} s  {}\n", c.seconds, c.command));
    }
    if let Some(failed) = r.failed().filter(|c| !c.output.trim().is_empty() && c.result != CheckResult::NotRun) {
        t.push_str(&format!("\nOutput of `{}` (end):\n{}", failed.command, failed.output.trim_end()));
    }
    t
}
