//! Read-only discovery of active projects from local JSONL metadata.
//! Agentacle uses working directories, event metadata and timestamps. Prompt and
//! response content is never retained or returned.

use std::collections::HashSet;
use std::fs;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSessionActivity {
    pub agent_id: String,
    pub session_id: String,
    pub project_path: PathBuf,
    pub project_name: String,
    pub state: AgentSessionState,
    pub phase: String,
    pub last_activity_at: DateTime<Utc>,
    /// Monotonically increasing counter bumped by hook events at each
    /// conversation-turn boundary (UserPromptSubmit, SessionStart).
    /// File-scan activities leave this at 0.  The attention tracker uses
    /// it to detect "new turn, same terminal colour" re-triggers.
    #[serde(default)]
    pub hook_generation: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentSessionState {
    Running,
    WaitingInput,
    WaitingPermission,
    Retrying,
    Completed,
    Cancelled,
    Failed,
    Unknown,
}

pub fn discover_agent_session_activity(home: &Path) -> Vec<AgentSessionActivity> {
    discover_local_sessions(home)
        .into_iter()
        .map(|session| session.activity)
        .collect()
}

/// Keep launch metadata local. The monitor groups by repository, but CLI
/// resume needs the original working directory, including subdirectories.
#[derive(Clone)]
pub struct LocalSession {
    pub activity: AgentSessionActivity,
    pub cwd: PathBuf,
    pub file: PathBuf,
    pub codex_cli: bool,
    pub title: Option<String>,
}

pub fn discover_local_sessions(home: &Path) -> Vec<LocalSession> {
    let mut activities = Vec::new();
    scan_agent_sessions(
        &home.join(".codex").join("sessions"),
        "codex",
        &mut activities,
    );
    scan_agent_sessions(
        &home.join(".claude").join("projects"),
        "claude",
        &mut activities,
    );
    for (agent, directory) in [
        ("workbuddy", ".workbuddy/projects"),
        ("codebuddy", ".codebuddy/projects"),
        ("deepseek", ".deepseek/projects"),
        ("deepseek", ".deepseek/sessions"),
        ("deepseek-harness", ".agentacle/harness/sessions"),
    ] {
        let root = home.join(directory);
        if root.is_dir() {
            scan_agent_sessions(&root, agent, &mut activities);
        }
    }
    let canonical_home =
        normalize_path(&home.canonicalize().unwrap_or_else(|_| home.to_path_buf()));
    activities.retain(|session| session.activity.project_path != canonical_home);
    activities.sort_by(|a, b| {
        b.activity
            .last_activity_at
            .cmp(&a.activity.last_activity_at)
    });
    activities
}

fn scan_agent_sessions(root: &Path, agent_id: &str, output: &mut Vec<LocalSession>) {
    let mut files = Vec::new();
    let skip_subagents = matches!(agent_id, "claude" | "workbuddy" | "codebuddy" | "deepseek");
    collect_jsonl_files(root, &mut files, skip_subagents);
    files.sort_by_key(|path| {
        fs::metadata(path)
            .and_then(|metadata| metadata.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH)
    });

    for path in files.into_iter().rev().take(64) {
        if let Some(activity) = parse_session_metadata(&path, agent_id) {
            output.push(activity);
        }
    }
}

fn collect_jsonl_files(directory: &Path, files: &mut Vec<PathBuf>, skip_subagents: bool) {
    let Ok(entries) = fs::read_dir(directory) else {
        eprintln!(
            "[Agentacle:monitor] session directory not found: {}",
            directory.display()
        );
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            // A child finishing must not turn its still-running parent green.
            if !skip_subagents || entry.file_name() != "subagents" {
                collect_jsonl_files(&path, files, skip_subagents);
            }
        } else if path.extension().and_then(|value| value.to_str()) == Some("jsonl") {
            files.push(path);
        }
    }
}

pub(crate) fn parse_session_metadata(path: &Path, agent_id: &str) -> Option<LocalSession> {
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    let reader = BufReader::new(fs::File::open(path).ok()?);
    for line in reader.lines().take(128).flatten() {
        let Ok(value) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let cwd = value
            .get("cwd")
            .and_then(Value::as_str)
            .or_else(|| value.pointer("/payload/cwd").and_then(Value::as_str))
            .or_else(|| {
                value
                    .pointer("/payload/session_meta/cwd")
                    .and_then(Value::as_str)
            })
            .or_else(|| value.pointer("/session_meta/cwd").and_then(Value::as_str));
        let Some(cwd) = cwd.map(str::trim).filter(|cwd| !cwd.is_empty()) else {
            continue;
        };
        let project_path = find_project_root(Path::new(cwd));
        let project_name = project_path.file_name()?.to_string_lossy().to_string();
        let session_id = if agent_id == "deepseek-harness" {
            // Only the primary session in Agentacle's isolated headless profile.
            let id = value["id"].as_str()?;
            if value["type"] != "session"
                || value["delegationDepth"] != 0
                || !Path::new(cwd).is_absolute()
                || path.parent()?.file_name()?.to_str()? != id
                || crate::session_chat::arguments(agent_id, Some(id)).is_none()
            {
                return None;
            }
            id.to_owned()
        } else {
            value
                .get("sessionId")
                .and_then(Value::as_str)
                .or_else(|| value.pointer("/payload/id").and_then(Value::as_str))
                .or_else(|| {
                    value
                        .pointer("/payload/session_meta/id")
                        .and_then(Value::as_str)
                })
                .map(str::to_string)
                .or_else(|| {
                    path.file_stem()
                        .map(|value| value.to_string_lossy().to_string())
                })?
        };
        let (state, phase, last_activity_at) =
            parse_latest_session_state(path, agent_id, DateTime::<Utc>::from(modified));
        return Some(LocalSession {
            cwd: PathBuf::from(cwd),
            file: path.to_owned(),
            title: None,
            codex_cli: value.pointer("/payload/source").and_then(Value::as_str) == Some("cli"),
            activity: AgentSessionActivity {
                agent_id: agent_id.to_string(),
                session_id,
                project_path,
                project_name,
                state,
                phase,
                last_activity_at,
                hook_generation: 0,
            },
        });
    }
    eprintln!(
        "[Agentacle:monitor] no cwd found in session file: {}",
        path.display()
    );
    None
}

