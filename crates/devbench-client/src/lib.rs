//! A connection to the user's devbenchd: opens its local socket, checks it belongs to this user,
//! speaks WebSocket and the hello, then requests and answers.

use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use devbench_proto::endpoint::Endpoint;
use devbench_proto::{ClientMessage, Outcome, PROTOCOL_VERSION, Request, Response, ServerMessage};
use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

#[cfg(windows)]
pub mod winsec;

pub trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

pub type Socket = WebSocketStream<Box<dyn Io>>;

/// Opens the endpoint. Fails when nothing listens there, or (Windows) when the pipe belongs to
/// a process of another user.
pub async fn open(endpoint: &Endpoint) -> Result<Box<dyn Io>> {
    match endpoint {
        #[cfg(windows)]
        Endpoint::Pipe(name) => {
            use tokio::net::windows::named_pipe::ClientOptions;
            const ERROR_PIPE_BUSY: i32 = 231;
            let pipe = loop {
                match ClientOptions::new().open(name) {
                    Ok(p) => break p,
                    // Every instance is taken for a moment while the daemon makes the next one.
                    Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                        tokio::time::sleep(Duration::from_millis(20)).await
                    }
                    Err(e) => return Err(e).with_context(|| format!("devbenchd is not running ({name})")),
                }
            };
            if !winsec::pipe_server_is_current_user(&pipe)? {
                bail!("{name} belongs to another user's program, not to your devbenchd.");
            }
            Ok(Box::new(pipe))
        }
        #[cfg(unix)]
        Endpoint::Socket(path) => {
            let s = tokio::net::UnixStream::connect(path)
                .await
                .with_context(|| format!("devbenchd is not running ({})", path.display()))?;
            Ok(Box::new(s))
        }
        other => bail!("{other} is not an endpoint this system supports"),
    }
}

/// A connected client after a successful hello.
pub struct Client {
    pub socket: Socket,
    /// The daemon's version.
    pub server: String,
    next_id: u64,
}

impl Client {
    /// Connects and says hello as `name` (shown in the daemon's log).
    pub async fn connect(endpoint: &Endpoint, name: &str) -> Result<Client> {
        let (mut socket, _) = tokio_tungstenite::client_async("ws://devbenchd/", open(endpoint).await?)
            .await
            .context("speaking to devbenchd")?;
        let hello = ClientMessage::Hello { protocol: PROTOCOL_VERSION, client: name.to_string() };
        socket.send(Message::text(serde_json::to_string(&hello)?)).await?;
        loop {
            let msg = socket.next().await.ok_or_else(|| anyhow!("devbenchd closed the connection"))??;
            if let Message::Text(t) = msg {
                return match serde_json::from_str::<ServerMessage>(&t)? {
                    ServerMessage::Welcome { server, .. } => Ok(Client { socket, server, next_id: 1 }),
                    ServerMessage::Rejected { message, .. } => bail!("{message}"),
                    other => bail!("devbenchd answered the hello with {other:?}"),
                };
            }
        }
    }

    /// Sends a request and waits for its answer. Events and terminal frames that arrive in the
    /// meantime are dropped: this is for short-lived clients such as the agent's hooks.
    pub async fn request(&mut self, request: Request) -> Result<Response> {
        let id = self.next_id;
        self.next_id += 1;
        let msg = ClientMessage::Request { id, request };
        self.socket.send(Message::text(serde_json::to_string(&msg)?)).await?;
        loop {
            let msg = self.socket.next().await.ok_or_else(|| anyhow!("devbenchd closed the connection"))??;
            if let Message::Text(t) = msg
                && let ServerMessage::Response { id: got, outcome } = serde_json::from_str(&t)?
                && got == id
            {
                return match outcome {
                    Outcome::Ok(r) => Ok(r),
                    Outcome::Err(e) => Err(anyhow!(e.message)),
                };
            }
        }
    }
}
