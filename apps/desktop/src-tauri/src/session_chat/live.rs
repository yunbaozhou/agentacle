//! Live link: reply in the terminal a conversation is already running in.
//!
//! A conversation open in a terminal cannot be resumed by a second process
//! while it is working or waiting on a prompt. When `agt` bridges that
//! terminal it publishes a descriptor (port + token) and exposes two control
//! routes on the session's own gateway; this module relays to them. The
//! token never reaches the webview, which addresses a session only by the
//! same `Target` it uses for everything else.
use super::{Result, Target};
use agentacle_core::session_link::{
    self, SessionDescriptor, SessionInput, SessionScreen, SESSION_INPUT_PATH, SESSION_REGISTRY_DIR,
    SESSION_SCREEN_PATH, SESSION_TOKEN_HEADER,
};
use chrono::{DateTime, Utc};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Mutex, OnceLock},
    time::Duration,
};

/// Ids `agt` gives its terminals. A target carrying one addresses a bridged
/// terminal that is not tied to a listed conversation yet.
const TERMINAL_PREFIX: &str = "cli-session-";
const ENDED: &str = "liveEnded";

pub(super) fn is_terminal(target: &Target) -> bool {
    target.session_id.starts_with(TERMINAL_PREFIX)
}

fn registry_dir() -> Option<PathBuf> {
    Some(crate::data_dir().ok()?.join(SESSION_REGISTRY_DIR))
}

fn client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            // Sessions are on loopback; never route these through a proxy.
            .no_proxy()
            .connect_timeout(Duration::from_millis(500))
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap_or_default()
    })
}

/// A session whose port no longer accepts connections ended without cleaning
/// up (crash, killed terminal).
async fn is_reachable(descriptor: &SessionDescriptor) -> bool {
    let address = (std::net::Ipv4Addr::LOCALHOST, descriptor.port);
    matches!(
        tokio::time::timeout(
            Duration::from_millis(400),
            tokio::net::TcpStream::connect(address)
        )
        .await,
        Ok(Ok(_))
    )
}

/// Every bridged terminal that still answers. Descriptors left behind by a
/// session that died are removed so they stop being offered.
async fn terminals() -> Vec<SessionDescriptor> {
    let Some(dir) = registry_dir() else {
        return Vec::new();
    };
    let mut live = Vec::new();
    for descriptor in session_link::list_descriptors(&dir) {
        if is_reachable(&descriptor).await {
            live.push(descriptor);
        } else {
            session_link::remove_descriptor(&dir, &descriptor.session_id);
        }
    }
    live
}

/// A bridged terminal and the conversation it is in.
pub(super) struct Terminal {
    pub(super) descriptor: SessionDescriptor,
    /// `None` while the terminal is not tied to a conversation that can be
    /// listed: nothing sent yet, an agent whose history is not readable, or
    /// one that reports no id.
    pub(super) conversation: Option<String>,
}

/// When each conversation last ended, as its agent's hooks reported it.
fn ended() -> &'static Mutex<HashMap<(String, String), DateTime<Utc>>> {
    static ENDED: OnceLock<Mutex<HashMap<(String, String), DateTime<Utc>>>> = OnceLock::new();
    ENDED.get_or_init(Default::default)
}

/// A lifecycle hook fired for a conversation. An agent ends a conversation
/// when it exits, and also when the user clears or starts a new one inside
/// it; the terminal then stays open with no conversation the agent has named
/// yet. Any later event for the same conversation means it is back.
pub(crate) fn note_hook(agent_id: &str, session_id: &str, event_name: &str) {
    let Ok(mut ended) = ended().lock() else {
        return;
    };
    let key = (agent_id.to_owned(), session_id.to_owned());
    if event_name == "SessionEnd" {
        if ended.len() >= 1024 {
            ended.clear();
        }
        ended.insert(key, Utc::now());
    } else {
        ended.remove(&key);
    }
}

/// Whether the terminal has left this conversation: it ended after the
/// terminal started and nothing has been heard from it since. A terminal
/// started later (`--resume`) is a new claim on it.
fn left(descriptor: &SessionDescriptor, id: &str) -> bool {
    ended().lock().is_ok_and(|ended| {
        ended
            .get(&(descriptor.agent_id.clone(), id.to_owned()))
            .is_some_and(|at| descriptor.started_at <= *at)
    })
}