fn parse_latest_session_state(
    path: &Path,
    agent_id: &str,
    fallback_time: DateTime<Utc>,
) -> (AgentSessionState, String, DateTime<Utc>) {
    const MAX_TAIL_BYTES: u64 = 512 * 1024;

    let Ok(mut file) = fs::File::open(path) else {
        return (AgentSessionState::Unknown, "unknown".into(), fallback_time);
    };
    let length = file.metadata().map(|metadata| metadata.len()).unwrap_or(0);
    let offset = length.saturating_sub(MAX_TAIL_BYTES);
    if file.seek(SeekFrom::Start(offset)).is_err() {
        return (AgentSessionState::Unknown, "unknown".into(), fallback_time);
    }

    let mut reader = BufReader::new(file);
    if offset > 0 {
        let mut partial = String::new();
        let _ = reader.read_line(&mut partial);
    }

    let mut latest = None;
    let mut questions = crate::session_chat::questions::Pending::default();
    let mut claude_background = ClaudeBackgroundTracker::default();
    let mut workbuddy_calls = HashSet::new();
    for line in reader.lines().map_while(Result::ok) {
        let Ok(value) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if agent_id == "claude" {
            claude_background.observe(&value);
        } else if agent_id == "codex" {
            questions.observe(&value);
        }
        let Some((mut state, mut phase)) = classify_session_event(&value, agent_id) else {
            continue;
        };
        if agent_id == "workbuddy" {
            // Parallel tools finish independently. A result closes only its own call.
            if matches!(
                state,
                AgentSessionState::Completed
                    | AgentSessionState::Cancelled
                    | AgentSessionState::Failed
            ) || (value["type"] == "message" && value["role"] == "user")
                || value["type"] == "acp-terminal-state"
            {
                workbuddy_calls.clear();
            } else if let Some(id) = value["callId"].as_str().filter(|id| !id.is_empty()) {
                if value["type"] == "function_call" && phase == "running_tool" {
                    workbuddy_calls.insert(id.to_owned());
                } else if value["type"] == "function_call_result" {
                    workbuddy_calls.remove(id);
                }
            }
            if state == AgentSessionState::Running && !workbuddy_calls.is_empty() {
                phase = "workbuddy_pending_tool";
            }
        }
        if !questions.is_empty() && state == AgentSessionState::Running {
            state = AgentSessionState::WaitingInput;
            phase = "waiting_for_input";
        }
        // A duration record closes the turn even when its final answer was an API error.
        if agent_id == "claude"
            && value["subtype"] == "turn_duration"
            && matches!(latest, Some((AgentSessionState::Failed, _, _)))
        {
            continue;
        }
        if agent_id == "claude"
            && claude_background.running()
            && matches!(
                state,
                AgentSessionState::Running | AgentSessionState::Completed
            )
        {
            state = AgentSessionState::Running;
            phase = "running_tool";
        }
        let timestamp = value
            .get("timestamp")
            .and_then(Value::as_str)
            .and_then(|value| DateTime::parse_from_rfc3339(value).ok())
            .map(|value| value.with_timezone(&Utc))
            .or_else(|| DateTime::from_timestamp_millis(value.get("timestamp")?.as_i64()?))
            .unwrap_or(fallback_time);
        latest = Some((state, phase.to_string(), timestamp));
    }

    if latest.is_none() {
        eprintln!(
            "[Agentacle:monitor] no classified events in {} ({agent_id})",
            path.display()
        );
    }
    latest.unwrap_or((AgentSessionState::Unknown, "unknown".into(), fallback_time))
}

#[derive(Default)]
struct ClaudeBackgroundTracker {
    /// Monitor tool-use IDs awaiting a tool_result to inspect content.
    pending_monitor_ids: HashSet<String>,
    /// Bash `run_in_background` tool-use IDs awaiting a tool_result.
    pending_bash_bg_ids: HashSet<String>,
    /// Active background Monitor tools waiting for debug output.
    monitor_waits: usize,
    /// Active Bash `run_in_background` shells still executing.
    bash_bg_active: usize,
}

impl ClaudeBackgroundTracker {
    /// Whether any background activity is still unresolved.
    fn running(&self) -> bool {
        self.monitor_waits > 0 || self.bash_bg_active > 0
    }

    fn observe(&mut self, value: &Value) {
        if value.get("type").and_then(Value::as_str) == Some("assistant") {
            for item in value
                .pointer("/message/content")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if item.get("type").and_then(Value::as_str) != Some("tool_use") {
                    continue;
                }
                let tool_name = item.get("name").and_then(Value::as_str);
                match tool_name {
                    Some("Monitor") => {
                        if let Some(id) = item.get("id").and_then(Value::as_str) {
                            self.pending_monitor_ids.insert(id.to_string());
                        }
                    }
                    Some("Bash") if has_run_in_background(item) => {
                        if let Some(id) = item.get("id").and_then(Value::as_str) {
                            self.pending_bash_bg_ids.insert(id.to_string());
                        }
                    }
                    _ => {}
                }
            }
            return;
        }

        if value.get("type").and_then(Value::as_str) != Some("user") {
            return;
        }
        for item in value
            .pointer("/message/content")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(tool_use_id) = item.get("tool_use_id").and_then(Value::as_str) else {
                continue;
            };
            let content = item
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or_default();
            // Check each set independently — a Monitor result must never be
            // misattributed to Bash (or vice-versa).
            if self.pending_monitor_ids.remove(tool_use_id) {
                if claude_monitor_is_waiting(content) {
                    self.monitor_waits += 1;
                }
            } else if self.pending_bash_bg_ids.remove(tool_use_id) {
                if !claude_bg_bash_completed(content) {
                    self.bash_bg_active += 1;
                }
            }
        }
    }
}

/// Check whether a `Bash` tool_use has `run_in_background: true` in its input.
///
/// Supports both JSON boolean (`true`) and string (`"true"`) encodings.
fn has_run_in_background(tool_use: &Value) -> bool {
    match tool_use.pointer("/input/run_in_background") {
        Some(Value::Bool(true)) => true,
        Some(Value::String(s)) => s == "true",
        _ => false,
    }
}

