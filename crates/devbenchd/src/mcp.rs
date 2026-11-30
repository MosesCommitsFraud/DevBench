//! `devbenchd mcp`: the tools Claude has in a lane, as an MCP server on stdio. Claude starts it
//! for a lane's session (see claude::lane_mcp); it asks the daemon, which knows the lane by the
//! session (`DEVBENCH_SESSION`). It holds no credentials: filing an issue is the daemon's job.

use anyhow::{Result, anyhow};
use devbench_client::Client;
use devbench_proto::{Brief, ProofImage, Request, Response, SessionId, Verdict};
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig};
use rmcp::{ErrorData, ServerHandler, ServiceExt, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;

#[derive(Clone)]
struct LaneTools {
    session: SessionId,
    tool_router: ToolRouter<Self>,
}

#[derive(Deserialize, JsonSchema)]
struct TicketArgs {
    /// A short title, like an issue's.
    title: String,
    /// One or two sentences: what should be true afterwards.
    goal: String,
    /// What must hold when the work is done, one point each.
    done_when: Vec<String>,
}

#[derive(Deserialize, JsonSchema)]
struct ShotArgs {
    /// What the picture shows, in a few words ("The login form with an error").
    label: String,
}

#[derive(Deserialize, JsonSchema)]
struct AddArgs {
    /// A PNG inside the lane's folder, e.g. one Playwright saved; relative to the lane's root.
    path: String,
    /// What the picture shows, in a few words.
    label: String,
}

#[derive(Deserialize, JsonSchema)]
struct EndArgs {
    /// Whether the pictures show the change working.
    pass: bool,
    /// One or two sentences: what the pictures show, and what did not work if it failed. Name no
    /// secrets; the note goes into the issue and the pull request.
    note: String,
}

fn text(s: impl Into<String>) -> CallToolResult {
    CallToolResult::success(vec![ContentBlock::text(s)])
}

fn failure(e: anyhow::Error) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(format!("{e:#}"))])
}

impl LaneTools {
    async fn ask(&self, request: Request) -> Result<Response> {
        let mut client = Client::connect(&devbench_proto::endpoint::default(), "devbenchd mcp").await?;
        client.request(request).await
    }

    /// This session's lane.
    async fn lane(&self) -> Result<devbench_proto::LaneId> {
        match self.ask(Request::LaneOfSession { session: self.session }).await? {
            Response::Lane(lane) => Ok(lane.id),
            other => Err(anyhow!("devbenchd answered {other:?}")),
        }
    }
}

#[tool_router]
impl LaneTools {
    /// This lane: its folder, branch, issue (if it has one), ports, the checks to run before saying
    /// the work is done, and the branch pull requests go to.
    #[tool]
    async fn lane_info(&self) -> Result<CallToolResult, ErrorData> {
        let r = async {
            let Response::Lane(lane) = self.ask(Request::LaneOfSession { session: self.session }).await? else {
                return Err(anyhow!("devbenchd answered something else"));
            };
            let project = match self.ask(Request::RepoProject { repo: lane.repo }).await? {
                Response::Project(p) => *p,
                _ => return Err(anyhow!("devbenchd answered something else")),
            };
            Ok(serde_json::json!({
                "folder": lane.path,
                "branch": lane.branch,
                "issue": lane.issue,
                "pull_request": lane.pr,
                "ticket_waiting_for_review": lane.brief.is_some() && !lane.brief_approved,
                "ports": lane.ports.iter().map(|p| serde_json::json!({ "app": p.app, "port": p.port })).collect::<Vec<_>>(),
                "checks": project.checks,
                "base": project.base,
            }))
        }
        .await;
        Ok(match r {
            Ok(v) => text(serde_json::to_string_pretty(&v).unwrap_or_default()),
            Err(e) => failure(e),
        })
    }

