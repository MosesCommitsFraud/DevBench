//! Running a program: a short question with a time limit, or an update whose every line is told
//! as it comes.

use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// An update that takes longer is stopped.
const MAX_UPDATE: Duration = Duration::from_secs(30 * 60);

/// A command that opens no console window of its own on Windows.
pub(crate) fn command(program: &Path) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    command
}

/// Waits for a child; one that runs longer than `timeout` is stopped and gives None.
fn wait(child: &mut Child, timeout: Duration) -> Option<ExitStatus> {
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if started.elapsed() < timeout => std::thread::sleep(Duration::from_millis(25)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Err(_) => return None,
        }
    }
}

/// The exit code and everything a program printed (output, then errors); None when it could not
/// be started or took longer than `timeout`.
pub fn capture(program: &Path, args: &[&str], timeout: Duration) -> Option<(Option<i32>, String)> {
    let mut child = command(program).args(args).spawn().ok()?;
    let readers: Vec<_> = [
        child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>),
        child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    .map(|mut stream| {
        std::thread::spawn(move || {
            let mut bytes = vec![];
            let _ = stream.read_to_end(&mut bytes);
            String::from_utf8_lossy(&bytes).into_owned()
        })
    })
    .collect();
    let status = wait(&mut child, timeout)?;
    let text: Vec<String> = readers.into_iter().filter_map(|r| r.join().ok()).collect();
    Some((status.code(), text.join("\n").trim().to_string()))
}

fn ansi() -> &'static regex::Regex {
    static ANSI: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    ANSI.get_or_init(|| regex::Regex::new(r"\x1b\[[0-9;?]*[A-Za-z]").unwrap())
}

/// Reads one stream of an update: every line, with a progress bar's carriage returns as line ends
/// and terminal colours taken out.
fn read_lines(mut stream: impl Read, tail: &Mutex<Vec<String>>, on_line: &(dyn Fn(&str) + Sync)) {
    let mut pending: Vec<u8> = Vec::new();
    let mut buffer = [0u8; 8192];
    let emit = |raw: &[u8]| {
        let text = String::from_utf8_lossy(raw);
        let line = ansi().replace_all(&text, "");
        let line = line.trim();
        if line.is_empty() {
            return;
        }
        {
            let mut tail = tail.lock().unwrap();
            tail.push(line.to_string());
            if tail.len() > 12 {
                tail.remove(0);
            }
        }
        on_line(line);
    };
    loop {
        let read = match stream.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(read) => read,
        };
        pending.extend_from_slice(&buffer[..read]);
        // "\r\n", "\n" and "\r" all end a line; a "\r" at the end waits, it may be the start of "\r\n"
        let mut start = 0;
        let mut index = 0;
        while index < pending.len() {
            match pending[index] {
                b'\n' => {
                    emit(&pending[start..index]);
                    start = index + 1;
                }
                b'\r' if index + 1 < pending.len() => {
                    emit(&pending[start..index]);
                    start = if pending[index + 1] == b'\n' { index + 2 } else { index + 1 };
                    index = start;
                    continue;
                }
                _ => {}
            }
            index += 1;
        }
        pending.drain(..start);
    }
    // a last line without its end still counts
    emit(&pending);
}

/// Runs an update and tells each line as it comes. Ends with the exit code (None when it was
/// stopped or could not start) and its last four lines.
pub fn run_update(program: &Path, args: &[String], on_line: &(dyn Fn(&str) + Sync)) -> (Option<i32>, String) {
    let mut child = match command(program).args(args).spawn() {
        Ok(child) => child,
        Err(e) => return (None, format!("{} could not be started: {e}", program.display())),
    };
    let tail = Arc::new(Mutex::new(Vec::new()));
    let streams = [
        child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>),
        child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>),
    ];
    let status = std::thread::scope(|scope| {
        for stream in streams.into_iter().flatten() {
            let tail = tail.clone();
            scope.spawn(move || read_lines(stream, &tail, on_line));
        }
        wait(&mut child, MAX_UPDATE)
    });
    let tail = tail.lock().unwrap();
    (status.and_then(|s| s.code()), tail[tail.len().saturating_sub(4)..].join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_end_at_any_line_break_and_lose_their_colours() {
        let tail = Mutex::new(vec![]);
        let seen = Mutex::new(vec![]);
        let input: &[u8] = b"one\r\n\x1b[32mtwo\x1b[0m\n10%\r50%\r100%\nlast";
        read_lines(input, &tail, &|line| seen.lock().unwrap().push(line.to_string()));
        assert_eq!(*seen.lock().unwrap(), ["one", "two", "10%", "50%", "100%", "last"]);
    }
}
