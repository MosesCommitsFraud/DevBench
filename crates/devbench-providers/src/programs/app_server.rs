//! `codex app-server`: Codex answers JSON-RPC, one message per line, on its input and output. A
//! conversation here is short: start it, say hello, ask, and close its input, which ends it.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{ChildStdin, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use serde_json::{Value, json};

use super::run::command;

const ASK: Duration = Duration::from_secs(20);

/// One open conversation with Codex.
pub struct Conversation {
    stdin: ChildStdin,
    answers: mpsc::Receiver<Value>,
    next: u64,
}

impl Conversation {
    /// Asks Codex and waits for its answer (20 seconds at most); its error is the error.
    pub fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.next += 1;
        let mut message = json!({ "id": self.next, "method": method });
        if !params.is_null() {
            message["params"] = params;
        }
        writeln!(self.stdin, "{message}").and_then(|_| self.stdin.flush()).map_err(|_| "it stopped".to_string())?;
        loop {
            let answer = self.answers.recv_timeout(ASK).map_err(|_| format!("no answer to {method}"))?;
            if answer.get("id").and_then(Value::as_u64) != Some(self.next) {
                continue; // a notification
            }
            if let Some(error) = answer.get("error") {
                let message = error.get("message").and_then(Value::as_str).unwrap_or("an error");
                return Err(format!("{method}: {message}"));
            }
            return Ok(answer.get("result").cloned().unwrap_or(Value::Null));
        }
    }
}

/// Starts `codex app-server`, says hello, runs `talk`, and ends Codex again.
pub fn with_codex<T>(program: &Path, talk: impl FnOnce(&mut Conversation) -> Result<T, String>) -> Result<T, String> {
    let mut child = command(program)
        .arg("app-server")
        // it reads requests from its input; what it says on stderr is not read
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("it could not be started ({e})"))?;
    let stdin = child.stdin.take().ok_or("no input")?;
    let stdout = child.stdout.take().ok_or("no output")?;
    let (tx, answers) = mpsc::channel::<Value>();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if let Ok(message) = serde_json::from_str::<Value>(&line)
                && tx.send(message).is_err()
            {
                break;
            }
        }
    });
    let mut conversation = Conversation { stdin, answers, next: 0 };
    let result = (|| {
        conversation.request(
            "initialize",
            json!({ "clientInfo": { "name": "devbench", "title": "DevBench", "version": env!("CARGO_PKG_VERSION") } }),
        )?;
        writeln!(conversation.stdin, "{}", json!({ "method": "initialized" })).map_err(|_| "it stopped".to_string())?;
        talk(&mut conversation)
    })();
    // Codex ends when its input closes; a stuck one is stopped
    drop(conversation);
    for _ in 0..40 {
        if child.try_wait().ok().flatten().is_some() {
            return result;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let _ = child.kill();
    let _ = child.wait();
    result
}
