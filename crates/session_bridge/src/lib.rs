//! Terminal bridge: run an agent CLI inside a pseudo-terminal that `agt`
//! owns, so the session center can type into it and read its screen while the
//! user's own terminal keeps working exactly as before.
//!
//! ```text
//!  user's terminal ──keys──▶ agt ──▶ PTY ──▶ agent TUI
//!        ▲                    │ ▲
//!        └──────output────────┘ └── session center (text / keys)
//!                             │
//!                             └──▶ in-memory screen (vt100) ──▶ session center
//! ```
//!
//! The bridge keeps only the current screen in memory. It never writes agent
//! output to disk and never sends it anywhere except to a caller holding the
//! session's token.

mod host;

use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use agentacle_core::session_link::{SessionInput, SessionScreen};
use agentacle_gateway::SessionControl;
use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};

pub use host::is_interactive;

/// Pause between pasted text and the Enter that submits it. Agent TUIs treat
/// an Enter that arrives in the same burst as the paste as part of the paste.
const SUBMIT_DELAY: Duration = Duration::from_millis(150);
/// Gap between typed characters, so each one arrives as its own key press.
const KEYSTROKE_GAP: Duration = Duration::from_millis(15);
const RESIZE_POLL: Duration = Duration::from_millis(250);
const DEFAULT_SIZE: (u16, u16) = (80, 24);

/// The program to run inside the bridge.
#[derive(Debug, Clone)]
pub struct LaunchSpec {
    pub program: OsString,
    pub args: Vec<OsString>,
    /// Added on top of the current process environment.
    pub envs: Vec<(String, String)>,
    /// Removed from the inherited environment.
    pub env_remove: Vec<String>,
    pub cwd: PathBuf,
}

struct Shared {
    /// PTY input. `None` before the agent starts and after it exits.
    writer: Mutex<Option<Box<dyn Write + Send>>>,
    screen: Mutex<vt100::Parser>,
    revision: AtomicU64,
    killer: Mutex<Option<Box<dyn ChildKiller + Send + Sync>>>,
    started: AtomicBool,
    ended: AtomicBool,
}

impl Shared {
    fn write(&self, bytes: &[u8]) -> Result<(), String> {
        let mut guard = self.writer.lock().map_err(|_| "session unavailable")?;
        let writer = guard.as_mut().ok_or("session is not running")?;
        writer
            .write_all(bytes)
            .and_then(|()| writer.flush())
            .map_err(|err| format!("could not reach the session: {err}"))
    }

    fn bracketed_paste(&self) -> bool {
        self.screen
            .lock()
            .map(|parser| parser.screen().bracketed_paste())
            .unwrap_or(false)
    }
}

/// One bridged session. Create it before the gateway starts (so the gateway
/// can expose [`SessionBridge::control`]), then [`run`](SessionBridge::run) the
/// agent once its environment is known.
#[derive(Clone)]
pub struct SessionBridge {
    shared: Arc<Shared>,
}

impl Default for SessionBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionBridge {
    pub fn new() -> Self {
        let (cols, rows) = DEFAULT_SIZE;
        Self {
            shared: Arc::new(Shared {
                writer: Mutex::new(None),
                screen: Mutex::new(vt100::Parser::new(rows, cols, 0)),
                revision: AtomicU64::new(0),
                killer: Mutex::new(None),
                started: AtomicBool::new(false),
                ended: AtomicBool::new(false),
            }),
        }
    }

    /// The handle the gateway serves on the session control routes.
    pub fn control(&self) -> Arc<dyn SessionControl> {
        Arc::new(Control {
            shared: self.shared.clone(),
        })
    }

    /// Whether the agent process was started. When [`run`](Self::run) fails
    /// before this turns true, nothing ran and the caller may start the agent
    /// some other way.
    pub fn started(&self) -> bool {
        self.shared.started.load(Ordering::Relaxed)
    }

    /// Ask the agent to stop (used when `agt` itself is told to terminate).
    pub fn kill(&self) {
        if let Ok(mut killer) = self.shared.killer.lock() {
            if let Some(killer) = killer.as_mut() {
                let _ = killer.kill();
            }
        }
    }

