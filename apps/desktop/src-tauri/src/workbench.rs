use agentacle_core::RuntimeStore;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[cfg(windows)]
mod claude_ide;

#[cfg(windows)]
pub(crate) fn bind_claude_ide(rows: &mut [WorkbenchSession]) {
    if let Some(home) = dirs::home_dir() {
        claude_ide::bind(&home.join(".claude"), rows);
    }
}

#[tauri::command]
pub async fn project_plan(project_id: String, agent_id: String) -> Result<Option<String>, String> {
    crate::v2::open_store()
        .and_then(|s| s.project_plan(&project_id, &agent_id))
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn set_project_plan(
    project_id: String,
    agent_id: String,
    runtime_id: Option<String>,
) -> Result<(), String> {
    let store = crate::v2::open_store().map_err(|err| err.to_string())?;
    if let Some(id) = &runtime_id {
        let runtime = store.get_runtime(id).await.map_err(|err| err.to_string())?;
        if runtime.agent_id != agent_id || !std::path::Path::new(&project_id).is_absolute() {
            return Err("Invalid project or runtime".into());
        }
    }
    store
        .set_project_plan(&project_id, &agent_id, runtime_id.as_deref())
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn list_usage_prices() -> Result<serde_json::Value, String> {
    crate::v2::open_store()
        .and_then(|s| s.list_usage_prices())
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn set_usage_price(price: agentacle_core::UsagePrice) -> Result<(), String> {
    crate::v2::open_store()
        .and_then(|s| s.set_usage_price(&price))
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn project_usage(
    since: Option<String>,
    until: Option<String>,
) -> Result<Vec<serde_json::Value>, String> {
    crate::v2::open_store()
        .and_then(|s| s.project_usage(since.as_deref(), until.as_deref()))
        .map_err(|err| err.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionAction {
    Terminal,
    OpenThread,
    Resume,
    Unavailable,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkbenchSession {
    pub agent_id: String,
    pub project_id: String,
    pub trace_project_id: String,
    pub session_id: String,
    pub title: Option<String>,
    pub health: &'static str,
    pub phase: &'static str,
    pub last_activity_at: String,
    pub activity_age_seconds: i64,
    pub action: SessionAction,
    #[serde(skip)]
    pub local: Option<(std::path::PathBuf, std::path::PathBuf)>,
    #[serde(skip)]
    pub terminal: Option<String>,
}

// Keep the shared monitor snapshot limited to explicit title metadata.
pub(crate) fn display_title(raw: &str) -> Option<String> {
    let title = raw.trim();
    let lower = title.to_ascii_lowercase();
    if title.is_empty()
        || title.chars().any(char::is_control)
        || [
            "sk-",
            "bearer ",
            "api_key",
            "apikey",
            "api-key",
            "token=",
            "secret=",
            "password=",
            "ghp_",
            "github_pat_",
        ]
        .iter()
        .any(|marker| lower.contains(marker))
        || title
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|s| s.len() >= 32)
    {
        return None;
    }
    Some(title.chars().take(160).collect())
}

pub(crate) fn load_session_titles(
    home: &std::path::Path,
    sessions: &mut [agentacle_core::LocalSession],
) {
    use rusqlite::{Connection, OpenFlags};
    use std::io::{BufRead, BufReader, Seek, SeekFrom};

    for (agent, path, sql) in [
        (
            "workbuddy",
            ".workbuddy/workbuddy.db",
            "SELECT coalesce(nullif(trim(custom_title), ''), title) FROM sessions WHERE id = ?1",
        ),
        (
            "codex",
            ".codex/state_5.sqlite",
            "SELECT name FROM threads WHERE id = ?1",
        ),
    ] {
        if !sessions.iter().any(|s| s.activity.agent_id == agent) {
            continue;
        }
        let Ok(db) = Connection::open_with_flags(home.join(path), OpenFlags::SQLITE_OPEN_READ_ONLY)
        else {
            continue;
        };
        let _ = db.busy_timeout(Duration::ZERO);
        let statement = db.prepare(sql).or_else(|error| {
            if agent == "codex" {
                db.prepare("SELECT title FROM threads WHERE id = ?1")
            } else {
                Err(error)
            }
        });
        let Ok(mut statement) = statement else {
            continue;
        };
        for session in sessions.iter_mut().filter(|s| s.activity.agent_id == agent) {
            session.title = statement
                .query_row([&session.activity.session_id], |row| {
                    row.get::<_, String>(0)
                })
                .ok()
                .and_then(|value| display_title(&value));
        }
    }

    // Codex appends renames to its index. Only the latest matching name wins.
    let mut missing: HashMap<_, _> = sessions
        .iter_mut()
        .filter(|s| s.activity.agent_id == "codex" && s.title.is_none())
        .map(|s| (s.activity.session_id.clone(), s))
        .collect();
    if !missing.is_empty() {
        if let Ok(mut file) = std::fs::File::open(home.join(".codex/session_index.jsonl")) {
            let _ = file.seek(SeekFrom::End(-1024 * 1024));
            for line in BufReader::new(file).lines().map_while(Result::ok) {
                let Ok(entry) = serde_json::from_str::<serde_json::Value>(&line) else {
                    continue;
                };
                let Some(id) = entry["id"].as_str() else {
                    continue;
                };
                if let Some(session) = missing.get_mut(id) {
                    session.title = entry["thread_name"].as_str().and_then(display_title);
                }
            }
        }
    }

    for session in sessions
        .iter_mut()
        .filter(|s| matches!(s.activity.agent_id.as_str(), "claude" | "deepseek-harness"))
    {
        let Ok(mut file) = std::fs::File::open(&session.file) else {
            continue;
        };
        let _ = file.seek(SeekFrom::End(-64 * 1024));
        for line in BufReader::new(file).lines().map_while(Result::ok) {
            if session.activity.agent_id == "deepseek-harness" {
                if line.contains("session/title") {
                    if let Ok(entry) = serde_json::from_str::<serde_json::Value>(&line) {
                        if entry["type"] == "session/title"
                            && entry["data"]["source"]["kind"] == "provider"
                        {
                            session.title = entry["data"]["title"].as_str().and_then(display_title);
                        }
                    }
                }
                continue;
            }
            if !line.contains("customTitle") && !line.contains("aiTitle") {
                continue;
            }
            let Ok(entry) = serde_json::from_str::<serde_json::Value>(&line) else {
                continue;
            };
            if entry["sessionId"].as_str() != Some(&session.activity.session_id) {
                continue;
            }
            match entry["type"].as_str() {
                Some("custom-title") => {
                    session.title = entry["customTitle"].as_str().and_then(display_title)
                }
                Some("ai-title") if session.title.is_none() => {
                    session.title = entry["aiTitle"].as_str().and_then(display_title);
                }
                _ => {}
            }
        }
    }
}

pub(crate) fn workbuddy_thread_url(id: &str) -> Option<String> {
    (id.len() == 36 && uuid::Uuid::parse_str(id).is_ok()).then(|| format!("workbuddy://chat/{id}"))
}

impl WorkbenchSession {
    pub fn bind(&mut self, session: &agentacle_core::LocalSession) {
        if uuid::Uuid::parse_str(&self.session_id).is_err() || self.session_id.len() != 36 {
            return;
        }
        self.action = match self.agent_id.as_str() {
            "workbuddy" => SessionAction::OpenThread,
            "codex" if !session.codex_cli => SessionAction::OpenThread,
            "codex" | "claude"
                if cfg!(windows)
                    && matches!(self.health, "green" | "red" | "gray")
                    && self.phase != "unknown"
                    && session.cwd.is_absolute() =>
            {
                SessionAction::Resume
            }
            // A second CLI cannot answer a live permission or input prompt.
            "codex" => SessionAction::OpenThread,
            _ => return,
        };
        self.local = Some((session.file.clone(), session.cwd.clone()));
    }

    pub(crate) fn thread_url(&self) -> Option<String> {
        if self.action != SessionAction::OpenThread || self.local.is_none() {
            return None;
        }
        match self.agent_id.as_str() {
            "codex" => Some(format!("codex://threads/{}", self.session_id)),
            "workbuddy" => workbuddy_thread_url(&self.session_id),
            _ => None,
        }
    }

    fn open(&self, app: &tauri::AppHandle) -> bool {
        if let Some(id) = &self.terminal {
            return agentacle_core::terminal::TerminalSession::focus(id);
        }
        #[cfg(windows)]
        if self.agent_id == "claude" && self.action == SessionAction::Terminal {
            return dirs::home_dir()
                .is_some_and(|home| claude_ide::focus_cli(&home.join(".claude"), self));
        }
        #[cfg(windows)]
        if self.agent_id == "claude" && self.action == SessionAction::OpenThread {
            return dirs::home_dir()
                .is_some_and(|home| claude_ide::focus(&home.join(".claude"), &self.project_id));
        }
        // `cwd` is only needed to resume in a new console, which is Windows-only.
        #[cfg_attr(not(windows), allow(unused_variables))]
        let Some((file, cwd)) = &self.local
        else {
            return false;
        };
        if !file.is_file() {
            return false;
        }
        match self.action {
            SessionAction::OpenThread => {
                use tauri_plugin_shell::ShellExt;
                let Some(url) = self.thread_url() else {
                    return false;
                };
                #[allow(deprecated)]
                app.shell().open(url, None).is_ok()
            }
            #[cfg(windows)]
            SessionAction::Resume => {
                use std::os::windows::process::CommandExt;
                let Some(executable) = agentacle_takeover::resolve_official(&self.agent_id) else {
                    return false;
                };
                if !executable.is_absolute() || !cwd.is_dir() {
                    return false;
                }
                let mut command = match self.agent_id.as_str() {
                    "codex" => {
                        let mut command = std::process::Command::new(executable);
                        command
                            .args(["resume", &self.session_id])
                            .creation_flags(0x10); // CREATE_NEW_CONSOLE
                        command
                    }
                    "claude" => {
                        let Some(system) = std::env::var_os("SystemRoot") else {
                            return false;
                        };
                        let mut command = std::process::Command::new(
                            std::path::PathBuf::from(system).join("System32/cmd.exe"),
                        );
                        // START allocates all three console handles instead of inheriting GUI pipes.
                        // Only expand the executable and UUID after the inner cmd parses operators.
                        command.env("AGENTACLE_CLAUDE_EXE", executable)
                            .env("AGENTACLE_RESUME_ID", &self.session_id)
                            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW for the launcher only
                            .args(["/d", "/v:off", "/s", "/c"])
                            .raw_arg(r#"start "" "%SystemRoot%\System32\cmd.exe" /d /v:on /s /c "("!AGENTACLE_CLAUDE_EXE!" --resume !AGENTACLE_RESUME_ID! || pause)""#);
                        command
                    }
                    _ => return false,
                };
                command.current_dir(cwd).spawn().is_ok()
            }
            _ => false,
        }
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceEntry {
    agent_id: String,
    project_id: String,
    project_name: String,
    session_id: String,
    title: Option<String>,
    last_activity_at: String,
    completed: bool,
}

pub(crate) fn session_list_title(
    home: Option<&std::path::Path>,
    session: &agentacle_core::LocalSession,
) -> Option<String> {
    home.and_then(|home| agentacle_core::session_trace::chat_title(home, session))
        .or_else(|| session.title.clone())
}

impl TraceEntry {
    fn from_session(home: Option<&std::path::Path>, s: agentacle_core::LocalSession) -> Self {
        Self {
            title: session_list_title(home, &s),
            agent_id: s.activity.agent_id,
            project_id: project_key(&s.activity.project_path),
            project_name: s.activity.project_name,
            session_id: s.activity.session_id,
            last_activity_at: s.activity.last_activity_at.to_rfc3339(),
            completed: s.activity.state == agentacle_core::AgentSessionState::Completed,
        }
    }
}

#[derive(serde::Serialize)]
#[serde(untagged)]
pub enum TraceResponse {
    Sessions(Vec<TraceEntry>),
    Trace(agentacle_core::session_trace::Trace),
}

// Only look up files in the monitor's discovery set. Webview input never becomes a path.
#[tauri::command]
pub async fn session_trace(
    agent_id: Option<String>,
    project_id: Option<String>,
    session_id: Option<String>,
) -> Result<TraceResponse, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut sessions = crate::monitor_widget::session_activity_snapshot()
            .into_iter()
            .filter(|s| supports_local_trace(&s.activity.agent_id));
        if agent_id.is_none() && project_id.is_none() && session_id.is_none() {
            let home = dirs::home_dir();
            return Ok(TraceResponse::Sessions(
                sessions
                    .map(|s| TraceEntry::from_session(home.as_deref(), s))
                    .collect(),
            ));
        }
        let session = sessions
            .find(|s| {
                agent_id.as_ref() == Some(&s.activity.agent_id)
                    && session_id.as_ref() == Some(&s.activity.session_id)
                    && project_id.as_deref().is_some_and(|id| {
                        id == project_key(&s.activity.project_path)
                            || id == s.activity.project_path.to_string_lossy()
                    })
            })
            .ok_or("Session unavailable")?;
        let home = dirs::home_dir().ok_or("Home unavailable")?;
        agentacle_core::session_trace::read(&home, &session)
            .map(TraceResponse::Trace)
            .map_err(|_| "Trace unavailable".to_owned())
    })
    .await
    .map_err(|_| "Trace unavailable".to_owned())?
}

fn supports_local_trace(agent: &str) -> bool {
    matches!(agent, "claude" | "codex" | "workbuddy" | "deepseek-harness")
}

#[test]
fn recent_completions_show_first_requests_for_sessions_in_the_same_project() {
    use serde_json::json;
    use std::fs;

    let temp = tempfile::tempdir().unwrap();
    let home = temp.path();
    let cwd = home.join("agentacle");
    fs::create_dir_all(&cwd).unwrap();
    for (folder, request) in [
        (
            ".codex/sessions",
            json!({"type":"event_msg","payload":{"type":"user_message","message":"检查列表"}}),
        ),
        (
            ".workbuddy/projects/p",
            json!({"type":"message","role":"user","content":"<user_query>同步目录</user_query>"}),
        ),
    ] {
        let dir = home.join(folder);
        fs::create_dir_all(&dir).unwrap();
        let meta = json!({"cwd":cwd,"sessionId":"one"});
        fs::write(dir.join("one.jsonl"), format!("{meta}\n{request}\n")).unwrap();
    }
    let sessions = agentacle_core::discover_local_sessions(home);
    assert_eq!(sessions.len(), 2);
    for mut session in sessions {
        session.activity.state = agentacle_core::AgentSessionState::Completed;
        session.title = Some("agentacle".into());
        let entry = TraceEntry::from_session(Some(home), session);
        assert!(entry.completed);
        assert_eq!(entry.project_name, "agentacle");
        let expected = match entry.agent_id.as_str() {
            "codex" => "检查列表",
            "workbuddy" => "同步目录",
            _ => unreachable!(),
        };
        assert_eq!(entry.title.as_deref(), Some(expected));
    }
}

#[test]
fn harness_is_available_for_local_trace_without_gateway_logs() {
    assert!(supports_local_trace("deepseek-harness"));
    assert!(!supports_local_trace("deepseek"));
}

pub(crate) fn project_key(path: &std::path::Path) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

// Recheck the exact row on click. A refresh must never turn a focus
// request into a new process, or supply a directory from the webview.
#[tauri::command]
pub async fn focus_terminal(
    app: tauri::AppHandle,
    session_id: String,
    agent_id: Option<String>,
    project_id: Option<String>,
    action: Option<SessionAction>,
) -> bool {
    if agent_id.is_none() && project_id.is_none() && action.is_none() {
        return agentacle_core::terminal::TerminalSession::focus(&session_id);
    }
    // Historical WorkBuddy tasks can outlive the monitor's active-session window.
    if agent_id.as_deref() == Some("workbuddy") && action == Some(SessionAction::OpenThread) {
        use tauri_plugin_shell::ShellExt;
        let Some(project) = project_id else {
            return false;
        };
        let Ok(Some(url)) = tauri::async_runtime::spawn_blocking(move || {
            crate::session_chat::workbuddy_url(project, session_id)
        })
        .await
        else {
            return false;
        };
        #[allow(deprecated)]
        return app.shell().open(url, None).is_ok();
    }
    let Ok(snapshot) = crate::monitor_widget::monitor_snapshot().await else {
        return false;
    };
    snapshot
        .sessions
        .iter()
        .find(|s| {
            Some(&s.agent_id) == agent_id.as_ref()
                && Some(&s.project_id) == project_id.as_ref()
                && s.session_id == session_id
                && Some(s.action) == action
        })
        .is_some_and(|session| session.open(&app))
}

static MUTED: OnceLock<Mutex<HashMap<(String, String), Instant>>> = OnceLock::new();

#[tauri::command]
pub fn project_mute(
    project_id: String,
    agent_id: String,
    muted: Option<bool>,
) -> Result<bool, String> {
    let mut entries = MUTED
        .get_or_init(Default::default)
        .lock()
        .map_err(|_| "Mute state unavailable")?;
    let now = Instant::now();
    entries.retain(|_, end| *end > now);
    let key = (agent_id, project_id);
    match muted {
        Some(true) => {
            entries.insert(key.clone(), now + Duration::from_secs(1800));
        }
        Some(false) => {
            entries.remove(&key);
        }
        None => {}
    }
    Ok(entries.contains_key(&key))
}
