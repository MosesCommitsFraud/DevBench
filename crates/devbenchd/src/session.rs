//! A running session: its program in a pseudo terminal (ConPTY on Windows), the screen the
//! daemon keeps of it, and the clients that watch it.

use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use tokio::sync::broadcast;

use crate::screen::Screen;

/// What to run.
pub struct Spawn {
    pub argv: Vec<String>,
    pub cwd: String,
    pub env: Vec<(String, String)>,
    pub cols: u16,
    pub rows: u16,
    pub scrollback: usize,
    /// Leave out the user's variables that carry credentials (an isolated session).
    pub without_secrets: bool,
}

pub struct Live {
    screen: Mutex<Screen>,
    output: broadcast::Sender<Arc<[u8]>>,
    writer: Mutex<Option<Box<dyn Write + Send>>>,
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
}

/// Pieces of output a client may fall behind before it gets a fresh snapshot instead of the
/// missed output.
const BACKLOG: usize = 1024;

impl Live {
    /// Starts the program. `on_exit` runs once, on a thread of its own, after the program ended
    /// and all its output was read.
    pub fn start(spawn: Spawn, on_exit: impl FnOnce(Option<i32>) + Send + 'static) -> Result<Arc<Live>> {
        let program = spawn.argv.first().ok_or_else(|| anyhow!("nothing to start"))?;
        let pair = native_pty_system()
            .openpty(PtySize { rows: spawn.rows, cols: spawn.cols, pixel_width: 0, pixel_height: 0 })
            .context("opening a pseudo terminal")?;
        let mut cmd = CommandBuilder::new(program);
        cmd.args(&spawn.argv[1..]);
        cmd.cwd(&spawn.cwd);
        // The user's environment as a new terminal has it, then devbenchd's own variables.
        cmd.env_clear();
        let user = crate::environment::for_session();
        let user = user.iter().filter(|(k, _)| !(spawn.without_secrets && crate::sandbox::secret_var(k)));
        for (k, v) in user.chain(&spawn.env) {
            cmd.env(k, v);
        }
        let mut child = pair.slave.spawn_command(cmd).with_context(|| format!("starting {program}"))?;
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;
        let (output, _) = broadcast::channel(BACKLOG);
        let live = Arc::new(Live {
            screen: Mutex::new(Screen::new(spawn.cols, spawn.rows, spawn.scrollback)),
            output,
            writer: Mutex::new(Some(writer)),
            master: Mutex::new(Some(pair.master)),
            killer: Mutex::new(child.clone_killer()),
        });

        let feed = live.clone();
        let read_thread = std::thread::Builder::new().name("pty-read".into()).spawn(move || {
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        // Under the screen's lock, so a client attaching now gets either these
                        // bytes in its snapshot or as output, never both and never neither.
                        let replies = {
                            let mut screen = feed.screen.lock().unwrap();
                            screen.feed(&buf[..n]);
                            let _ = feed.output.send(Arc::from(&buf[..n]));
                            let replies = screen.take_replies();
                            if feed.output.receiver_count() == 0 { replies } else { Vec::new() }
                        };
                        for r in replies {
                            let _ = feed.input(r.as_bytes());
                        }
                    }
                }
            }
        })?;

        let wait = live.clone();
        std::thread::Builder::new().name("pty-wait".into()).spawn(move || {
            let code = child.wait().ok().map(|s| s.exit_code() as i32);
            // ConPTY hands out the last output a moment after the program ends, and the reader
            // only stops once the pseudo terminal is closed.
            std::thread::sleep(Duration::from_millis(150));
            wait.writer.lock().unwrap().take();
            wait.master.lock().unwrap().take();
            let _ = read_thread.join();
            on_exit(code);
        })?;
        Ok(live)
    }

    /// The screen as it is now, and the output that follows it.
    pub fn attach(&self) -> (Vec<u8>, broadcast::Receiver<Arc<[u8]>>) {
        let screen = self.screen.lock().unwrap();
        (screen.snapshot(), self.output.subscribe())
    }

    pub fn input(&self, data: &[u8]) -> Result<()> {
        let mut writer = self.writer.lock().unwrap();
        let w = writer.as_mut().ok_or_else(|| anyhow!("the program has ended"))?;
        w.write_all(data)?;
        w.flush()?;
        Ok(())
    }

    pub fn resize(&self, cols: u16, rows: u16) -> Result<()> {
        if let Some(m) = self.master.lock().unwrap().as_ref() {
            m.resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 })?;
        }
        self.screen.lock().unwrap().resize(cols, rows);
        Ok(())
    }

    pub fn kill(&self) -> Result<()> {
        let result = self.killer.lock().unwrap().kill();
        // portable-pty 0.9 on Windows reports a successful TerminateProcess as an error (its
        // check is inverted) and a failed one as success, so its result says nothing there.
        if cfg!(windows) {
            return Ok(());
        }
        result?;
        Ok(())
    }
}
