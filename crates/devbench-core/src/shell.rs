//! An interactive terminal on a machine or in a guest, for an app that draws the screen itself:
//! bytes and size changes go in, the program's output and its end come out. The SSH channel is
//! served by a task on the tokio runtime; dropping the input side closes it.

use std::sync::Arc;

use russh::ChannelMsg;
use russh::client::Msg;
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::ssh::Conn;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellInput {
    /// Keys and pasted text, as the terminal encoded them.
    Data(Vec<u8>),
    /// The terminal's new size in cells.
    Resize { cols: u32, rows: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShellOutput {
    /// What the program wrote (stdout and stderr, as a terminal shows them).
    Data(Vec<u8>),
    /// The program ended: its exit status if the server told it, or why the connection ended.
    Ended { status: Option<u32>, error: Option<String> },
}

/// A running terminal: send to `input`, read from `output`.
pub struct Shell {
    /// "<machine>" or "<vm> · <machine>".
    pub title: String,
    pub input: UnboundedSender<ShellInput>,
    pub output: UnboundedReceiver<ShellOutput>,
}

/// Serves an opened channel (`Core::shell_channel`). Must run inside the tokio runtime.
pub fn serve(conn: Arc<Conn>, channel: russh::Channel<Msg>, title: String) -> Shell {
    let (input, mut from_app) = unbounded_channel::<ShellInput>();
    let (to_app, output) = unbounded_channel::<ShellOutput>();
    tokio::spawn(async move {
        // The connection stays open as long as the terminal.
        let _conn = conn;
        let (mut rd, wr) = channel.split();
        let mut writer = wr.make_writer();
        let mut status = None;
        let error = loop {
            tokio::select! {
                msg = from_app.recv() => match msg {
                    Some(ShellInput::Data(bytes)) => {
                        if let Err(e) = async { writer.write_all(&bytes).await?; writer.flush().await }.await {
                            break Some(format!("sending to the terminal: {e}"));
                        }
                    }
                    Some(ShellInput::Resize { cols, rows }) => {
                        wr.window_change(cols.max(1), rows.max(1), 0, 0).await.ok();
                    }
                    // The app closed the terminal.
                    None => {
                        wr.eof().await.ok();
                        wr.close().await.ok();
                        return;
                    }
                },
                msg = rd.wait() => match msg {
                    Some(ChannelMsg::Data { data }) | Some(ChannelMsg::ExtendedData { data, .. }) => {
                        if to_app.send(ShellOutput::Data(data.to_vec())).is_err() {
                            return;
                        }
                    }
                    Some(ChannelMsg::ExitStatus { exit_status }) => status = Some(exit_status),
                    Some(ChannelMsg::Close) | None => break None,
                    Some(_) => {}
                },
            }
        };
        to_app.send(ShellOutput::Ended { status, error }).ok();
    });
    Shell { title, input, output }
}
