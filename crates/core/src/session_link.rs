//! Live session link: the contract between an agent session that `agt`
//! launched inside its terminal bridge and the desktop session center.
//!
//! `agt` already runs a loopback gateway for every session it launches. When
//! the terminal bridge is on, that gateway also exposes two control routes
//! (send input, read the screen) and `agt` drops a small descriptor file so the
//! desktop app can find the session. Nothing here talks to the network or the
//! terminal; this module is only the shared types and the descriptor registry.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Header carrying the per-session control token.
pub const SESSION_TOKEN_HEADER: &str = "x-agentacle-token";
pub const SESSION_INPUT_PATH: &str = "/_agentacle/session/input";
pub const SESSION_SCREEN_PATH: &str = "/_agentacle/session/screen";

/// Directory (under the Agentacle data dir) holding one descriptor per live
/// bridged session.
pub const SESSION_REGISTRY_DIR: &str = "sessions";

/// How many reported conversation ids a descriptor keeps.
pub const MAX_AGENT_SESSION_IDS: usize = 8;

/// Longest text a single send may carry. Large enough for a pasted stack
/// trace, small enough that a runaway caller cannot flood the terminal.
pub const MAX_INPUT_CHARS: usize = 16_000;

/// How the desktop app reaches one live session. Written by `agt`, read by the
/// desktop app. The token only ever grants control of this one session and the
/// file is private to the user, like the terminal it describes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionDescriptor {
    pub session_id: String,
    /// Conversation ids the agent has reported from this terminal, oldest
    /// first, by the id a transcript would be stored under. An agent also
    /// reports ids for side work that never gets a transcript, so the
    /// conversation the terminal is in is the last of these that has one
    /// (see the desktop's session chat). Empty until `agt` has evidence.
    #[serde(default)]
    pub agent_session_ids: Vec<String>,
    pub agent_id: String,
    pub agent_name: String,
    pub pid: u32,
    pub port: u16,
    pub token: String,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub project_name: Option<String>,
    #[serde(default)]
    pub project_path: Option<String>,
    pub cwd: String,
    #[serde(default)]
    pub runtime_name: Option<String>,
    pub started_at: DateTime<Utc>,
}

/// A key that cannot be expressed as text. Kept to the handful an agent TUI
/// needs for confirming, cancelling and moving through a menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SessionKey {
    Enter,
    Escape,
    Tab,
    ShiftTab,
    Up,
    Down,
    Left,
    Right,
    Backspace,
    CtrlC,
}

impl SessionKey {
    /// The byte sequence a terminal sends for this key.
    pub fn bytes(self) -> &'static [u8] {
        match self {
            SessionKey::Enter => b"\r",
            SessionKey::Escape => b"\x1b",
            SessionKey::Tab => b"\t",
            SessionKey::ShiftTab => b"\x1b[Z",
            SessionKey::Up => b"\x1b[A",
            SessionKey::Down => b"\x1b[B",
            SessionKey::Right => b"\x1b[C",
            SessionKey::Left => b"\x1b[D",
            SessionKey::Backspace => b"\x7f",
            SessionKey::CtrlC => b"\x03",
        }
    }
}

/// One thing to type into a session, applied in field order: a pasted
/// message, typed characters, special keys, then (when `submit`) Enter.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInput {
    /// A message, delivered as one paste so its newlines stay newlines.
    #[serde(default)]
    pub text: Option<String>,
    /// Characters delivered as individual key presses. A menu that reacts to
    /// `1`, `y` or `n` reacts to a key press, not to pasted text.
    #[serde(default)]
    pub keystrokes: Option<String>,
    #[serde(default)]
    pub keys: Vec<SessionKey>,
    #[serde(default)]
    pub submit: bool,
}

/// Longest `keystrokes` a single send may carry; it is for menu choices.
pub const MAX_KEYSTROKES: usize = 32;

impl SessionInput {
    pub fn is_empty(&self) -> bool {
        self.text.as_deref().map_or(true, str::is_empty)
            && self.keystrokes.as_deref().map_or(true, str::is_empty)
            && self.keys.is_empty()
            && !self.submit
    }

    /// Whether the input respects the size limits.
    pub fn within_limits(&self) -> bool {
        self.text
            .as_deref()
            .map_or(true, |text| text.chars().count() <= MAX_INPUT_CHARS)
            && self
                .keystrokes
                .as_deref()
                .map_or(true, |keys| keys.chars().count() <= MAX_KEYSTROKES)
    }
}

/// What the session's terminal currently shows, as plain text.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionScreen {
    pub rows: u16,
    pub cols: u16,
    /// Visible rows, top to bottom, with trailing blank rows dropped.
    pub lines: Vec<String>,
    pub cursor_row: u16,
    pub cursor_col: u16,
    /// Increases whenever the terminal output changed, so a viewer can skip
    /// re-rendering an unchanged screen.
    pub revision: u64,
}

/// Session ids become file names, so only a conservative alphabet is allowed.
pub fn is_valid_session_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn descriptor_path(dir: &Path, session_id: &str) -> Option<PathBuf> {
    is_valid_session_id(session_id).then(|| dir.join(format!("{session_id}.json")))
}

