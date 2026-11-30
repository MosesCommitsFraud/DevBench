//! One client connection: WebSocket over the local socket, the hello first, then requests,
//! events and terminal frames.

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Result, anyhow, bail};
use devbench_proto::{ClientMessage, ErrorInfo, Frame, Outcome, Request, Response, ServerMessage, SessionId, welcome};
use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message;

use crate::daemon::Daemon;

pub async fn handle<S>(daemon: Arc<Daemon>, stream: S)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    if let Err(e) = serve(daemon, stream, None).await {
        log::debug!("connection closed: {e:#}");
    }
}

/// A connection through an isolated session's door (door.rs): only that session's own requests,
/// no events about others, no typing into terminals.
#[cfg_attr(not(unix), allow(dead_code))]
pub async fn handle_door<S>(daemon: Arc<Daemon>, stream: S, session: SessionId)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    if let Err(e) = serve(daemon, stream, Some(session)).await {
        log::debug!("door of session {session} closed: {e:#}");
    }
}

async fn serve<S>(daemon: Arc<Daemon>, stream: S, door: Option<SessionId>) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let ws = tokio_tungstenite::accept_async(stream).await?;
    let (mut sink, mut source) = ws.split();

    // The hello comes first; a client of another protocol version gets told why and is closed.
    let client = loop {
        match source.next().await.ok_or_else(|| anyhow!("closed before hello"))?? {
            Message::Text(t) => match serde_json::from_str::<ClientMessage>(&t) {
                Ok(ClientMessage::Hello { protocol, client }) => {
                    let answer = welcome(protocol, env!("CARGO_PKG_VERSION"));
                    let rejected = matches!(answer, ServerMessage::Rejected { .. });
                    sink.send(Message::text(serde_json::to_string(&answer)?)).await?;
                    if rejected {
                        sink.close().await?;
                        bail!("{client} speaks protocol {protocol}");
                    }
                    break client;
                }
                _ => bail!("the first message was not a hello"),
            },
            Message::Ping(_) | Message::Pong(_) => continue,
            _ => bail!("the first message was not a hello"),
        }
    };
    log::debug!("{client} connected");

    // Everything to the client goes through one queue, so responses, snapshots and output keep
    // their order.
    let (tx, mut rx) = mpsc::unbounded_channel::<Message>();
    let writer = tokio::spawn(async move {
        while let Some(m) = rx.recv().await {
            if sink.send(m).await.is_err() {
                break;
            }
        }
    });
    let mut events = daemon.subscribe();
    let etx = tx.clone();
    let event_task = tokio::spawn(async move {
        if door.is_some() {
            return;
        }
        loop {
            match events.recv().await {
                Ok(event) => {
                    let msg = ServerMessage::Event { event };
                    if etx.send(Message::text(serde_json::to_string(&msg).unwrap_or_default())).is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    let mut conn = Conn { daemon, tx, attached: HashMap::new(), door };
    while let Some(msg) = source.next().await {
        match msg? {
            Message::Text(t) => conn.text(&t),
            Message::Binary(b) => conn.binary(&b),
            Message::Close(_) => break,
            _ => {}
        }
    }
    for (_, task) in conn.attached.drain() {
        task.abort();
    }
    event_task.abort();
    drop(conn.tx);
    let _ = writer.await;
    log::debug!("{client} disconnected");
    Ok(())
}

struct Conn {
    daemon: Arc<Daemon>,
    tx: mpsc::UnboundedSender<Message>,
    attached: HashMap<SessionId, JoinHandle<()>>,
    /// The isolated session whose door this connection came through.
    door: Option<SessionId>,
}

impl Conn {
    fn send(&self, msg: &ServerMessage) {
        let _ = self.tx.send(Message::text(serde_json::to_string(msg).unwrap_or_default()));
    }

    fn text(&mut self, text: &str) {
        let (id, request) = match serde_json::from_str::<ClientMessage>(text) {
            Ok(ClientMessage::Request { id, request }) => (id, request),
            Ok(ClientMessage::Hello { .. }) => return,
            Err(e) => {
                log::warn!("unreadable message: {e}");
                // A request this daemon does not know (from a newer app) still gets an answer, so
                // the app does not wait for one in vain.
                if let Some(id) = unknown_request_id(text) {
                    let message = "devbenchd does not know this request. It is older than the app: restart it.";
                    let outcome = Outcome::Err(ErrorInfo { message: message.into() });
                    self.send(&ServerMessage::Response { id, outcome });
                }
                return;
            }
        };
        let outcome = match self.request(id, request) {
            Ok(Some(r)) => Outcome::Ok(r),
            Ok(None) => return, // answered already (attach)
            Err(e) => Outcome::Err(ErrorInfo { message: format!("{e:#}") }),
        };
        self.send(&ServerMessage::Response { id, outcome });
    }

    fn request(&mut self, id: u64, request: Request) -> Result<Option<Response>> {
        let d = &self.daemon;
        if let Some(session) = self.door {
            d.door_permits(session, &request)?;
        }
        Ok(Some(match request {
            Request::Create(req) => Response::Session(d.create(req)?),
            Request::List => Response::Sessions(d.list()),
            Request::Attach { session } => {
                let live = d.live(session)?;
                let info = d.info(session)?;
                if let Some(old) = self.attached.remove(&session) {
                    old.abort();
                }
                let (snapshot, output) = live.attach();
                self.send(&ServerMessage::Response { id, outcome: Outcome::Ok(Response::Session(info)) });
                let _ = self.tx.send(Message::binary(Frame::Snapshot { session, data: &snapshot }.encode()));
                let task = tokio::spawn(forward(session, Arc::downgrade(&live), output, self.tx.clone()));
                self.attached.insert(session, task);
                return Ok(None);
            }
            Request::Detach { session } => {
                if let Some(task) = self.attached.remove(&session) {
                    task.abort();
                }
                Response::Done
            }
            Request::Resize { session, cols, rows } => {
                d.resize(session, cols, rows)?;
                Response::Done
            }
            Request::Kill { session } => {
                d.kill(session)?;
                Response::Done
            }
            Request::Remove { session } => {
                d.remove(session)?;
                Response::Done
            }
            Request::Resume { session } => Response::Session(d.resume(session)?),
            Request::Rename { session, title } => Response::Session(d.rename(session, &title)?),
            Request::SessionSandbox { session } => Response::Sandbox(Box::new(d.sandbox_info(session)?)),
            request @ (Request::RepoAdd { .. }
            | Request::RepoList
            | Request::RepoRemove { .. }
            | Request::RepoIssues { .. }
            | Request::RepoProject { .. }
            | Request::LaneCreate(_)
            | Request::LaneList
            | Request::LaneRemove { .. }
            | Request::LaneRemoveMerged
            | Request::LaneRefresh
            | Request::LaneAttach { .. }
            | Request::LaneCheck { .. }
            | Request::LaneShip { .. }
            | Request::IssueList { .. }
            | Request::IssueView { .. }
            | Request::IssueCreate(_)
            | Request::IssueComment { .. }
            | Request::IssueSetOpen { .. }
            | Request::IssueEdit { .. }
            | Request::SessionIssue { .. }
            | Request::VcsState { .. }
            | Request::VcsDiff { .. }
            | Request::VcsCommit(_)
            | Request::PrList { .. }
            | Request::PrView { .. }
            | Request::PrAction { .. }
            | Request::PrComment { .. }
            | Request::PrWatch { .. }
            | Request::PrHand { .. }
            | Request::LaneOfSession { .. }
            | Request::LaneTicket { .. }
            | Request::LaneReview { .. }
            | Request::Hook { .. }
            | Request::ProofBegin { .. }
            | Request::ProofShot { .. }
            | Request::ProofAdd { .. }
            | Request::ProofEnd { .. }
            | Request::ProofList { .. }
            | Request::ProofImage { .. }
            | Request::ProofLeases
            | Request::ProofRelease { .. }
            | Request::ProofPlaces
            | Request::ProofPlaceSet { .. }
            | Request::ProofPlaceRemove { .. }
            | Request::ProofSnapshot { .. }
            | Request::UsageSummary { .. }
            | Request::Providers { .. }
            | Request::ProviderUpdate { .. }
            | Request::UsageLimits
            | Request::SessionLimits { .. }
            | Request::ProviderSettings
            | Request::ProviderSettingsSet { .. }
            | Request::ProviderModels { .. }) => {
                // These may wait for git or GitHub (a hook may file a lane's ticket): answered from
                // a blocking thread, later.
                let (d, tx) = (self.daemon.clone(), self.tx.clone());
                tokio::spawn(async move {
                    let work = move || match request {
                        Request::RepoAdd { .. }
                        | Request::RepoList
                        | Request::RepoRemove { .. }
                        | Request::RepoIssues { .. }
                        | Request::RepoProject { .. } => d.repo_request(request),
                        Request::IssueList { .. }
                        | Request::IssueView { .. }
                        | Request::IssueCreate(_)
                        | Request::IssueComment { .. }
                        | Request::IssueSetOpen { .. }
                        | Request::IssueEdit { .. }
                        | Request::SessionIssue { .. } => d.issue_request(request),
                        Request::VcsState { .. } | Request::VcsDiff { .. } | Request::VcsCommit(_) => {
                            d.vcs_request(request)
                        }
                        Request::PrList { .. }
                        | Request::PrView { .. }
                        | Request::PrAction { .. }
                        | Request::PrComment { .. }
                        | Request::PrWatch { .. }
                        | Request::PrHand { .. } => d.pr_request(request),
                        Request::ProofBegin { .. }
                        | Request::ProofShot { .. }
                        | Request::ProofAdd { .. }
                        | Request::ProofEnd { .. }
                        | Request::ProofList { .. }
                        | Request::ProofImage { .. }
                        | Request::ProofLeases
                        | Request::ProofRelease { .. }
                        | Request::ProofPlaces
                        | Request::ProofPlaceSet { .. }
                        | Request::ProofPlaceRemove { .. }
                        | Request::ProofSnapshot { .. } => d.proof_request(request),
                        Request::UsageSummary { window } => {
                            d.usage_summary(&window).map(|summary| Response::Usage(Box::new(summary)))
                        }
                        Request::Providers { fresh } => Ok(Response::Providers(d.programs.list(fresh))),
                        Request::ProviderUpdate { provider } => d.update_programs(provider).map(Response::Providers),
                        Request::UsageLimits => Ok(Response::Limits(d.limits())),
                        Request::ProviderSettings => d.provider_settings().map(Response::ProviderSettings),
                        Request::ProviderSettingsSet { settings } => {
                            d.set_provider_settings(settings).map(Response::ProviderSettings)
                        }
                        Request::ProviderModels { provider, fresh } => {
                            d.provider_models(provider, fresh).map(Response::Models)
                        }
                        Request::SessionLimits { session, rate_limits } => {
                            d.session_limits(session, &rate_limits).map(|_| Response::Done)
                        }
                        _ => d.lane_request(request),
                    };
                    let outcome = match tokio::task::spawn_blocking(work).await {
                        Ok(Ok(r)) => Outcome::Ok(r),
                        Ok(Err(e)) => Outcome::Err(ErrorInfo { message: format!("{e:#}") }),
                        Err(e) => Outcome::Err(ErrorInfo { message: format!("the request failed: {e}") }),
                    };
                    let msg = ServerMessage::Response { id, outcome };
                    let _ = tx.send(Message::text(serde_json::to_string(&msg).unwrap_or_default()));
                });
                return Ok(None);
            }
        }))
    }

    fn binary(&self, bytes: &[u8]) {
        if self.door.is_some() {
            return log::warn!("input through an isolated session's door, ignored");
        }
        match Frame::decode(bytes) {
            Ok(Frame::Input { session, data }) => {
                if let Err(e) = self.daemon.live(session).and_then(|l| l.input(data)) {
                    log::debug!("input for session {session}: {e:#}");
                }
            }
            Ok(_) => log::warn!("a client sent a frame only the daemon sends"),
            Err(e) => log::warn!("{e}"),
        }
    }
}

/// Sends a session's output to one client. A client that fell too far behind gets a fresh
/// snapshot instead of the output it missed.
async fn forward(
    session: SessionId,
    live: std::sync::Weak<crate::session::Live>,
    mut output: broadcast::Receiver<Arc<[u8]>>,
    tx: mpsc::UnboundedSender<Message>,
) {
    loop {
        match output.recv().await {
            Ok(data) => {
                if tx.send(Message::binary(Frame::Output { session, data: &data }.encode())).is_err() {
                    return;
                }
            }
            Err(broadcast::error::RecvError::Lagged(_)) => {
                let Some(live) = live.upgrade() else { return };
                let (snapshot, fresh) = live.attach();
                output = fresh;
                if tx.send(Message::binary(Frame::Snapshot { session, data: &snapshot }.encode())).is_err() {
                    return;
                }
            }
            Err(broadcast::error::RecvError::Closed) => return,
        }
    }
}

/// The id of a request whose method this daemon does not know, so it can still answer it.
fn unknown_request_id(text: &str) -> Option<u64> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    (value.get("type")?.as_str()? == "request").then(|| value.get("id")?.as_u64()).flatten()
}

#[cfg(test)]
mod tests {
    use super::unknown_request_id;

    #[test]
    fn a_request_of_an_unknown_method_keeps_its_id() {
        let text = r#"{"type":"request","id":42,"request":{"method":"session.fly","params":{}}}"#;
        assert_eq!(unknown_request_id(text), Some(42));
        assert_eq!(unknown_request_id(r#"{"type":"hello"}"#), None);
        assert_eq!(unknown_request_id("not json"), None);
    }
}