/// The conversation a terminal is in: the most recent id its agent reported
/// that is a readable conversation. Agents also report ids for side work that
/// never gets a transcript, and those must not hide the real one. If that
/// conversation has ended in this terminal, the terminal is in none: falling
/// back to an older one would be a guess. Nothing here is inferred from
/// "same folder" either: a message typed into the wrong conversation cannot
/// be taken back.
fn conversation(
    descriptor: &SessionDescriptor,
    readable: &HashSet<(String, String)>,
) -> Option<String> {
    descriptor
        .agent_session_ids
        .iter()
        .rev()
        .find(|id| readable.contains(&(descriptor.agent_id.clone(), (*id).clone())))
        .filter(|id| !left(descriptor, id))
        .cloned()
}

async fn readable(refresh: bool) -> HashSet<(String, String)> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::monitor_widget::session_inventory(refresh)
            .into_iter()
            .map(|session| (session.activity.agent_id, session.activity.session_id))
            .collect()
    })
    .await
    .unwrap_or_default()
}

/// True the first time a conversation id is asked about. Lets the caller do
/// something once per id (re-read the inventory) without doing it on every
/// poll for an id that never becomes a conversation.
fn first_sighting(agent_id: &str, agent_session_id: &str) -> bool {
    static SEEN: OnceLock<Mutex<HashSet<(String, String)>>> = OnceLock::new();
    let Ok(mut seen) = SEEN.get_or_init(Default::default).lock() else {
        return false;
    };
    if seen.len() >= 512 {
        seen.clear();
    }
    seen.insert((agent_id.to_owned(), agent_session_id.to_owned()))
}

/// Every bridged terminal with the conversation it is in.
pub(super) async fn bound_terminals() -> Vec<Terminal> {
    let terminals = terminals().await;
    let mut known = readable(false).await;
    // A conversation an agent has just named may be newer than the cached
    // inventory. Look again, once per id, so its terminal is tied to it now
    // rather than when the cache expires.
    let just_named = terminals.iter().any(|descriptor| {
        descriptor.agent_session_ids.iter().any(|id| {
            !known.contains(&(descriptor.agent_id.clone(), id.clone()))
                && first_sighting(&descriptor.agent_id, id)
        })
    });
    if just_named {
        known = readable(true).await;
    }
    terminals
        .into_iter()
        .map(|descriptor| Terminal {
            conversation: conversation(&descriptor, &known),
            descriptor,
        })
        .collect()
}

impl Terminal {
    /// Whether this is the terminal `target` addresses.
    pub(super) fn serves(&self, target: &Target) -> bool {
        self.descriptor.agent_id == target.agent_id
            && if is_terminal(target) {
                self.descriptor.session_id == target.session_id
            } else {
                self.conversation.as_deref() == Some(target.session_id.as_str())
            }
    }
}

pub(super) async fn find(target: &Target) -> Option<SessionDescriptor> {
    bound_terminals()
        .await
        .into_iter()
        .filter(|terminal| terminal.serves(target))
        .map(|terminal| terminal.descriptor)
        // Two terminals on one conversation: the one started last is the one
        // the user is working in.
        .max_by_key(|descriptor| descriptor.started_at)
}

fn url(descriptor: &SessionDescriptor, path: &str) -> String {
    format!("http://127.0.0.1:{}{path}", descriptor.port)
}

pub(super) async fn screen(target: &Target) -> Result<SessionScreen> {
    let descriptor = find(target).await.ok_or(ENDED)?;
    let response = client()
        .get(url(&descriptor, SESSION_SCREEN_PATH))
        .header(SESSION_TOKEN_HEADER, &descriptor.token)
        .send()
        .await
        .map_err(|_| ENDED)?;
    if !response.status().is_success() {
        return Err(ENDED);
    }
    response.json().await.map_err(|_| ENDED)
}