/// Heuristic: does the tool_result content indicate a background Bash task has
/// already finished?  Returns `false` when uncertain — keeping the session
/// marked as running is safer than the alternative (green light while a shell
/// is still executing).
fn claude_bg_bash_completed(content: &str) -> bool {
    if content.is_empty() {
        return false;
    }
    let normalized = content.to_ascii_lowercase();
    normalized.contains("task completed")
        || normalized.contains("exited with code")
        || normalized.contains("process exited")
        || normalized.contains("task stopped")
        || normalized.contains("task failed")
}

fn claude_monitor_is_waiting(content: &str) -> bool {
    let normalized = content.to_ascii_lowercase();
    normalized.contains("waiting for debug output")
        || (normalized.contains("waiting")
            && (normalized.contains("timeout") || normalized.contains("timed out")))
}

pub(crate) fn workbuddy_login_error(value: &Value) -> bool {
    value["type"] == "message"
        && value["role"] == "assistant"
        && value["status"] == "incomplete"
        && value["providerData"]["agent"] == "cli"
        && value["content"].as_array().is_some_and(|blocks| {
            blocks.iter().any(|block| {
                block["type"] == "output_text"
                    && block["text"].as_str().is_some_and(|s| {
                        s.trim_start()
                            .starts_with("Authentication required. Please use /login")
                    })
            })
        })
}

pub(crate) fn classify_session_event(
    value: &Value,
    agent_id: &str,
) -> Option<(AgentSessionState, &'static str)> {
    if agent_id == "codex" {
        return classify_codex_event(value);
    }
    if agent_id == "deepseek-harness" {
        return match value["type"].as_str()? {
            "turn/start" | "step/start" => Some((AgentSessionState::Running, "running")),
            "turn/end" => Some(match value["data"]["reason"]["kind"].as_str()? {
                "completed" => (AgentSessionState::Completed, "completed"),
                "aborted" | "cancelled" => (AgentSessionState::Cancelled, "cancelled"),
                _ => (AgentSessionState::Failed, "request_error"),
            }),
            _ => None,
        };
    }
    if value["isMeta"] == true
        || value["isSidechain"] == true
        || value["isCompactSummary"] == true
        || value["providerData"]["isSummary"] == true
        || value["providerData"]["isCompactInternal"] == true
    {
        return None;
    }
    if agent_id == "claude" {
        return classify_claude_event(value);
    }
    if agent_id == "workbuddy" && workbuddy_login_error(value) {
        return Some((AgentSessionState::Failed, "authentication_error"));
    }
    if matches!(agent_id, "workbuddy" | "codebuddy" | "deepseek")
        && matches!(
            value["type"].as_str(),
            Some("message" | "acp-terminal-state")
        )
        && (value["status"] == "failed"
            || [&value["error"], &value["providerData"]["error"]]
                .iter()
                .any(|error| !error.is_null() && error.as_bool() != Some(false)))
    {
        return Some((AgentSessionState::Failed, "request_error"));
    }
    // WorkBuddy's stream-json CLI omits the desktop ACP terminal event.
    // A later tool call or user message supersedes this state in the tail scan.
    if agent_id == "workbuddy"
        && value["type"] == "message"
        && value["role"] == "assistant"
        && value["status"] == "completed"
        && value["providerData"]["agent"] == "cli"
        && value["providerData"]["codebuddy.ai/toolMode"] == "cli"
        && value["content"].as_array().is_some_and(|blocks| {
            !blocks.is_empty() && blocks.iter().all(|b| b["type"] == "output_text")
        })
    {
        return Some((AgentSessionState::Completed, "completed"));
    }
    if matches!(agent_id, "workbuddy" | "codebuddy" | "deepseek") {
        return classify_acp_session_event(value);
    }
    None
}

fn classify_acp_session_event(value: &Value) -> Option<(AgentSessionState, &'static str)> {
    use AgentSessionState::*;
    match value.get("type")?.as_str()? {
        "acp-terminal-state" => match value.get("stopReason")?.as_str()? {
            "end_turn" => Some((Completed, "completed")),
            "cancelled" => Some((Cancelled, "cancelled")),
            "error" | "failed" | "max_tokens" | "max_turn_requests" | "refusal" => {
                Some((Failed, "request_error"))
            }
            _ => Some((Unknown, "unknown")),
        },
        "function_call" => value
            .get("name")
            .and_then(Value::as_str)
            .and_then(classify_interactive_tool)
            .or(Some((Running, "running_tool"))),
        "function_call_result" | "reasoning" => Some((Running, "running")),
        // Completed messages can precede more tool calls in the same turn.
        "message" if matches!(value.get("role")?.as_str()?, "user" | "assistant") => {
            Some((Running, "running"))
        }
        _ => classify_claude_event(value),
    }
}

fn classify_codex_event(value: &Value) -> Option<(AgentSessionState, &'static str)> {
    let event_type = value.get("type").and_then(Value::as_str)?;
    let payload_type = value.pointer("/payload/type").and_then(Value::as_str);

    // A completed item can be a tool or a question in a still-running turn.
    if event_type == "event_msg"
        && matches!(payload_type, Some("item_completed" | "item.completed"))
    {
        return None;
    }
    // Metadata events — skip without affecting state.
    if event_type == "session_meta" || event_type == "session_configured" {
        return None;
    }

    match (event_type, payload_type) {
        ("event_msg", Some("task_started" | "user_message")) => {
            Some((AgentSessionState::Running, "running"))
        }
        ("event_msg", Some("task_complete")) if !value["payload"]["error"].is_null() => {
            let error = &value["payload"]["error"];
            let message = error["message"]
                .as_str()
                .or_else(|| error.as_str())
                .unwrap_or_default();
            let phase = if message.contains("invalid Agentacle gateway token") {
                "gateway_authentication_error"
            } else if message.contains("401 Unauthorized") {
                "authentication_error"
            } else {
                "request_error"
            };
            Some((AgentSessionState::Failed, phase))
        }
        ("event_msg", Some("task_complete")) => Some((AgentSessionState::Completed, "completed")),
        ("event_msg", Some("turn_aborted")) => Some((AgentSessionState::Cancelled, "cancelled")),
        ("event_msg", Some("stream_error" | "error")) | ("error", _) => {
            Some((AgentSessionState::Failed, "request_error"))
        }
        ("response_item", Some("function_call" | "custom_tool_call")) => {
            let tool_name = value
                .pointer("/payload/name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if codex_event_requires_user_permission(value) {
                Some((
                    AgentSessionState::WaitingPermission,
                    "waiting_for_permission",
                ))
            } else if let Some(waiting) = classify_interactive_tool(tool_name) {
                Some(waiting)
            } else {
                Some((AgentSessionState::Running, "running_tool"))
            }
        }
        (
            "response_item",
            Some(
                "reasoning"
                | "message"
                | "function_call_output"
                | "custom_tool_call_output"
                | "web_search_call",
            ),
        ) => Some((AgentSessionState::Running, "running")),
        _ => classify_codex_event_fallback(event_type, payload_type),
    }
}

