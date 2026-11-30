//! A connection to the user's devbenchd: opens its local socket, checks it belongs to this user,
//! speaks WebSocket and the hello, then requests and answers.

use anyhow::{Context, Result, anyhow, bail};
use devbench_proto::endpoint::Endpoint;
use devbench_proto::{ClientMessage, Outcome, PROTOCOL_VERSION, Request, Response, ServerMessage};
use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

#[cfg(windows)]
pub mod winsec;

pub mod autostart;
pub mod daemon;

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
                        tokio::time::sleep(std::time::Duration::from_millis(20)).await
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
        Client::over(open(endpoint).await?, name).await
    }

    /// Says hello over a stream that reaches a devbenchd some other way: through SSH to a
    /// server's (devbench-core's `daemon_link`).
    pub async fn over(io: Box<dyn Io>, name: &str) -> Result<Client> {
        let (mut socket, _) =
            tokio_tungstenite::client_async("ws://devbenchd/", io).await.context("speaking to devbenchd")?;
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

/// What arrives on a [`Connection`] besides answers.
#[derive(Debug)]
// Passed on once, as it arrives: the size of its largest event does not matter.
#[allow(clippy::large_enum_variant)]
pub enum Incoming {
    Event(devbench_proto::Event),
    /// A terminal frame as the daemon sent it (see [`devbench_proto::Frame`]), with its session.
    Frame {
        session: devbench_proto::SessionId,
        bytes: Vec<u8>,
    },
    /// The daemon closed the connection or stopped.
    Closed,
}

type Pending = std::sync::Arc<std::sync::Mutex<std::collections::HashMap<u64, tokio::sync::oneshot::Sender<Outcome>>>>;

/// A long-lived connection for an app: several requests at once, events and terminal output as
/// they come.
pub struct Connection {
    tx: tokio::sync::mpsc::UnboundedSender<Message>,
    pending: Pending,
    next_id: std::sync::atomic::AtomicU64,
    /// The daemon's version.
    pub server: String,
}

impl Connection {
    pub async fn connect(
        endpoint: &Endpoint,
        name: &str,
    ) -> Result<(std::sync::Arc<Connection>, tokio::sync::mpsc::UnboundedReceiver<Incoming>)> {
        Connection::over(open(endpoint).await?, name).await
    }

    /// [`Connection::connect`] over a stream that reaches a devbenchd some other way: through
    /// SSH to a server's (devbench-core's `daemon_link`).
    pub async fn over(
        io: Box<dyn Io>,
        name: &str,
    ) -> Result<(std::sync::Arc<Connection>, tokio::sync::mpsc::UnboundedReceiver<Incoming>)> {
        let client = Client::over(io, name).await?;
        let (mut sink, mut source) = client.socket.split();
        let (tx, mut outgoing) = tokio::sync::mpsc::unbounded_channel::<Message>();
        let (incoming_tx, incoming) = tokio::sync::mpsc::unbounded_channel();
        let pending: Pending = Default::default();
        tokio::spawn(async move {
            while let Some(m) = outgoing.recv().await {
                if sink.send(m).await.is_err() {
                    break;
                }
            }
        });
        let waiting = pending.clone();
        tokio::spawn(async move {
            while let Some(Ok(msg)) = source.next().await {
                match msg {
                    Message::Text(t) => match serde_json::from_str::<ServerMessage>(&t) {
                        Ok(ServerMessage::Response { id, outcome }) => {
                            if let Some(w) = waiting.lock().unwrap().remove(&id) {
                                let _ = w.send(outcome);
                            }
                        }
                        Ok(ServerMessage::Event { event }) => {
                            let _ = incoming_tx.send(Incoming::Event(event));
                        }
                        _ => {}
                    },
                    Message::Binary(b) => {
                        if let Ok(frame) = devbench_proto::Frame::decode(&b) {
                            let _ = incoming_tx.send(Incoming::Frame { session: frame.session(), bytes: b.to_vec() });
                        }
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            // Requests still waiting fail with "closed".
            waiting.lock().unwrap().clear();
            let _ = incoming_tx.send(Incoming::Closed);
        });
        let conn = Connection { tx, pending, next_id: 1.into(), server: client.server };
        Ok((std::sync::Arc::new(conn), incoming))
    }

    pub fn is_closed(&self) -> bool {
        self.tx.is_closed()
    }

    pub async fn request(&self, request: Request) -> Result<Response> {
        let id = self.next_id.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (answer_tx, answer) = tokio::sync::oneshot::channel();
        self.pending.lock().unwrap().insert(id, answer_tx);
        let msg = ClientMessage::Request { id, request };
        if self.tx.send(Message::text(serde_json::to_string(&msg)?)).is_err() {
            self.pending.lock().unwrap().remove(&id);
            bail!("devbenchd closed the connection");
        }
        match tokio::time::timeout(std::time::Duration::from_secs(30), answer).await {
            Ok(Ok(Outcome::Ok(r))) => Ok(r),
            Ok(Ok(Outcome::Err(e))) => Err(anyhow!(e.message)),
            Ok(Err(_)) => bail!("devbenchd closed the connection"),
            Err(_) => {
                self.pending.lock().unwrap().remove(&id);
                bail!("devbenchd did not answer within 30 seconds")
            }
        }
    }

    /// Keyboard input for a session.
    pub fn input(&self, session: devbench_proto::SessionId, data: &[u8]) -> Result<()> {
        let frame = devbench_proto::Frame::Input { session, data }.encode();
        self.tx.send(Message::binary(frame)).map_err(|_| anyhow!("devbenchd closed the connection"))
    }
}
