//! Binary WebSocket messages: terminal data for one session.
//!
//! Layout: one byte kind, the session id as 8 bytes little endian, then the data.

use crate::SessionId;

const OUTPUT: u8 = 1;
const INPUT: u8 = 2;
const SNAPSHOT: u8 = 3;
const HEADER: usize = 9;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame<'a> {
    /// Bytes the session's program wrote (daemon → client).
    Output { session: SessionId, data: &'a [u8] },
    /// Keyboard input for the session's program (client → daemon).
    Input { session: SessionId, data: &'a [u8] },
    /// The session's screen and scrollback as terminal output that draws it again (daemon →
    /// client, once on attach). The client resets its terminal before writing it.
    Snapshot { session: SessionId, data: &'a [u8] },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameError {
    TooShort(usize),
    UnknownKind(u8),
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FrameError::TooShort(n) => {
                write!(f, "terminal frame of {n} bytes is shorter than its {HEADER}-byte header")
            }
            FrameError::UnknownKind(k) => write!(f, "unknown terminal frame kind {k}"),
        }
    }
}

impl std::error::Error for FrameError {}

impl<'a> Frame<'a> {
    pub fn session(&self) -> SessionId {
        match self {
            Frame::Output { session, .. } | Frame::Input { session, .. } | Frame::Snapshot { session, .. } => *session,
        }
    }

    pub fn data(&self) -> &'a [u8] {
        match self {
            Frame::Output { data, .. } | Frame::Input { data, .. } | Frame::Snapshot { data, .. } => data,
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let kind = match self {
            Frame::Output { .. } => OUTPUT,
            Frame::Input { .. } => INPUT,
            Frame::Snapshot { .. } => SNAPSHOT,
        };
        let data = self.data();
        let mut out = Vec::with_capacity(HEADER + data.len());
        out.push(kind);
        out.extend_from_slice(&self.session().to_le_bytes());
        out.extend_from_slice(data);
        out
    }

    pub fn decode(bytes: &'a [u8]) -> Result<Frame<'a>, FrameError> {
        if bytes.len() < HEADER {
            return Err(FrameError::TooShort(bytes.len()));
        }
        let session = SessionId::from_le_bytes(bytes[1..HEADER].try_into().expect("8 bytes"));
        let data = &bytes[HEADER..];
        match bytes[0] {
            OUTPUT => Ok(Frame::Output { session, data }),
            INPUT => Ok(Frame::Input { session, data }),
            SNAPSHOT => Ok(Frame::Snapshot { session, data }),
            k => Err(FrameError::UnknownKind(k)),
        }
    }
}