/// Fallback classifier for Codex events that don't match the known formats.
///
/// Codex CLI versions may use slightly different event envelope or payload type
/// names.  This fallback catches common variations so the session doesn't end
/// up as invisible `Unknown`.
fn classify_codex_event_fallback(
    event_type: &str,
    payload_type: Option<&str>,
) -> Option<(AgentSessionState, &'static str)> {
    let pt = payload_type.unwrap_or("");

    // Item notifications were handled before this fallback.
    if pt.contains("complete") || pt.contains("finished") || pt.contains("done") {
        return Some((AgentSessionState::Completed, "completed"));
    }

    // Error indicators — match any payload_type containing "error" or "fail"
    if pt.contains("error") || pt.contains("fail") || event_type == "error" {
        return Some((AgentSessionState::Failed, "request_error"));
    }

    // Cancellation indicators — match "aborted", "cancelled", "canceled"
    if pt.contains("abort") || pt.contains("cancel") {
        return Some((AgentSessionState::Cancelled, "cancelled"));
    }

    // Activity indicators — match "item.started", "item.progress", etc.
    if event_type == "response_item" || event_type == "event_msg" {
        if pt.contains("start") || pt.contains("progress") || pt.contains("running") {
            return Some((AgentSessionState::Running, "running"));
        }
        // Settings and usage notifications can follow a terminal event.
        if event_type == "response_item" && !pt.is_empty() {
            return Some((AgentSessionState::Running, "running"));
        }
    }

    None
}

fn codex_event_requires_user_permission(value: &Value) -> bool {
    // Approval is encoded inside the tool envelope rather than as its own
    // lifecycle event. Inspect only the fixed control marker; never retain or
    // return the command, justification, or any other tool argument.
    ["/payload/input", "/payload/arguments"]
        .iter()
        .filter_map(|path| value.pointer(path).and_then(Value::as_str))
        .any(|control_input| {
            let compact = control_input
                .chars()
                .filter(|character| !character.is_whitespace())
                .collect::<String>()
                .to_ascii_lowercase();
            [
                "\"sandbox_permissions\":\"require_escalated\"",
                "'sandbox_permissions':'require_escalated'",
                "sandbox_permissions:\"require_escalated\"",
                "sandbox_permissions:'require_escalated'",
            ]
            .iter()
            .any(|marker| compact.contains(marker))
        })
}

pub(crate) fn classify_interactive_tool(
    tool_name: &str,
) -> Option<(AgentSessionState, &'static str)> {
    let normalized = tool_name
        .rsplit(['.', ':', '/'])
        .next()
        .unwrap_or(tool_name)
        .replace(['-', '_'], "")
        .to_ascii_lowercase();
    match normalized.as_str() {
        "requestuserinput" | "askuserquestion" => {
            Some((AgentSessionState::WaitingInput, "waiting_for_input"))
        }
        "exitplanmode" | "permissionrequest" | "requestpermission" => Some((
            AgentSessionState::WaitingPermission,
            "waiting_for_permission",
        )),
        _ => None,
    }
}

fn classify_claude_event(value: &Value) -> Option<(AgentSessionState, &'static str)> {
    let event_type = value.get("type").and_then(Value::as_str)?;
    if event_type == "result" {
        return match (value["is_error"].as_bool(), value["subtype"].as_str()) {
            (Some(true), _) => Some((AgentSessionState::Failed, "provider_error")),
            (_, Some("success")) => Some((AgentSessionState::Completed, "completed")),
            (_, Some(kind)) if kind.starts_with("error") => {
                Some((AgentSessionState::Failed, "provider_error"))
            }
            _ => None,
        };
    }
    if event_type == "system" {
        return match value.get("subtype").and_then(Value::as_str) {
            Some("api_error") => Some((AgentSessionState::Failed, "provider_error")),
            Some("turn_duration") => Some((AgentSessionState::Completed, "completed")),
            Some("retry" | "retrying") => Some((AgentSessionState::Retrying, "retrying")),
            _ => None,
        };
    }
    if event_type == "user" {
        return Some((AgentSessionState::Running, "running"));
    }
    if event_type != "assistant" {
        return None;
    }
    if value["isApiErrorMessage"] == true
        || value.get("error").is_some_and(|error| !error.is_null())
    {
        return Some((AgentSessionState::Failed, "provider_error"));
    }

    match value
        .pointer("/message/stop_reason")
        .and_then(Value::as_str)
    {
        Some("end_turn" | "stop_sequence") => Some((AgentSessionState::Completed, "completed")),
        Some("tool_use") => {
            let tool_names = value
                .pointer("/message/content")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|item| item.get("type").and_then(Value::as_str) == Some("tool_use"))
                .filter_map(|item| item.get("name").and_then(Value::as_str));
            tool_names
                .filter_map(classify_interactive_tool)
                .max_by_key(|(state, _)| match state {
                    AgentSessionState::WaitingPermission => 2,
                    AgentSessionState::WaitingInput => 1,
                    _ => 0,
                })
                .or(Some((AgentSessionState::Running, "running_tool")))
        }
        _ => Some((AgentSessionState::Running, "running")),
    }
}

/// Resolve a working directory to its nearest Git repository root.
///
/// Session discovery and live request attribution share this normalization so
/// the same project always has one local identity.
pub fn find_project_root(cwd: &Path) -> PathBuf {
    let cwd = cwd.canonicalize().unwrap_or_else(|_| cwd.to_path_buf());
    let root = cwd
        .ancestors()
        .find(|candidate| candidate.join(".git").exists())
        .map(Path::to_path_buf)
        .unwrap_or(cwd);
    normalize_path(&root)
}