pub(super) async fn input(target: &Target, input: &SessionInput) -> Result<()> {
    if input.is_empty() {
        return Err("invalid");
    }
    if !input.within_limits() {
        return Err("liveLimit");
    }
    let descriptor = find(target).await.ok_or(ENDED)?;
    let response = client()
        .post(url(&descriptor, SESSION_INPUT_PATH))
        .header(SESSION_TOKEN_HEADER, &descriptor.token)
        .json(input)
        .send()
        .await
        .map_err(|_| ENDED)?;
    if response.status().is_success() {
        Ok(())
    } else {
        Err(ENDED)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn descriptor(agent_session_ids: &[&str], port: u16) -> SessionDescriptor {
        SessionDescriptor {
            session_id: "cli-session-1-2".into(),
            agent_session_ids: agent_session_ids.iter().map(|id| id.to_string()).collect(),
            agent_id: "claude".into(),
            agent_name: "Claude Code".into(),
            pid: 7,
            port,
            token: "agt-secret-token".into(),
            project_id: Some("/work/app".into()),
            project_name: Some("app".into()),
            project_path: Some("/work/app".into()),
            cwd: "/work/app".into(),
            runtime_name: None,
            started_at: "2026-01-01T00:00:00Z".parse().unwrap(),
        }
    }

    fn target(agent: &str, session: &str) -> Target {
        Target {
            agent_id: agent.into(),
            project_id: "/work/app".into(),
            session_id: session.into(),
        }
    }

    fn terminal(ids: &[&str], readable: &[(&str, &str)]) -> Terminal {
        let descriptor = descriptor(ids, 1);
        let readable = readable
            .iter()
            .map(|(agent, id)| (agent.to_string(), id.to_string()))
            .collect();
        Terminal {
            conversation: conversation(&descriptor, &readable),
            descriptor,
        }
    }

    #[test]
    fn a_conversation_is_only_tied_to_the_terminal_that_reported_it() {
        let bound = terminal(&["main"], &[("claude", "main"), ("claude", "other")]);
        assert!(bound.serves(&target("claude", "main")));
        // Same folder and agent, different conversation.
        assert!(!bound.serves(&target("claude", "other")));
        assert!(!bound.serves(&target("codex", "main")));
        // A terminal that has not reported a conversation is never guessed,
        // but is still reachable as itself.
        let unbound = terminal(&[], &[("claude", "main")]);
        assert!(!unbound.serves(&target("claude", "main")));
        assert!(unbound.serves(&target("claude", "cli-session-1-2")));
        assert!(!unbound.serves(&target("claude", "cli-session-9-9")));
    }

    #[test]
    fn the_terminal_is_in_the_latest_reported_conversation_that_has_a_transcript() {
        let readable = [("claude", "first"), ("claude", "second"), ("codex", "side")];
        // Side work reported after the conversation does not hide it, even
        // when another agent has a conversation under that id.
        assert_eq!(
            terminal(&["first", "side"], &readable)
                .conversation
                .as_deref(),
            Some("first")
        );
        // The user moved on: only the conversation they are in now is live.
        let moved = terminal(&["first", "side", "second"], &readable);
        assert_eq!(moved.conversation.as_deref(), Some("second"));
        assert!(!moved.serves(&target("claude", "first")));
        // Nothing readable yet.
        assert_eq!(terminal(&["side"], &readable).conversation, None);
    }

    #[test]
    fn a_conversation_that_ended_in_the_terminal_is_no_longer_live_there() {
        // Ids unique to this test: the record of ended conversations is shared.
        let readable = [("claude", "ended-a"), ("claude", "ended-b")];
        let in_a = || terminal(&["ended-a"], &readable).conversation;
        assert_eq!(in_a().as_deref(), Some("ended-a"));
        // `/clear`: the agent ends the conversation and has not named the
        // next one. Not live anywhere, rather than guessed.
        note_hook("claude", "ended-a", "SessionEnd");
        assert_eq!(in_a(), None);
        // The next conversation is named: the terminal is in that one, and
        // the old one stays out even though it is still listed.
        let moved = terminal(&["ended-a", "ended-b"], &readable);
        assert_eq!(moved.conversation.as_deref(), Some("ended-b"));
        // The user came back to it in the same terminal.
        note_hook("claude", "ended-a", "UserPromptSubmit");
        assert_eq!(in_a().as_deref(), Some("ended-a"));
        // A terminal started after it ended (`--resume`) is live at once.
        note_hook("claude", "ended-a", "SessionEnd");
        let mut resumed = descriptor(&["ended-a"], 1);
        resumed.started_at = Utc::now() + chrono::Duration::seconds(1);
        let readable = HashSet::from([("claude".to_string(), "ended-a".to_string())]);
        assert_eq!(
            conversation(&resumed, &readable).as_deref(),
            Some("ended-a")
        );
        note_hook("claude", "ended-a", "UserPromptSubmit");
    }

    #[test]
    fn an_id_is_looked_up_again_only_once() {
        assert!(first_sighting("claude", "first-sighting-test"));
        assert!(!first_sighting("claude", "first-sighting-test"));
        assert!(first_sighting("codex", "first-sighting-test"));
    }

    #[tokio::test]
    async fn a_session_that_stopped_listening_is_unreachable() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let descriptor = descriptor(&[], port);
        assert!(is_reachable(&descriptor).await);
        drop(listener);
        assert!(!is_reachable(&descriptor).await);
    }

    #[tokio::test]
    async fn input_is_checked_before_any_terminal_is_contacted() {
        let nowhere = target("claude", "cli-session-0-0");
        assert_eq!(
            input(&nowhere, &SessionInput::default()).await,
            Err("invalid")
        );
        let long = SessionInput {
            text: Some("x".repeat(session_link::MAX_INPUT_CHARS + 1)),
            ..Default::default()
        };
        assert_eq!(input(&nowhere, &long).await, Err("liveLimit"));
    }
}