    /// Runs the project's checks in this lane, one after the other until one fails, and answers
    /// each with its result and the end of its output.
    #[tool]
    async fn lane_check(&self) -> Result<CallToolResult, ErrorData> {
        let r = async {
            let lane = self.lane().await?;
            match self.ask(Request::LaneCheck { lane }).await? {
                Response::Checks(report) => Ok((report.passed, crate::cli::checks_text(&report))),
                other => Err(anyhow!("devbenchd answered {other:?}")),
            }
        }
        .await;
        Ok(match r {
            Ok((true, t)) => text(t),
            Ok((false, t)) => CallToolResult::error(vec![ContentBlock::text(t)]),
            Err(e) => failure(e),
        })
    }

    /// Ships this lane once everything is committed: runs the checks, files the ticket if it is
    /// due, pushes the branch and opens a draft pull request that closes the issue (or only
    /// pushes, when there is an open one). Refuses with the reason when something is missing.
    #[tool]
    async fn lane_ship(&self) -> Result<CallToolResult, ErrorData> {
        let r = async {
            let lane = self.lane().await?;
            match self.ask(Request::LaneShip { lane }).await? {
                Response::Ship(report) => Ok(report),
                other => Err(anyhow!("devbenchd answered {other:?}")),
            }
        }
        .await;
        Ok(match r {
            Ok(report) if report.pushed => text(report.message),
            Ok(report) => CallToolResult::error(vec![ContentBlock::text(format!(
                "{}\n\n{}",
                report.message,
                crate::cli::checks_text(&report.checks)
            ))]),
            Err(e) => failure(e),
        })
    }

    /// Begins a proof that the change works, on the target the project names (this PC, a VM):
    /// waits while another lane proves there, then holds it. Prove after lane_check passes; take
    /// screenshots of what shows the change with proof_shot, then end with proof_end.
    #[tool]
    async fn proof_begin(&self) -> Result<CallToolResult, ErrorData> {
        let r = async {
            let proof = match self.ask(Request::ProofBegin { session: self.session }).await? {
                Response::Proof(p) => p,
                other => return Err(anyhow!("devbenchd answered {other:?}")),
            };
            let mut t = format!(
                "Proof {} began on {} ({}). Bring the screen to what shows the change, then call proof_shot for each \
                 view worth showing. Make sure no secret is visible.",
                proof.id, proof.place, proof.target
            );
            // The project's guide: how to reach the screens worth showing.
            if let Ok(Response::Lane(lane)) = self.ask(Request::LaneOfSession { session: self.session }).await
                && let Ok(Response::Project(project)) = self.ask(Request::RepoProject { repo: lane.repo }).await
                && !project.proof.guide.is_empty()
                && let Ok(guide) = std::fs::read_to_string(std::path::Path::new(&lane.path).join(&project.proof.guide))
            {
                t.push_str(&format!("\n\nThe project's guide ({}):\n{guide}", project.proof.guide));
            }
            Ok(t)
        }
        .await;
        Ok(match r {
            Ok(t) => text(t),
            Err(e) => failure(e),
        })
    }

    /// Takes a screenshot of the proof's target and keeps it in the proof. You get the picture to
    /// check that it shows what you meant.
    #[tool]
    async fn proof_shot(&self, Parameters(a): Parameters<ShotArgs>) -> Result<CallToolResult, ErrorData> {
        Ok(picture(self.ask(Request::ProofShot { session: self.session, label: a.label }).await))
    }

    /// Adds a picture you made yourself (a PNG in the lane's folder, e.g. from Playwright) to the proof.
    #[tool]
    async fn proof_add(&self, Parameters(a): Parameters<AddArgs>) -> Result<CallToolResult, ErrorData> {
        Ok(picture(self.ask(Request::ProofAdd { session: self.session, path: a.path, label: a.label }).await))
    }