/// Strip Windows verbatim path prefix (`\\?\`) so that canonicalized and
/// non-canonicalized paths compare equal.  On Unix this is a no-op.
fn normalize_path(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(stripped) = s.strip_prefix(r"\\?\") {
        PathBuf::from(stripped)
    } else {
        path.to_path_buf()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn metadata_never_restarts_finished_turns_or_advances_their_timestamp() {
        use serde_json::json;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chat.jsonl");
        for (agent, mut terminal, meta, expected) in [
            (
                "codex",
                json!({"type":"event_msg","payload":{"type":"task_complete","error":null}}),
                json!({"type":"event_msg","payload":{"type":"thread_settings_applied"}}),
                "completed",
            ),
            (
                "codex",
                json!({"type":"event_msg","payload":{"type":"task_complete","error":{"message":"401 Unauthorized"}}}),
                json!({"type":"event_msg","payload":{"type":"token_count"}}),
                "authentication_error",
            ),
            (
                "claude",
                json!({"type":"result","is_error":true}),
                json!({"type":"user","isMeta":true}),
                "provider_error",
            ),
            (
                "workbuddy",
                json!({"type":"acp-terminal-state","stopReason":"end_turn","error":{}}),
                json!({"type":"message","role":"assistant","providerData":{"isSummary":true}}),
                "request_error",
            ),
            (
                "codebuddy",
                json!({"type":"message","role":"assistant","status":"failed"}),
                json!({"type":"session-meta"}),
                "request_error",
            ),
            (
                "deepseek",
                json!({"type":"acp-terminal-state","stopReason":"end_turn"}),
                json!({"type":"context-usage"}),
                "completed",
            ),
        ] {
            terminal["timestamp"] = json!(1000);
            fs::write(&path, format!("{terminal}\n{meta}\n")).unwrap();
            let (state, phase, at) = parse_latest_session_state(&path, agent, Utc::now());
            assert_eq!(phase, expected, "{agent}");
            assert_eq!(at.timestamp_millis(), 1000);
            assert_eq!(
                state,
                if expected == "completed" {
                    AgentSessionState::Completed
                } else {
                    AgentSessionState::Failed
                }
            );
        }
    }

    #[test]
    fn claude_duration_after_api_error_keeps_failed_state_until_next_turn() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chat.jsonl");
        let events = concat!(
            r#"{"type":"assistant","isApiErrorMessage":true,"message":{"stop_reason":"end_turn"}}"#,
            "\n",
            r#"{"type":"system","subtype":"turn_duration"}"#,
            "\n",
        );
        fs::write(&path, events).unwrap();
        let state = || parse_latest_session_state(&path, "claude", Utc::now()).0;
        assert_eq!(state(), AgentSessionState::Failed);
        fs::write(&path, format!("{events}{}", r#"{"type":"user"}"#)).unwrap();
        assert_eq!(state(), AgentSessionState::Running);
    }

    #[test]
    fn workbuddy_tracks_parallel_calls_only_within_the_current_turn() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("session.jsonl");
        let events = r#"{"type":"function_call","callId":"a"}
{"type":"function_call","callId":"b"}
{"type":"function_call_result","callId":"b"}
{"type":"function_call_result","callId":"b"}"#;
        let phase = |suffix: &str| {
            fs::write(&path, format!("{events}\n{suffix}\n")).unwrap();
            parse_latest_session_state(&path, "workbuddy", Utc::now()).1
        };
        assert_eq!(phase(""), "workbuddy_pending_tool");
        assert_eq!(
            phase(r#"{"type":"function_call_result","callId":"a"}"#),
            "running"
        );
        assert_eq!(phase(r#"{"type":"message","role":"user"}"#), "running");
        for (reason, expected) in [
            ("end_turn", "completed"),
            ("cancelled", "cancelled"),
            ("failed", "request_error"),
        ] {
            let terminal = serde_json::json!({"type":"acp-terminal-state","stopReason":reason});
            assert_eq!(phase(&terminal.to_string()), expected);
        }
    }

    #[test]
    fn workbuddy_cli_can_finish_without_an_acp_marker_but_tool_calls_remain_busy() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("session.jsonl");
        let answer = serde_json::json!({
            "type":"message","role":"assistant","status":"completed",
            "providerData":{"agent":"cli","codebuddy.ai/toolMode":"cli"},
            "content":[{"type":"output_text","text":"ok"}]
        });
        fs::write(&path, format!("{answer}\n")).unwrap();
        let state = || parse_latest_session_state(&path, "workbuddy", Utc::now()).0;
        assert_eq!(state(), AgentSessionState::Completed);
        let tool = serde_json::json!({"type":"function_call","name":"AskUserQuestion"});
        fs::write(&path, format!("{answer}\n{tool}\n")).unwrap();
        assert_eq!(state(), AgentSessionState::WaitingInput);
    }

    #[test]
    fn local_assistants_keep_turns_separate_and_ignore_child_completion() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        fs::create_dir_all(&project).unwrap();
        for (directory, event) in [
            (
                ".workbuddy/projects/p",
                r#"{"type":"message","role":"assistant","status":"completed"}"#,
            ),
            (
                ".codebuddy/projects/p",
                r#"{"type":"function_call","name":"AskUserQuestion"}"#,
            ),
            (
                ".deepseek/sessions",
                r#"{"type":"assistant","message":{"stop_reason":"end_turn"}}"#,
            ),
        ] {
            let root = temp.path().join(directory);
            fs::create_dir_all(&root).unwrap();
            let meta = serde_json::json!({"cwd":project,"sessionId":"main"});
            fs::write(root.join("main.jsonl"), format!("{meta}\n{event}\n")).unwrap();
        }
        let child = temp.path().join(".workbuddy/projects/p/main/subagents");
        fs::create_dir_all(&child).unwrap();
        let end = serde_json::json!({
            "cwd":project,"type":"acp-terminal-state","stopReason":"end_turn",
            "timestamp":1780000000123_i64
        });
        fs::write(child.join("child.jsonl"), end.to_string()).unwrap();
        let sessions = discover_agent_session_activity(temp.path());
        assert_eq!(sessions.len(), 3);
        let state = |id| sessions.iter().find(|s| s.agent_id == id).unwrap().state;
        assert_eq!(state("workbuddy"), AgentSessionState::Running);
        assert_eq!(state("codebuddy"), AgentSessionState::WaitingInput);
        assert_eq!(state("deepseek"), AgentSessionState::Completed);

        let path = temp.path().join(".workbuddy/projects/p/main.jsonl");
        fs::write(&path, format!("{end}\n{{\"type\":\"context-usage\"}}\n")).unwrap();
        let session = parse_session_metadata(&path, "workbuddy").unwrap().activity;
        assert_eq!(session.state, AgentSessionState::Completed);
        assert_eq!(session.last_activity_at.timestamp_millis(), 1780000000123);
    }

    #[test]
    fn discovers_codex_and_claude_project_metadata_without_reading_messages() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("workspace").join("agentacle");
        fs::create_dir_all(project.join(".git")).unwrap();
        let codex_dir = temp.path().join(".codex").join("sessions");
        fs::create_dir_all(&codex_dir).unwrap();
        let mut codex = fs::File::create(codex_dir.join("codex-session.jsonl")).unwrap();
        writeln!(
            codex,
            "{}",
            serde_json::json!({"type":"session_meta","payload":{"id":"codex-1","cwd":project.join("src")}})
        )
        .unwrap();
        writeln!(
            codex,
            "{}",
            serde_json::json!({"timestamp":"2026-07-18T10:00:00Z","type":"event_msg","payload":{"type":"task_complete"}})
        )
        .unwrap();
        let claude_dir = temp.path().join(".claude").join("projects");
        fs::create_dir_all(&claude_dir).unwrap();
        let mut claude = fs::File::create(claude_dir.join("claude-session.jsonl")).unwrap();
        writeln!(
            claude,
            "{}",
            serde_json::json!({"sessionId":"claude-1","cwd":project,"message":"must not be returned"})
        )
        .unwrap();
        writeln!(
            claude,
            "{}",
            serde_json::json!({"timestamp":"2026-07-18T10:01:00Z","type":"assistant","message":{"stop_reason":"end_turn"}})
        )
        .unwrap();
        let mut home_session = fs::File::create(claude_dir.join("home-session.jsonl")).unwrap();
        writeln!(
            home_session,
            "{}",
            serde_json::json!({"sessionId":"home-1","cwd":temp.path()})
        )
        .unwrap();

        let activities = discover_agent_session_activity(temp.path());
        assert_eq!(activities.len(), 2);
        assert!(activities
            .iter()
            .all(|activity| activity.project_name == "agentacle"));
        assert!(activities
            .iter()
            .any(|activity| activity.session_id == "codex-1"));
        assert!(activities
            .iter()
            .any(|activity| activity.session_id == "claude-1"));
        assert!(activities
            .iter()
            .all(|activity| activity.state == AgentSessionState::Completed));
        assert!(activities
            .iter()
            .all(|activity| activity.phase == "completed"));
    }

    #[test]
    fn normalizes_running_waiting_cancelled_and_failed_events() {
        assert_eq!(
            classify_codex_event(&serde_json::json!({
                "type":"response_item",
                "payload":{"type":"function_call","name":"request_user_input"}
            })),
            Some((AgentSessionState::WaitingInput, "waiting_for_input"))
        );
        assert_eq!(
            classify_codex_event(&serde_json::json!({
                "type":"response_item",
                "payload":{
                    "type":"custom_tool_call",
                    "name":"exec",
                    "input":"const result = await tools.shell_command({ command: 'git push', sandbox_permissions: 'require_escalated' });"
                }
            })),
            Some((
                AgentSessionState::WaitingPermission,
                "waiting_for_permission"
            ))
        );
        assert_eq!(
            classify_codex_event(&serde_json::json!({
                "type":"response_item",
                "payload":{
                    "type":"function_call",
                    "name":"shell_command",
                    "arguments":"{\"sandbox_permissions\":\"require_escalated\"}"
                }
            })),
            Some((
                AgentSessionState::WaitingPermission,
                "waiting_for_permission"
            ))
        );
        assert_eq!(
            classify_codex_event(&serde_json::json!({
                "type":"response_item",
                "payload":{"type":"custom_tool_call","name":"exec","input":"normal tool call"}
            })),
            Some((AgentSessionState::Running, "running_tool"))
        );
        assert_eq!(
            classify_codex_event(&serde_json::json!({
                "type":"response_item",
                "payload":{
                    "type":"custom_tool_call",
                    "name":"exec",
                    "input":"search documentation for sandbox_permissions and require_escalated"
                }
            })),
            Some((AgentSessionState::Running, "running_tool"))
        );
        assert_eq!(
            classify_codex_event(&serde_json::json!({
                "type":"event_msg",
                "payload":{"type":"turn_aborted"}
            })),
            Some((AgentSessionState::Cancelled, "cancelled"))
        );
        assert_eq!(
            classify_claude_event(&serde_json::json!({
                "type":"system",
                "subtype":"api_error"
            })),
            Some((AgentSessionState::Failed, "provider_error"))
        );
        assert_eq!(
            classify_claude_event(&serde_json::json!({
                "type":"assistant",
                "message":{"stop_reason":"tool_use","content":[
                    {"type":"tool_use","name":"TodoWrite"},
                    {"type":"tool_use","name":"ExitPlanMode"}
                ]}
            })),
            Some((
                AgentSessionState::WaitingPermission,
                "waiting_for_permission"
            ))
        );
    }

    #[test]
    fn claude_end_turn_stays_running_while_background_monitor_is_waiting() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("claude-background.jsonl");
        let mut session = fs::File::create(&path).unwrap();
        writeln!(
            session,
            "{}",
            serde_json::json!({
                "timestamp":"2026-07-19T03:00:18Z",
                "type":"assistant",
                "message":{"stop_reason":"tool_use","content":[{
                    "type":"tool_use","id":"monitor-1","name":"Monitor","input":{}
                }]}
            })
        )
        .unwrap();
        writeln!(
            session,
            "{}",
            serde_json::json!({
                "timestamp":"2026-07-19T03:00:19Z",
                "type":"user",
                "message":{"content":[{
                    "type":"tool_result","tool_use_id":"monitor-1",
                    "content":"Monitor timed out after 8000ms. Waiting..."
                }]}
            })
        )
        .unwrap();
        writeln!(
            session,
            "{}",
            serde_json::json!({
                "timestamp":"2026-07-19T03:00:25Z",
                "type":"assistant",
                "message":{"stop_reason":"end_turn","content":[]}
            })
        )
        .unwrap();

        let (state, phase, _) = parse_latest_session_state(
            &path,
            "claude",
            DateTime::parse_from_rfc3339("2026-07-19T03:00:25Z")
                .unwrap()
                .with_timezone(&Utc),
        );
        assert_eq!(state, AgentSessionState::Running);
        assert_eq!(phase, "running_tool");
    }

    #[test]
    fn claude_end_turn_completes_after_background_monitor_returns() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("claude-background-complete.jsonl");
        let mut session = fs::File::create(&path).unwrap();
        writeln!(
            session,
            "{}",
            serde_json::json!({
                "timestamp":"2026-07-19T03:00:18Z",
                "type":"assistant",
                "message":{"stop_reason":"tool_use","content":[{
                    "type":"tool_use","id":"monitor-1","name":"Monitor","input":{}
                }]}
            })
        )
        .unwrap();
        writeln!(
            session,
            "{}",
            serde_json::json!({
                "timestamp":"2026-07-19T03:00:19Z",
                "type":"user",
                "message":{"content":[{
                    "type":"tool_result","tool_use_id":"monitor-1",
                    "content":"Process exited successfully"
                }]}
            })
        )
        .unwrap();
        writeln!(
            session,
            "{}",
            serde_json::json!({
                "timestamp":"2026-07-19T03:00:25Z",
                "type":"assistant",
                "message":{"stop_reason":"end_turn","content":[]}
            })
        )
        .unwrap();

        let (state, phase, _) = parse_latest_session_state(
            &path,
            "claude",
            DateTime::parse_from_rfc3339("2026-07-19T03:00:25Z")
                .unwrap()
                .with_timezone(&Utc),
        );
        assert_eq!(state, AgentSessionState::Completed);
        assert_eq!(phase, "completed");
    }

    #[test]
    fn claude_end_turn_stays_running_while_background_bash_is_active() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("claude-bash-bg.jsonl");
        let mut session = fs::File::create(&path).unwrap();
        writeln!(
            session,
            "{}",
            serde_json::json!({
                "timestamp":"2026-08-03T10:00:00Z",
                "type":"assistant",
                "message":{"stop_reason":"tool_use","content":[{
                    "type":"tool_use","id":"bash-bg-1","name":"Bash",
                    "input":{"command":"npm run build","run_in_background":true}
                }]}
            })
        )
        .unwrap();
        writeln!(
            session,
            "{}",
            serde_json::json!({
                "timestamp":"2026-08-03T10:00:01Z",
                "type":"user",
                "message":{"content":[{
                    "type":"tool_result","tool_use_id":"bash-bg-1",
                    "content":"Task started in background (id: bg-123)"
                }]}
            })
        )
        .unwrap();
        writeln!(
            session,
            "{}",
            serde_json::json!({
                "timestamp":"2026-08-03T10:00:05Z",
                "type":"assistant",
                "message":{"stop_reason":"end_turn","content":[]}
            })
        )
        .unwrap();

        let (state, phase, _) = parse_latest_session_state(
            &path,
            "claude",
            DateTime::parse_from_rfc3339("2026-08-03T10:00:05Z")
                .unwrap()
                .with_timezone(&Utc),
        );
        assert_eq!(state, AgentSessionState::Running);
        assert_eq!(phase, "running_tool");
    }

    #[test]
    fn claude_end_turn_completes_after_background_bash_already_finished() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("claude-bash-bg-done.jsonl");
        let mut session = fs::File::create(&path).unwrap();
        writeln!(
            session,
            "{}",
            serde_json::json!({
                "timestamp":"2026-08-03T10:00:00Z",
                "type":"assistant",
                "message":{"stop_reason":"tool_use","content":[{
                    "type":"tool_use","id":"bash-bg-2","name":"Bash",
                    "input":{"command":"echo hello","run_in_background":true}
                }]}
            })
        )
        .unwrap();
        writeln!(
            session,
            "{}",
            serde_json::json!({
                "timestamp":"2026-08-03T10:00:01Z",
                "type":"user",
                "message":{"content":[{
                    "type":"tool_result","tool_use_id":"bash-bg-2",
                    "content":"Process exited with code 0\nhello"
                }]}
            })
        )
        .unwrap();
        writeln!(
            session,
            "{}",
            serde_json::json!({
                "timestamp":"2026-08-03T10:00:05Z",
                "type":"assistant",
                "message":{"stop_reason":"end_turn","content":[]}
            })
        )
        .unwrap();

        let (state, phase, _) = parse_latest_session_state(
            &path,
            "claude",
            DateTime::parse_from_rfc3339("2026-08-03T10:00:05Z")
                .unwrap()
                .with_timezone(&Utc),
        );
        assert_eq!(state, AgentSessionState::Completed);
        assert_eq!(phase, "completed");
    }

    #[test]
    fn claude_monitor_result_not_misattributed_to_bash_background() {
        // Regression test: a Monitor tool_result whose content does NOT match
        // `claude_monitor_is_waiting` must not be counted as a Bash background
        // task (which would keep the session permanently "Running").
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("claude-monitor-not-bash.jsonl");
        let mut session = fs::File::create(&path).unwrap();
        writeln!(
            session,
            "{}",
            serde_json::json!({
                "timestamp":"2026-08-03T10:00:00Z",
                "type":"assistant",
                "message":{"stop_reason":"tool_use","content":[{
                    "type":"tool_use","id":"mon-1","name":"Monitor",
                    "input":{"command":"tail -f build.log"}
                }]}
            })
        )
        .unwrap();
        writeln!(
            session,
            "{}",
            serde_json::json!({
                "timestamp":"2026-08-03T10:00:01Z",
                "type":"user",
                "message":{"content":[{
                    "type":"tool_result","tool_use_id":"mon-1",
                    "content":"Process started, watching output..."
                }]}
            })
        )
        .unwrap();
        writeln!(
            session,
            "{}",
            serde_json::json!({
                "timestamp":"2026-08-03T10:00:05Z",
                "type":"assistant",
                "message":{"stop_reason":"end_turn","content":[]}
            })
        )
        .unwrap();

        let (state, phase, _) = parse_latest_session_state(
            &path,
            "claude",
            DateTime::parse_from_rfc3339("2026-08-03T10:00:05Z")
                .unwrap()
                .with_timezone(&Utc),
        );
        // Monitor result didn't say "waiting for debug output" → monitor_waits=0
        // Must NOT be counted as bash_bg_active → running()=false → Completed
        assert_eq!(state, AgentSessionState::Completed);
        assert_eq!(phase, "completed");
    }

    #[test]
    fn claude_monitor_waiting_and_bash_background_combined() {
        // Both a waiting Monitor and a running Bash bg task in the same session.
        // end_turn must stay Running because both are active.
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("claude-combo.jsonl");
        let mut session = fs::File::create(&path).unwrap();
        // Turn 1: Monitor tool
        writeln!(
            session,
            "{}",
            serde_json::json!({
                "timestamp":"2026-08-03T10:00:00Z",
                "type":"assistant",
                "message":{"stop_reason":"tool_use","content":[{
                    "type":"tool_use","id":"mon-2","name":"Monitor",
                    "input":{"command":"tail -f log"}
                }]}
            })
        )
        .unwrap();
        writeln!(
            session,
            "{}",
            serde_json::json!({
                "timestamp":"2026-08-03T10:00:01Z",
                "type":"user",
                "message":{"content":[{
                    "type":"tool_result","tool_use_id":"mon-2",
                    "content":"waiting for debug output"
                }]}
            })
        )
        .unwrap();
        // Turn 2: Bash background
        writeln!(
            session,
            "{}",
            serde_json::json!({
                "timestamp":"2026-08-03T10:00:10Z",
                "type":"assistant",
                "message":{"stop_reason":"tool_use","content":[{
                    "type":"tool_use","id":"bash-3","name":"Bash",
                    "input":{"command":"npm run build","run_in_background":true}
                }]}
            })
        )
        .unwrap();
        writeln!(
            session,
            "{}",
            serde_json::json!({
                "timestamp":"2026-08-03T10:00:11Z",
                "type":"user",
                "message":{"content":[{
                    "type":"tool_result","tool_use_id":"bash-3",
                    "content":"Task started in background"
                }]}
            })
        )
        .unwrap();
        // end_turn
        writeln!(
            session,
            "{}",
            serde_json::json!({
                "timestamp":"2026-08-03T10:00:15Z",
                "type":"assistant",
                "message":{"stop_reason":"end_turn","content":[]}
            })
        )
        .unwrap();

        let (state, phase, _) = parse_latest_session_state(
            &path,
            "claude",
            DateTime::parse_from_rfc3339("2026-08-03T10:00:15Z")
                .unwrap()
                .with_timezone(&Utc),
        );
        assert_eq!(state, AgentSessionState::Running);
        assert_eq!(phase, "running_tool");
    }

    #[test]
    fn codex_session_meta_cwd_in_nested_payload() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("workspace").join("my-project");
        fs::create_dir_all(project.join(".git")).unwrap();
        let codex_dir = temp.path().join(".codex").join("sessions");
        fs::create_dir_all(&codex_dir).unwrap();
        let mut session = fs::File::create(codex_dir.join("codex-nested.jsonl")).unwrap();
        writeln!(
            session,
            "{}",
            serde_json::json!({
                "type":"session_meta",
                "payload":{"session_meta":{"id":"codex-nested","cwd":project}}
            })
        )
        .unwrap();
        writeln!(
            session,
            "{}",
            serde_json::json!({
                "timestamp":"2026-08-03T10:00:00Z",
                "type":"event_msg",
                "payload":{"type":"task_complete"}
            })
        )
        .unwrap();

        let activities = discover_agent_session_activity(temp.path());
        assert!(
            activities.iter().any(|a| a.session_id == "codex-nested"),
            "should discover session with cwd at /payload/session_meta/cwd"
        );
    }

    #[test]
    fn pending_codex_question_survives_tool_output_until_turn_end() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("session.jsonl");
        let records = [
            r#"{"type":"response_item","payload":{"type":"function_call","name":"request_user_input_async","call_id":"call"}}"#,
            r#"{"type":"response_item","payload":{"type":"function_call_output","call_id":"call","output":"{\"accepted\":true}"}}"#,
            r#"{"type":"event_msg","payload":{"type":"item_completed"}}"#,
            r#"{"type":"response_item","payload":{"type":"function_call","name":"exec"}}"#,
            r#"{"type":"event_msg","payload":{"type":"task_complete"}}"#,
        ];
        for (count, expected) in [
            (3, AgentSessionState::WaitingInput),
            (4, AgentSessionState::WaitingInput),
            (5, AgentSessionState::Completed),
        ] {
            fs::write(&path, records[..count].join("\n")).unwrap();
            assert_eq!(
                parse_latest_session_state(&path, "codex", Utc::now()).0,
                expected
            );
        }
    }

    #[test]
    fn codex_fallback_classifier_catches_completed_variation() {
        for item in ["item.completed", "item_completed"] {
            assert_eq!(
                classify_codex_event(&serde_json::json!({
                    "type":"event_msg","payload":{"type":item}
                })),
                None
            );
        }
        // "task.failed" — error indicator in payload type
        assert_eq!(
            classify_codex_event(&serde_json::json!({
                "type":"event_msg",
                "payload":{"type":"task.failed"}
            })),
            Some((AgentSessionState::Failed, "request_error"))
        );
        // Generic response_item with unrecognized payload → still activity
        assert_eq!(
            classify_codex_event(&serde_json::json!({
                "type":"response_item",
                "payload":{"type":"some_new_event"}
            })),
            Some((AgentSessionState::Running, "running"))
        );
    }

    #[test]
    fn codex_session_meta_events_are_skipped() {
        // session_meta events should return None (not affect state)
        assert_eq!(
            classify_codex_event(&serde_json::json!({
                "type":"session_meta",
                "payload":{"id":"test","cwd":"/tmp/test"}
            })),
            None
        );
    }

    #[test]
    fn normalize_path_strips_windows_verbatim_prefix() {
        let verbatim = std::path::Path::new(r"\\?\C:\Users\test\project");
        let normalized = normalize_path(verbatim);
        assert_eq!(
            normalized,
            std::path::PathBuf::from(r"C:\Users\test\project")
        );

        // Non-verbatim paths pass through unchanged
        let normal = std::path::Path::new(r"C:\Users\test\project");
        assert_eq!(normalize_path(normal), normal.to_path_buf());

        // Unix paths pass through unchanged
        let unix = std::path::Path::new("/home/user/project");
        assert_eq!(normalize_path(unix), unix.to_path_buf());
    }
}
