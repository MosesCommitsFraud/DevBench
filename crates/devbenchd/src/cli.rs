//! `devbenchd lanes`: the lanes from a terminal, asking the running daemon.
//!
//! ```text
//! devbenchd lanes                  every lane: branch, issue, changes, pull request and checks
//! devbenchd lanes rm --merged      remove the lanes whose pull request is merged
//! devbenchd lanes rm <id> [--force]
//! ```

use anyhow::{Result, anyhow, bail};
use devbench_client::Client;
use devbench_proto::{LaneState, PrState, Request, Response};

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
            _ => bail!("usage: devbenchd lanes [rm --merged | rm <id> [--force]]"),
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