    /// Run `spec` attached to the current terminal until it exits and return
    /// its exit code. Blocks the calling thread.
    ///
    /// The terminal is put in raw mode for the duration and restored on every
    /// return path, including errors.
    pub fn run(&self, spec: LaunchSpec) -> anyhow::Result<u32> {
        let size = host::terminal_size().unwrap_or(DEFAULT_SIZE);
        let _raw = host::RawMode::enable()?;
        self.run_with(
            spec,
            size,
            Box::new(std::io::stdout()),
            Some(Box::new(std::io::stdin())),
            true,
        )
    }

    /// Core loop, independent of a real terminal so it can be tested.
    fn run_with(
        &self,
        spec: LaunchSpec,
        (cols, rows): (u16, u16),
        mut output: Box<dyn Write + Send>,
        input: Option<Box<dyn Read + Send>>,
        follow_resize: bool,
    ) -> anyhow::Result<u32> {
        let pair = native_pty_system().openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })?;
        let mut command = CommandBuilder::new(&spec.program);
        command.args(&spec.args);
        for name in &spec.env_remove {
            command.env_remove(name);
        }
        for (name, value) in &spec.envs {
            command.env(name, value);
        }
        // Without an explicit cwd the PTY library starts in the home directory.
        command.cwd(&spec.cwd);
        let mut child = pair.slave.spawn_command(command)?;
        self.shared.started.store(true, Ordering::Relaxed);
        // Keep only the master side: once the agent exits, reads then end.
        drop(pair.slave);

        let mut reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;
        let shared = &self.shared;
        if let Ok(mut parser) = shared.screen.lock() {
            parser.screen_mut().set_size(rows, cols);
        }
        *lock(&shared.killer) = Some(child.clone_killer());
        *lock(&shared.writer) = Some(writer);
        let master: Arc<Mutex<Option<Box<dyn MasterPty + Send>>>> =
            Arc::new(Mutex::new(Some(pair.master)));

        // Agent output → user's terminal and the in-memory screen.
        let (drained_tx, drained_rx) = mpsc::channel::<()>();
        let out_shared = shared.clone();
        std::thread::spawn(move || {
            let mut buffer = [0u8; 8192];
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => {
                        // A terminal that stops accepting output must not
                        // stall the agent, so write errors are ignored.
                        let _ = output.write_all(&buffer[..read]);
                        let _ = output.flush();
                        if let Ok(mut parser) = out_shared.screen.lock() {
                            parser.process(&buffer[..read]);
                        }
                        out_shared.revision.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
            let _ = drained_tx.send(());
        });

        // User's keystrokes → agent. This thread blocks on stdin and is left
        // to die with the process: there is no portable way to interrupt it.
        if let Some(mut input) = input {
            let in_shared = shared.clone();
            std::thread::spawn(move || {
                let mut buffer = [0u8; 4096];
                loop {
                    match input.read(&mut buffer) {
                        Ok(0) | Err(_) => break,
                        Ok(read) => {
                            if in_shared.write(&buffer[..read]).is_err() {
                                break;
                            }
                        }
                    }
                }
            });
        }

        // Keep the PTY the same size as the user's terminal. Polling works on
        // every platform; Windows has no resize signal to wait on.
        if follow_resize {
            let resize_shared = shared.clone();
            let resize_master = master.clone();
            std::thread::spawn(move || {
                let mut current = (cols, rows);
                while !resize_shared.ended.load(Ordering::Relaxed) {
                    std::thread::sleep(RESIZE_POLL);
                    let Some(size) = host::terminal_size() else {
                        continue;
                    };
                    if size == current || size.0 == 0 || size.1 == 0 {
                        continue;
                    }
                    current = size;
                    if let Some(master) = lock(&resize_master).as_ref() {
                        let _ = master.resize(PtySize {
                            rows: size.1,
                            cols: size.0,
                            pixel_width: 0,
                            pixel_height: 0,
                        });
                    }
                    if let Ok(mut parser) = resize_shared.screen.lock() {
                        parser.screen_mut().set_size(size.1, size.0);
                    }
                    resize_shared.revision.fetch_add(1, Ordering::Relaxed);
                }
            });
        }

        let status = child.wait();
        shared.ended.store(true, Ordering::Relaxed);
        *lock(&shared.writer) = None;
        *lock(&shared.killer) = None;
        // Closing the master ends the output thread on platforms where the
        // read does not finish by itself when the agent exits (ConPTY).
        // Give it a moment first so the agent's last output is not cut off.
        let drained = drained_rx.recv_timeout(Duration::from_millis(300)).is_ok();
        *lock(&master) = None;
        if !drained {
            let _ = drained_rx.recv_timeout(Duration::from_millis(700));
        }
        Ok(status?.exit_code())
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    // A panic on another bridge thread must not take the session down with it.
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct Control {
    shared: Arc<Shared>,
}

#[async_trait::async_trait]
impl SessionControl for Control {
    async fn send(&self, input: SessionInput) -> Result<(), String> {
        let shared = self.shared.clone();
        tokio::task::spawn_blocking(move || send_blocking(&shared, input))
            .await
            .map_err(|_| "session unavailable".to_string())?
    }

    fn screen(&self) -> SessionScreen {
        let Ok(parser) = self.shared.screen.lock() else {
            return SessionScreen::default();
        };
        let screen = parser.screen();
        let (rows, cols) = screen.size();
        let mut lines: Vec<String> = screen
            .rows(0, cols)
            .map(|row| row.trim_end().to_string())
            .collect();
        while lines.last().is_some_and(|line| line.is_empty()) {
            lines.pop();
        }
        let (cursor_row, cursor_col) = screen.cursor_position();
        SessionScreen {
            rows,
            cols,
            lines,
            cursor_row,
            cursor_col,
            revision: self.shared.revision.load(Ordering::Relaxed),
        }
    }
}

fn send_blocking(shared: &Shared, input: SessionInput) -> Result<(), String> {
    if shared.ended.load(Ordering::Relaxed) {
        return Err("session has ended".into());
    }
    if let Some(text) = input.text.as_deref().filter(|text| !text.is_empty()) {
        shared.write(&encode_text(text, shared.bracketed_paste()))?;
    }
    if let Some(keystrokes) = input.keystrokes.as_deref() {
        // One write per character: a TUI reading a burst may treat it as a
        // paste, which is exactly what a key press must not be.
        let mut buffer = [0u8; 4];
        for ch in keystrokes.chars().filter(|ch| !ch.is_control()) {
            shared.write(ch.encode_utf8(&mut buffer).as_bytes())?;
            std::thread::sleep(KEYSTROKE_GAP);
        }
    }
    for key in &input.keys {
        shared.write(key.bytes())?;
    }
    if input.submit {
        std::thread::sleep(SUBMIT_DELAY);
        shared.write(b"\r")?;
    }
    Ok(())
}

/// Turn a message into terminal input.
///
/// Control characters are dropped so a message can never smuggle escape
/// sequences into the session. When the agent has bracketed paste on (every
/// supported TUI does) the text is delivered as one paste, so embedded
/// newlines stay newlines instead of submitting half a message.
fn encode_text(text: &str, bracketed_paste: bool) -> Vec<u8> {
    let cleaned: String = text
        .replace("\r\n", "\n")
        .chars()
        .filter(|ch| *ch == '\n' || *ch == '\t' || !ch.is_control())
        .collect();
    if bracketed_paste {
        let mut bytes = b"\x1b[200~".to_vec();
        bytes.extend_from_slice(cleaned.as_bytes());
        bytes.extend_from_slice(b"\x1b[201~");
        bytes
    } else {
        cleaned.replace('\n', " ").into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentacle_core::session_link::SessionKey;

    #[test]
    fn text_cannot_inject_escape_sequences() {
        let hostile = "ok\x1b[201~\x1b]0;title\x07 done\x03";
        let plain = String::from_utf8(encode_text(hostile, false)).unwrap();
        assert_eq!(plain, "ok[201~]0;title done");

        let pasted = encode_text(hostile, true);
        assert!(pasted.starts_with(b"\x1b[200~") && pasted.ends_with(b"\x1b[201~"));
        // The only escapes are the two paste markers we added.
        assert_eq!(pasted.iter().filter(|byte| **byte == 0x1b).count(), 2);
    }

    #[test]
    fn newlines_survive_a_paste_and_flatten_without_one() {
        assert_eq!(
            encode_text("line one\r\nline two", true),
            b"\x1b[200~line one\nline two\x1b[201~"
        );
        assert_eq!(
            encode_text("line one\nline two", false),
            b"line one line two"
        );
    }

    #[cfg(unix)]
    fn shell(script: &str) -> LaunchSpec {
        LaunchSpec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            envs: vec![("AGT_BRIDGE_TEST".into(), "from-bridge".into())],
            env_remove: vec![],
            cwd: std::env::temp_dir(),
        }
    }

    #[cfg(unix)]
    async fn wait_for_screen(control: &Arc<dyn SessionControl>, needle: &str) -> SessionScreen {
        for _ in 0..200 {
            let screen = control.screen();
            if screen.lines.iter().any(|line| line.contains(needle)) {
                return screen;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!(
            "screen never showed {needle:?}: {:?}",
            control.screen().lines
        );
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_message_sent_through_the_bridge_reaches_the_program_and_its_reply_is_readable() {
        let bridge = SessionBridge::new();
        let control = bridge.control();
        assert!(control
            .send(SessionInput {
                text: Some("too early".into()),
                ..Default::default()
            })
            .await
            .is_err());

        let runner = bridge.clone();
        let spec = shell(
            r#"printf 'ready %s\n' "$AGT_BRIDGE_TEST"; read line; printf 'got:%s\n' "$line"; exit 7"#,
        );
        let run = tokio::task::spawn_blocking(move || {
            runner.run_with(spec, (60, 10), Box::new(std::io::sink()), None, false)
        });

        let before = wait_for_screen(&control, "ready from-bridge").await;
        assert_eq!((before.cols, before.rows), (60, 10));

        control
            .send(SessionInput {
                text: Some("run the tests".into()),
                submit: true,
                ..Default::default()
            })
            .await
            .unwrap();
        let after = wait_for_screen(&control, "got:run the tests").await;
        assert!(after.revision > before.revision);

        assert_eq!(run.await.unwrap().unwrap(), 7);
        let err = control
            .send(SessionInput {
                keys: vec![SessionKey::Enter],
                ..Default::default()
            })
            .await
            .unwrap_err();
        assert!(err.contains("ended"));
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_menu_choice_is_typed_not_pasted() {
        let bridge = SessionBridge::new();
        let control = bridge.control();
        let runner = bridge.clone();
        // Turn bracketed paste on like a real TUI, then show exactly which
        // bytes arrive: a pasted "1" would be wrapped in ESC[200~ … ESC[201~.
        let spec = shell(
            r#"printf '\033[?2004hmenu\n'; stty raw -echo; dd bs=1 count=1 2>/dev/null | od -An -c | tr -d ' \n'; printf ' <- got\r\n'"#,
        );
        let run = tokio::task::spawn_blocking(move || {
            runner.run_with(spec, (60, 10), Box::new(std::io::sink()), None, false)
        });
        wait_for_screen(&control, "menu").await;
        // Give the shell a moment to switch the terminal to raw mode.
        tokio::time::sleep(Duration::from_millis(200)).await;
        control
            .send(SessionInput {
                keystrokes: Some("1".into()),
                ..Default::default()
            })
            .await
            .unwrap();
        wait_for_screen(&control, "1 <- got").await;
        run.await.unwrap().unwrap();
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn the_program_starts_in_the_requested_directory_and_can_be_killed() {
        let dir = std::env::temp_dir().canonicalize().unwrap();
        let bridge = SessionBridge::new();
        let control = bridge.control();
        let runner = bridge.clone();
        let spec = shell("pwd; sleep 30");
        let run = tokio::task::spawn_blocking(move || {
            runner.run_with(spec, (120, 10), Box::new(std::io::sink()), None, false)
        });
        wait_for_screen(&control, &dir.to_string_lossy()).await;
        bridge.kill();
        let code = tokio::time::timeout(Duration::from_secs(5), run)
            .await
            .expect("kill must end the session")
            .unwrap()
            .unwrap();
        assert_ne!(code, 0);
    }
}