    /// Ends the proof with its verdict and a note, and frees the target. DevBench tells the lane's
    /// issue (verdict, note, how many pictures; the pictures stay in DevBench), and the pull
    /// request gets the same.
    #[tool]
    async fn proof_end(&self, Parameters(a): Parameters<EndArgs>) -> Result<CallToolResult, ErrorData> {
        let verdict = if a.pass { Verdict::Pass } else { Verdict::Fail };
        Ok(match self.ask(Request::ProofEnd { session: self.session, verdict, note: a.note }).await {
            Ok(Response::Proof(p)) => text(format!(
                "Proof {} ended: {}, {} pictures.{}",
                p.id,
                if a.pass { "passed" } else { "failed" },
                p.shots.len(),
                if p.posted { " The lane's issue has a comment about it." } else { "" }
            )),
            Ok(other) => failure(anyhow!("devbenchd answered {other:?}")),
            Err(e) => failure(e),
        })
    }

    /// Watches this lane's pull request: DevBench wakes you with a task when a check fails, it
    /// conflicts with its base, or someone comments. Call it after lane_ship opened the pull request.
    #[tool]
    async fn pr_watch(&self) -> Result<CallToolResult, ErrorData> {
        Ok(match self.ask(Request::PrWatch { session: self.session, on: true, pr: None }).await {
            Ok(Response::Message(m)) => text(m),
            Ok(other) => failure(anyhow!("devbenchd answered {other:?}")),
            Err(e) => failure(e),
        })
    }

    /// Stops watching the pull request.
    #[tool]
    async fn pr_unwatch(&self) -> Result<CallToolResult, ErrorData> {
        Ok(match self.ask(Request::PrWatch { session: self.session, on: false, pr: None }).await {
            Ok(Response::Message(m)) => text(m),
            Ok(other) => failure(anyhow!("devbenchd answered {other:?}")),
            Err(e) => failure(e),
        })
    }

    /// Files this lane's ticket. DevBench turns it into a GitHub issue when the project's rule says
    /// (at once, before the first push, or before the pull request), after the user's review if the
    /// project asks for one, and answers what happened.
    #[tool]
    async fn ticket_create(&self, Parameters(a): Parameters<TicketArgs>) -> Result<CallToolResult, ErrorData> {
        let brief = Brief { title: a.title, goal: a.goal, done_when: a.done_when };
        Ok(match self.ask(Request::LaneTicket { session: self.session, brief }).await {
            Ok(Response::Message(m)) => text(m),
            Ok(other) => failure(anyhow!("devbenchd answered {other:?}")),
            Err(e) => failure(e),
        })
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for LaneTools {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("devbench-lane", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "You work in a DevBench lane. lane_info tells you its branch, issue, ports and checks. A lane without \
                 an issue needs its ticket before you push or open a pull request: write it with ticket_create. \
                 lane_check runs the project's checks; proof_begin, proof_shot and proof_end show the change working \
                 on the project's target; lane_ship pushes and opens the draft pull request; pr_watch has DevBench \
                 wake you when its checks fail, it conflicts, or someone comments.",
            )
    }
}

/// A picture for the agent, with its number and label.
fn picture(answer: Result<Response>) -> CallToolResult {
    match answer {
        Ok(Response::ProofImage(img)) => {
            let ProofImage { shot, png_base64, .. } = *img;
            CallToolResult::success(vec![
                ContentBlock::text(format!("Picture {} of the proof: {}", shot.n, shot.label)),
                ContentBlock::image(png_base64, "image/png"),
            ])
        }
        Ok(other) => failure(anyhow!("devbenchd answered {other:?}")),
        Err(e) => failure(e),
    }
}

/// Serves the lane's tools on stdin/stdout until Claude disconnects.
pub fn run() -> Result<()> {
    let session: SessionId = std::env::var("DEVBENCH_SESSION")
        .ok()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| anyhow!("devbenchd mcp runs inside a DevBench session (DEVBENCH_SESSION is not set)"))?;
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    rt.block_on(async {
        let tools = LaneTools { session, tool_router: LaneTools::tool_router() };
        let service = tools.serve(rmcp::transport::stdio()).await.map_err(|e| anyhow!("MCP: {e}"))?;
        service.waiting().await.map_err(|e| anyhow!("MCP: {e}"))?;
        Ok(())
    })
}