/// Publish a descriptor. Written to a temp file first so a reader never sees a
/// half-written descriptor.
pub fn write_descriptor(dir: &Path, descriptor: &SessionDescriptor) -> std::io::Result<PathBuf> {
    let path = descriptor_path(dir, &descriptor.session_id).ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid session id")
    })?;
    std::fs::create_dir_all(dir)?;
    let body = serde_json::to_vec_pretty(descriptor)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    let temp = path.with_extension("json.tmp");
    write_private(&temp, &body)?;
    std::fs::rename(&temp, &path)?;
    Ok(path)
}

#[cfg(unix)]
fn write_private(path: &Path, body: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(body)
}

#[cfg(not(unix))]
fn write_private(path: &Path, body: &[u8]) -> std::io::Result<()> {
    // The per-user data directory is already private on Windows.
    std::fs::write(path, body)
}

pub fn remove_descriptor(dir: &Path, session_id: &str) {
    if let Some(path) = descriptor_path(dir, session_id) {
        let _ = std::fs::remove_file(path);
    }
}

pub fn read_descriptor(dir: &Path, session_id: &str) -> Option<SessionDescriptor> {
    let raw = std::fs::read(descriptor_path(dir, session_id)?).ok()?;
    serde_json::from_slice(&raw).ok()
}

/// Every readable descriptor, newest session first. Unreadable or foreign
/// files are skipped rather than reported: a stale file must never break the
/// session list.
pub fn list_descriptors(dir: &Path) -> Vec<SessionDescriptor> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut sessions: Vec<SessionDescriptor> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .filter_map(|path| std::fs::read(path).ok())
        .filter_map(|raw| serde_json::from_slice::<SessionDescriptor>(&raw).ok())
        .filter(|session| is_valid_session_id(&session.session_id))
        .collect();
    sessions.sort_by(|a, b| b.started_at.cmp(&a.started_at));
    sessions
}

#[cfg(test)]
mod tests {
    use super::*;

    fn descriptor(id: &str, started_at: &str) -> SessionDescriptor {
        SessionDescriptor {
            agent_session_ids: Vec::new(),
            session_id: id.into(),
            agent_id: "claude".into(),
            agent_name: "Claude Code".into(),
            pid: 42,
            port: 5000,
            token: "secret".into(),
            project_id: Some("/work/app".into()),
            project_name: Some("app".into()),
            project_path: Some("/work/app".into()),
            cwd: "/work/app".into(),
            runtime_name: None,
            started_at: started_at.parse().unwrap(),
        }
    }

    #[test]
    fn registry_round_trips_and_lists_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        write_descriptor(dir.path(), &descriptor("old", "2026-01-01T00:00:00Z")).unwrap();
        write_descriptor(dir.path(), &descriptor("new", "2026-01-02T00:00:00Z")).unwrap();
        std::fs::write(dir.path().join("junk.json"), b"not json").unwrap();
        std::fs::write(dir.path().join("note.txt"), b"ignored").unwrap();

        let ids: Vec<_> = list_descriptors(dir.path())
            .into_iter()
            .map(|session| session.session_id)
            .collect();
        assert_eq!(ids, ["new", "old"]);

        remove_descriptor(dir.path(), "new");
        assert!(read_descriptor(dir.path(), "new").is_none());
        assert_eq!(read_descriptor(dir.path(), "old").unwrap().pid, 42);
    }

    #[test]
    fn session_ids_cannot_escape_the_registry_directory() {
        let dir = tempfile::tempdir().unwrap();
        for bad in ["", "../x", "a/b", "a.b", "a b"] {
            assert!(!is_valid_session_id(bad), "{bad:?}");
            assert!(
                write_descriptor(dir.path(), &descriptor(bad, "2026-01-01T00:00:00Z")).is_err()
            );
        }
        assert!(list_descriptors(&dir.path().join("missing")).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn descriptor_is_private_to_the_user() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = write_descriptor(dir.path(), &descriptor("s1", "2026-01-01T00:00:00Z")).unwrap();
        let mode = std::fs::metadata(path).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0);
    }

    #[test]
    fn input_wire_format_is_stable() {
        let input: SessionInput =
            serde_json::from_str(r#"{"text":"go on","keys":["shift-tab","ctrl-c"],"submit":true}"#)
                .unwrap();
        assert_eq!(input.keys, [SessionKey::ShiftTab, SessionKey::CtrlC]);
        assert!(input.submit && !input.is_empty());
        assert!(SessionInput::default().is_empty());
        let choice: SessionInput = serde_json::from_str(r#"{"keystrokes":"1"}"#).unwrap();
        assert!(!choice.is_empty() && choice.within_limits());
        let flood = SessionInput {
            keystrokes: Some("y".repeat(MAX_KEYSTROKES + 1)),
            ..Default::default()
        };
        assert!(!flood.within_limits());
        assert_eq!(SessionKey::Enter.bytes(), b"\r");
    }
}
