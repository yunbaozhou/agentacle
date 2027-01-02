//! Chat projects human-visible text and static diagrams. Never forward raw records,
//! hidden reasoning, tool arguments/results, or system prompts to the webview.
mod activity;
pub(crate) mod questions;
pub use questions::CodexQuestion;
mod widget;
pub use activity::{completed_changes, Activity};

use crate::{
    session_activity::parse_session_metadata, session_trace::visit_records, AgentSessionState,
    LocalSession,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::VecDeque, fs::File, io, path::Path};

pub(crate) fn checked_file(home: &Path, session: &LocalSession) -> io::Result<File> {
    let roots: &[&str] = match session.activity.agent_id.as_str() {
        "workbuddy" => &[".workbuddy/projects"],
        "codebuddy" => &[".codebuddy/projects"],
        "deepseek" => &[".deepseek/projects", ".deepseek/sessions"],
        "deepseek-harness" => &[".agentacle/harness/sessions"],
        "claude" => &[".claude/projects"],
        "codex" => &[".codex/sessions"],
        _ => return Err(io::ErrorKind::InvalidInput.into()),
    };
    let file = session.file.canonicalize()?;
    if !roots.iter().any(|root| {
        home.join(root)
            .canonicalize()
            .is_ok_and(|r| file.starts_with(r))
    }) || file.extension().and_then(|s| s.to_str()) != Some("jsonl")
        || !file.is_file()
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    File::open(file)
}

pub fn recheck(home: &Path, session: &LocalSession) -> Option<LocalSession> {
    checked_file(home, session).ok()?;
    let current = parse_session_metadata(&session.file, &session.activity.agent_id)?;
    (current.cwd == session.cwd
        && current.activity.project_path == session.activity.project_path
        && current.activity.session_id == session.activity.session_id)
        .then_some(current)
}

/// Delete only the discovered transcript, never a project or an agent database.
pub fn delete_transcript(home: &Path, session: &LocalSession) -> io::Result<()> {
    let denied = io::ErrorKind::PermissionDenied;
    let current = recheck(home, session).ok_or(denied)?;
    if !idle(current.activity.state)
        || current.activity.last_activity_at != session.activity.last_activity_at
    {
        return Err(denied.into());
    }
    let path = &current.file;
    let relative = path.strip_prefix(home).map_err(|_| denied)?;
    let mut verified = home.to_path_buf();
    for part in relative.components() {
        if !matches!(part, std::path::Component::Normal(_)) {
            return Err(denied.into());
        }
        verified.push(part);
        let metadata = verified.symlink_metadata()?;
        if metadata.is_symlink() {
            return Err(denied.into());
        }
        #[cfg(windows)]
        if std::os::windows::fs::MetadataExt::file_attributes(&metadata) & 0x400 != 0 {
            return Err(denied.into());
        }
    }
    let file = checked_file(home, &current)?;
    file.try_lock().map_err(|_| denied)?;
    std::fs::remove_file(path)
}

pub fn idle(state: AgentSessionState) -> bool {
    matches!(
        state,
        AgentSessionState::Completed | AgentSessionState::Cancelled | AgentSessionState::Failed
    )
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub content: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    images: Vec<Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<i64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    progress: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    widget: Option<widget::Widget>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    thinking: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    activities: Vec<activity::Activity>,
}

impl Message {
    fn size(&self) -> usize {
        self.content.len()
            + self.thinking.as_ref().map_or(0, String::len)
            + self.widget.as_ref().map_or(0, |w| w.shapes.len() * 160)
            + self
                .activities
                .iter()
                .map(activity::Activity::size)
                .sum::<usize>()
    }
}

#[derive(Default, Serialize)]
pub struct History {
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub thinking: bool,
    pub messages: VecDeque<Message>,
    pub partial: bool,
    #[serde(rename = "workbuddyLogin")]
    pub workbuddy_login: bool,
    #[serde(rename = "codexQuestion")]
    pub codex_question: bool,
    #[serde(rename = "codexQuestions", skip_serializing_if = "Vec::is_empty")]
    pub pending_questions: Vec<CodexQuestion>,
    #[serde(skip)]
    pub workbuddy_model: Option<String>,
    /// Only the host may match a client-reported model against enabled catalog entries.
    #[serde(skip)]
    pub client_model: Option<String>,
}

pub fn mask(text: &str) -> String {
    let mut key_block = false;
    let mut next = false;
    text.split('\n')
        .map(|line| {
            let lower = line.to_ascii_lowercase();
            let private = lower.contains("private key-----");
            let sensitive = key_block
                || private
                || next
                || [
                    "sk-",
                    "bearer ",
                    "ghp_",
                    "github_pat_",
                    "aiza",
                    "akia",
                    "xoxb-",
                    "glpat-",
                    "api_key",
                    "api-key",
                    "apikey",
                    "api key",
                    "access_token",
                    "auth_token",
                    "authorization:",
                    "password",
                    "secret=",
                    "secret:",
                    "token=",
                    "token:",
                ]
                .iter()
                .any(|m| lower.contains(m))
                || line
                    .split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '_' | '-'))
                    .any(|s| s.len() >= 32 && uuid::Uuid::parse_str(s).is_err());
            if private {
                key_block = lower.contains("begin");
            }
            next = sensitive && line.trim_end().ends_with([':', '=']);
            if sensitive {
                "••••••"
            } else {
                line
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn text_blocks(content: &Value) -> impl Iterator<Item = &str> {
    let blocks = content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| {
            matches!(
                p["type"].as_str(),
                Some("text" | "input_text" | "output_text")
            )
        })
        .filter_map(|p| p["text"].as_str());
    content.as_str().into_iter().chain(blocks)
}

fn text(content: &Value) -> String {
    text_blocks(content).collect::<Vec<_>>().join("\n")
}

// WorkBuddy stores reminders and the query either together or in separate blocks.
// Only consume leading context, never search inside it for a quoted user query.
fn user_block(mut block: &str) -> Option<&str> {
    loop {
        let s = block.trim_start();
        let end = if s.starts_with("<system-reminder>") || s.starts_with("<system-reminder ") {
            "</system-reminder>"
        } else if s.starts_with("<ide_selection>") {
            "</ide_selection>"
        } else if s.starts_with("<ide_opened_file>") {
            "</ide_opened_file>"
        } else if s.starts_with("<image_local_path>") {
            "</image_local_path>"
        } else if let Some(query) = s.strip_prefix("<user_query>") {
            return query.trim_end().strip_suffix("</user_query>");
        } else {
            return (!s.is_empty()).then_some(block);
        };
        block = s.split_once(end)?.1.trim_start();
    }
}

fn user_text(content: &Value) -> String {
    text_blocks(content)
        .filter_map(user_block)
        .collect::<Vec<_>>()
        .join("\n")
}

// Keep image slots aligned with attachment markers. Never follow paths or URLs
// from a transcript, or descend into tool results and hidden context.
fn request_images(record: &Value) -> Vec<Option<String>> {
    let blocks = match record["type"].as_str() {
        Some("event_msg") => &record["payload"]["images"],
        Some("response_item") => &record["payload"]["content"],
        Some("user") => &record["message"]["content"],
        Some("user/message") => &record["data"]["content"],
        Some("message") => &record["content"],
        _ => return vec![],
    };
    blocks
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|block| {
            let url = match block["type"].as_str() {
                Some("image") if block["source"]["type"] == "base64" => {
                    let source = &block["source"];
                    source["media_type"]
                        .as_str()
                        .zip(source["data"].as_str())
                        .map(|(mime, data)| format!("data:{mime};base64,{data}"))
                }
                Some("image" | "image_url" | "input_image") => block["image_url"]["url"]
                    .as_str()
                    .or_else(|| block["image_url"].as_str())
                    .or_else(|| block["url"].as_str())
                    .map(str::to_owned),
                _ if record["type"] == "event_msg" => block.as_str().map(str::to_owned),
                _ => return None,
            };
            Some(url.filter(|url| {
                let Some((mime, data)) = url.split_once(";base64,") else {
                    return false;
                };
                let valid = match mime {
                    "data:image/png" => data.starts_with("iVBORw0KGgo"),
                    "data:image/jpeg" => data.starts_with("/9j/"),
                    "data:image/webp" => data.starts_with("UklGR"),
                    "data:image/gif" => data.starts_with("R0lGOD"),
                    _ => false,
                };
                valid
                    && data
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
            }))
        })
        .collect()
}

fn internal(v: &Value) -> bool {
    v["isMeta"] == true
        || v["isSidechain"] == true
        || v["isCompactSummary"] == true
        || v["providerData"]["isSummary"] == true
        || v["providerData"]["isCompactInternal"] == true
}

/// Normalize transcript records here so history and first-message titles agree.
pub(crate) fn message(v: &Value, agent: &str) -> Option<Message> {
    if internal(v) {
        return None;
    }
    let (role, content) = if agent == "codex" {
        let p = &v["payload"];
        match (v["type"].as_str()?, p["type"].as_str()?) {
            ("event_msg", "user_message") => (Role::User, text(&p["message"])),
            ("event_msg", "agent_message") => (Role::Assistant, text(&p["message"])),
            ("response_item", "message") => {
                let (role, kind) = match p["role"].as_str()? {
                    "user" => (Role::User, "input_text"),
                    "assistant" => (Role::Assistant, "output_text"),
                    _ => return None,
                };
                let content = p["content"]
                    .as_array()?
                    .iter()
                    .filter(|b| b["type"] == kind)
                    .filter_map(|b| b["text"].as_str())
                    .filter(|s| {
                        // Desktop context and workspace instructions are also user-role blocks.
                        let s = s.trim_start();
                        role != Role::User || !(s.starts_with('<') || s.starts_with("# AGENTS.md"))
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                (role, content)
            }
            _ => return None,
        }
    } else {
        let m = match v["type"].as_str()? {
            "user/message" if v["data"]["source"]["kind"] == "user" => &v["data"],
            "assistant/message" if v["data"]["message"]["source"]["kind"] == "model" => {
                &v["data"]["message"]
            }
            "message" => v,
            "user" | "assistant" => &v["message"],
            _ => return None,
        };
        match m["role"].as_str().or_else(|| v["type"].as_str())? {
            "user" => (Role::User, user_text(&m["content"])),
            "assistant" => (Role::Assistant, text(&m["content"])),
            _ => return None,
        }
    };
    let s = content.trim();
    if s.is_empty()
        || [
            "<system-reminder>",
            "<local-command-",
            "<command-name>",
            "<task-notification>",
            "<environment_context>",
        ]
        .iter()
        .any(|tag| s.starts_with(tag))
    {
        return None;
    }
    Some(Message {
        role,
        content: mask(s),
        images: vec![],
        at: crate::session_trace::timestamp(&v["timestamp"]).or_else(|| v["time"].as_i64()),
        progress: false,
        widget: None,
        thinking: None,
        activities: vec![],
    })
}

// WorkBuddy shows these blocks in its own transcript. Keep them out of answer
// text, stream output, previews and other agents' history.
fn workbuddy_thinking(v: &Value) -> Option<Message> {
    let text = v["rawContent"]
        .as_array()?
        .iter()
        .filter(|part| part["type"] == "reasoning_text")
        .filter_map(|part| part["text"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    if text.is_empty() {
        return None;
    }
    Some(Message {
        role: Role::Assistant,
        content: String::new(),
        images: vec![],
        at: crate::session_trace::timestamp(&v["timestamp"]),
        progress: false,
        widget: None,
        thinking: Some(mask(&text)),
        activities: vec![],
    })
}

// The last ordinary tool separates progress from the answer. A presentation
// tool belongs to the answer, including the text that introduces it.
fn progress_boundary(v: &Value, codex: bool) -> bool {
    if codex {
        let p = &v["payload"];
        return (matches!(
            p["type"].as_str(),
            Some("function_call" | "custom_tool_call")
        ) && p["name"] != "show_widget")
            || (matches!(p["type"].as_str(), Some("agent_message" | "message"))
                && p["phase"] == "commentary");
    }
    match v["type"].as_str() {
        Some("function_call") => v["name"] != "show_widget",
        Some("assistant") => {
            v["message"]["stop_reason"] == "tool_use"
                || v["message"]["content"].as_array().is_some_and(|blocks| {
                    blocks
                        .iter()
                        .any(|b| b["type"] == "tool_use" && b["name"] != "show_widget")
                })
        }
        _ => false,
    }
}

fn finish_turn(messages: &mut VecDeque<Message>, boundary: usize, completed: bool) {
    if !completed || boundary == 0 || !messages.range(boundary..).any(|m| !m.content.is_empty()) {
        return;
    }
    for m in messages
        .range_mut(..boundary)
        .rev()
        .take_while(|m| m.role == Role::Assistant)
    {
        m.progress = true;
    }
}

pub fn history(home: &Path, session: &LocalSession) -> io::Result<History> {
    let mut result = History::default();
    let mut pending = questions::Pending::default();
    let mut bytes = 0;
    let mut previous_source = None;
    let mut actions = activity::Recorder::default();
    let agent = session.activity.agent_id.as_str();
    let mut boundary = 0;
    let mut state = AgentSessionState::Unknown;
    let partial = visit_records(checked_file(home, session)?, |v| {
        if agent == "codex" {
            pending.observe(v);
            let name = match v["type"].as_str() {
                Some("turn_context") => v["payload"]["model"].as_str(),
                Some("event_msg") if v["payload"]["type"] == "thread_settings_applied" => {
                    v["payload"]["thread_settings"]["model"].as_str()
                }
                _ => None,
            };
            if let Some(name) = name {
                result.client_model = Some(name.to_owned());
            }
            if v["type"] == "event_msg" && v["payload"]["type"] == "task_started" {
                result.thinking = false;
                actions = activity::Recorder::default();
                finish_turn(
                    &mut result.messages,
                    boundary,
                    state == AgentSessionState::Completed,
                );
                boundary = 0;
                state = AgentSessionState::Unknown;
            }
        }
        if agent == "workbuddy" && crate::session_activity::workbuddy_login_error(v) {
            result.workbuddy_login = true;
            state = AgentSessionState::Failed;
            return true;
        }
        if agent == "workbuddy" && v["role"] == "assistant" {
            if let Some(id) = v["providerData"]["requestModelId"].as_str() {
                result.workbuddy_model = id.strip_prefix("custom-local:").map(str::to_owned);
            }
        }
        if internal(v) {
            return true;
        }
        if agent == "claude"
            && v["type"] == "assistant"
            && v["message"]["stop_reason"] == "end_turn"
        {
            if let Some(model) = v["message"]["model"].as_str() {
                result.client_model = Some(model.to_owned());
            }
        }
        let visible = message(v, agent).or_else(|| match agent {
            "workbuddy" if v["type"] == "reasoning" => workbuddy_thinking(v),
            "workbuddy" | "codebuddy" | "deepseek" => widget::result(v),
            _ => None,
        });
        if activity::thinking(v, agent) {
            result.thinking = true;
        } else if visible.is_some() || progress_boundary(v, agent == "codex") {
            result.thinking = false;
        }
        if let Some(mut m) = visible {
            if m.thinking.is_none() {
                result.workbuddy_login = false;
            }
            let body = m.thinking.as_mut().unwrap_or(&mut m.content);
            if body.len() > 64 * 1024 {
                *body = body.chars().take(16000).collect();
                result.partial = true;
            }
            // Binary payloads are bounded by visit_records, separate from the text budget.
            if m.role == Role::User && m.content.contains("[Attachment: ") {
                m.images = request_images(v);
            }
            // Some Codex versions record the same visible message in both envelopes.
            let response = v["type"] == "response_item";
            if agent == "codex"
                && previous_source == Some(!response)
                && result
                    .messages
                    .back()
                    .is_some_and(|last| last.role == m.role && last.content == m.content)
            {
                if let Some(last) = result.messages.back_mut() {
                    if last.images.iter().all(Option::is_none) {
                        last.images = m.images;
                    }
                }
                previous_source = None;
                if progress_boundary(v, true) {
                    boundary = result.messages.len();
                }
                return true;
            }
            if m.role == Role::User {
                actions = activity::Recorder::default();
                finish_turn(
                    &mut result.messages,
                    boundary,
                    state == AgentSessionState::Completed,
                );
                boundary = 0;
                state = AgentSessionState::Unknown;
            }
            previous_source = Some(response);
            bytes += m.size();
            result.messages.push_back(m);
        }
        if let Some(last) = result.messages.back_mut() {
            actions.observe(v, agent, |action| {
                let size = action.size();
                if last.activities.len() >= 256 || last.size() + size > 128 * 1024 {
                    result.partial = true;
                    return;
                }
                bytes += size;
                last.activities.push(action);
            });
        }
        while result.messages.len() > 150 || bytes > 512 * 1024 {
            bytes -= result.messages.pop_front().unwrap().size();
            boundary = boundary.saturating_sub(1);
            result.partial = true;
        }
        if progress_boundary(v, agent == "codex") {
            boundary = result.messages.len();
        }
        if let Some((next, _)) = crate::session_activity::classify_session_event(v, agent) {
            // Claude records a duration even when the final message was an API error.
            if state != AgentSessionState::Failed || v["subtype"] != "turn_duration" {
                state = next;
            }
        }
        true
    })?;
    finish_turn(
        &mut result.messages,
        boundary,
        state == AgentSessionState::Completed
            && session.activity.state == AgentSessionState::Completed,
    );
    result.codex_question = !pending.is_empty();
    result.pending_questions = pending.ready();
    result.partial |= partial;
    Ok(result)
}

// Human input goes through stdin, never through argv or a shell.
pub fn arguments(agent: &str, resume: Option<&str>) -> Option<Vec<String>> {
    if let Some(id) = resume {
        let id = if agent == "deepseek-harness" {
            id.strip_prefix("session-")?
        } else {
            id
        };
        if id.len() != 36 || uuid::Uuid::parse_str(id).is_err() {
            return None;
        }
    }
    let mut args = match agent {
        "deepseek-harness" => vec!["--json"],
        "codex" if resume.is_some() => vec!["exec", "resume", "--json"],
        "codex" => vec!["exec", "--json"],
        "claude" => vec![
            "-p",
            "--verbose",
            "--output-format",
            "stream-json",
            "--include-partial-messages",
        ],
        _ => return None,
    };
    if let Some(id) = resume {
        if agent == "claude" {
            args.push("--resume");
        } else if agent == "deepseek-harness" {
            args.push("--session-id");
        }
        args.push(id);
    }
    if agent == "codex" {
        args.push("-");
    }
    Some(args.into_iter().map(str::to_owned).collect())
}

#[derive(Default)]
pub struct Output {
    pub id: Option<String>,
    pub answer: String,
    pub tool: bool,
    pub done: bool,
    streamed: bool,
}

impl Output {
    // Only consume known event fields. stderr and protocol errors can contain credentials.
    pub fn observe(&mut self, v: &Value) -> Result<(), &'static str> {
        match v["type"].as_str().unwrap_or_default() {
            "thread.started" => self.id = v["thread_id"].as_str().map(str::to_owned),
            "system" if v["subtype"] == "init" => {
                self.id = v["session_id"].as_str().map(str::to_owned)
            }
            "item.started" => self.tool = v["item"]["type"] != "agent_message",
            "item.completed" => {
                self.tool = false;
                if v["item"]["type"] == "agent_message" {
                    self.append(v["item"]["text"].as_str().unwrap_or_default());
                }
            }
            "stream_event" => {
                let e = &v["event"];
                if e["type"] == "content_block_start" {
                    self.tool = e["content_block"]["type"] == "tool_use";
                }
                if e["delta"]["type"] == "text_delta" {
                    self.streamed = true;
                    self.tool = false;
                    self.answer
                        .push_str(e["delta"]["text"].as_str().unwrap_or_default());
                }
            }
            "assistant" => {
                let content = &v["message"]["content"];
                self.tool = content
                    .as_array()
                    .is_some_and(|a| a.iter().any(|p| p["type"] == "tool_use"));
                if !self.streamed {
                    self.append(&text(content));
                }
                self.streamed = false;
            }
            "result" => {
                if v["is_error"] == true || v["subtype"] != "success" {
                    return Err("cli");
                }
                if self.answer.is_empty() {
                    self.append(v["result"].as_str().unwrap_or_default());
                }
                self.done = true;
            }
            "turn.completed" if !v["error"].is_null() => return Err("cli"),
            "turn.completed" => self.done = true,
            "turn.failed" => return Err("cli"),
            _ => {}
        }
        if self.answer.len() > 512 * 1024 {
            return Err("limit");
        }
        Ok(())
    }

    fn append(&mut self, value: &str) {
        if value.is_empty() {
            return;
        }
        if !self.answer.is_empty() {
            self.answer.push_str("\n\n");
        }
        self.answer.push_str(value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    #[test]
    fn harness_native_history_and_resume_are_scoped_to_the_main_session() {
        let tmp = tempfile::tempdir().unwrap();
        let id = format!("session-{}", uuid::Uuid::new_v4());
        let dir = tmp
            .path()
            .join(".agentacle/harness/sessions/project")
            .join(&id);
        fs::create_dir_all(&dir).unwrap();
        let events = [
            json!({"type":"session","id":id,"cwd":dir,"delegationDepth":0}),
            json!({"type":"turn/start"}),
            json!({"type":"user/message","data":{"role":"user","source":{"kind":"user"},"content":"question"}}),
            json!({"type":"user/message","data":{"role":"user","source":{"kind":"internal"},"content":"private"}}),
            json!({"type":"assistant/message","data":{"message":{"role":"assistant","source":{"kind":"model"},
                "content":[{"type":"thinking","text":"private"},{"type":"text","text":"answer"}]}}}),
            json!({"type":"turn/end","data":{"reason":{"kind":"completed"}}}),
        ];
        fs::write(
            dir.join("session.v4.jsonl"),
            events
                .iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap();
        let s = crate::discover_local_sessions(tmp.path()).pop().unwrap();
        assert_eq!(s.activity.agent_id, "deepseek-harness");
        assert_eq!(s.activity.session_id, id);
        assert_eq!(s.activity.state, AgentSessionState::Completed);
        let view = history(tmp.path(), &s).unwrap();
        assert_eq!(
            view.messages
                .iter()
                .map(|m| m.content.as_str())
                .collect::<Vec<_>>(),
            ["question", "answer"]
        );
        assert_eq!(
            arguments("deepseek-harness", Some(&id)).unwrap(),
            ["--json", "--session-id", &id]
        );
        assert!(arguments("deepseek-harness", Some("session-invalid")).is_none());
    }

    #[test]
    fn five_sources_expose_only_visible_text_from_the_selected_session() {
        let dir = tempfile::tempdir().unwrap();
        for (folder, events) in [
            (
                ".codex/sessions",
                vec![
                    json!({"type":"response_item","payload":{"type":"message","role":"user","content":"internal"}}),
                    json!({"type":"event_msg","payload":{"type":"user_message","message":"question"}}),
                    json!({"type":"event_msg","payload":{"type":"agent_message","message":"answer"}}),
                ],
            ),
            (
                ".claude/projects",
                vec![
                    json!({"type":"user","message":{"content":"question"}}),
                    json!({"type":"user","message":{"content":[{"type":"tool_result","content":"internal"}]}}),
                    json!({"type":"assistant","message":{"content":[{"type":"thinking","text":"internal"},{"type":"text","text":"answer"}]}}),
                ],
            ),
            (
                ".workbuddy/projects",
                vec![
                    json!({"type":"message","role":"user","content":[
                        {"type":"input_text","text":"<system-reminder data-role=\"additional-data\">\ninternal\n</system-reminder>"},
                        {"type":"input_text","text":"<user_query>question</user_query>"},
                        {"type":"input_text","text":"<image_local_path>internal</image_local_path>"}
                    ]}),
                    json!({"type":"message","role":"assistant","content":[{"type":"output_text","text":"answer"}]}),
                ],
            ),
            (
                ".codebuddy/projects",
                vec![
                    json!({"type":"message","role":"user","content":[{"type":"input_text",
                        "text":"<system-reminder>internal</system-reminder>\n<user_query>question</user_query>"}]}),
                    json!({"type":"message","role":"assistant","content":"answer"}),
                ],
            ),
            (".deepseek/sessions", vec![]),
        ] {
            let path = dir.path().join(folder);
            fs::create_dir_all(&path).unwrap();
            let mut lines = vec![json!({"cwd":path,"sessionId":"one"})];
            if events.is_empty() {
                lines.extend([json!({"type":"message","role":"user","content":"question"}),
                    json!({"type":"function_call_result","output":"internal"}),
                    json!({"type":"message","role":"assistant","content":[{"type":"text","text":"answer"}]})]);
            } else {
                lines.extend(events);
            }
            fs::write(
                path.join("one.jsonl"),
                lines
                    .iter()
                    .map(Value::to_string)
                    .collect::<Vec<_>>()
                    .join("\n"),
            )
            .unwrap();
        }
        let sessions = crate::discover_local_sessions(dir.path());
        assert_eq!(sessions.len(), 5);
        for mut s in sessions {
            assert_eq!(
                crate::session_trace::chat_title(dir.path(), &s).as_deref(),
                Some("question"),
                "{}",
                s.activity.agent_id
            );
            let h = history(dir.path(), &s).unwrap();
            assert_eq!(
                h.messages
                    .iter()
                    .map(|m| m.content.as_str())
                    .collect::<Vec<_>>(),
                ["question", "answer"]
            );
            assert!(recheck(dir.path(), &s).is_some());
            s.cwd = dir.path().to_owned();
            assert!(recheck(dir.path(), &s).is_none());
            s.file = dir.path().join("elsewhere.jsonl");
            fs::write(&s.file, b"{}").unwrap();
            assert!(history(dir.path(), &s).is_err());
        }
    }

    #[test]
    fn cards_keep_the_introduction_and_summary_outside_completed_work() {
        let card = json!({
            "type":"visualizer_show_widget_result","success":true,"title":"internal",
            "widget_code":r#"<svg xmlns="http://www.w3.org/2000/svg" width="100%" viewBox="0 0 680 400">
                <title>internal</title><script>internal</script><image href="https://internal"/>
                <g class="c-green"><rect x="40" y="60" width="600" height="120" rx="10" onclick="internal"/>
                <text class="th" x="56" y="82" dominant-baseline="central">更新 &amp; 缓存</text></g>
                <text x="40" y="160">password=internal</text></svg>"#
        });
        for folder in [
            ".workbuddy/projects",
            ".codebuddy/projects",
            ".deepseek/sessions",
        ] {
            let h = read_turn(
                folder,
                &[
                    json!({"type":"message","role":"user","content":"scan"}),
                    json!({"type":"message","role":"assistant","content":"scanning"}),
                    json!({"type":"function_call","name":"PowerShell","arguments":"internal"}),
                    json!({"type":"function_call_result","name":"PowerShell","output":"internal"}),
                    json!({"type":"message","role":"assistant","content":"results"}),
                    json!({"type":"function_call","name":"show_widget","arguments":"internal"}),
                    json!({"type":"function_call_result","name":"show_widget","status":"completed",
                    "output":[{"type":"input_text","text":card.to_string()}]}),
                    json!({"type":"message","role":"assistant","content":"summary"}),
                    json!({"type":"acp-terminal-state","stopReason":"end_turn"}),
                    json!({"type":"message","role":"user","content":"next"}),
                    json!({"type":"message","role":"assistant","content":"one"}),
                    json!({"type":"message","role":"assistant","content":"two"}),
                    json!({"type":"acp-terminal-state","stopReason":"end_turn"}),
                ],
            );
            assert_eq!(h.messages.len(), 8);
            assert!(h.messages[1].progress);
            assert_eq!(h.messages.iter().filter(|m| m.progress).count(), 1);
            assert_eq!(h.messages[2].content, "results");
            assert_eq!(h.messages[3].content, "更新 & 缓存\n••••••");
            assert_eq!(h.messages[4].content, "summary");
            let data = serde_json::to_value(h).unwrap();
            let widget = &data["messages"][3]["widget"];
            assert_eq!(widget["viewBox"], json!([0., 0., 680., 400.]));
            assert_eq!(widget["shapes"][0]["tone"], "c-green");
            assert_eq!(widget["shapes"][1]["heading"], true);
            assert!(!data.to_string().contains("internal"));
        }
    }

    #[test]
    fn workbuddy_thinking_is_redacted_and_separate_from_the_answer() {
        let events = [
            json!({"type":"message","role":"user","content":"question","timestamp":1000}),
            json!({"type":"reasoning","isMeta":true,"rawContent":[{"type":"reasoning_text","text":"internal"}]}),
            json!({"type":"reasoning","content":[],"timestamp":2000,"rawContent":[
                {"type":"reasoning_text","text":"**checking**\npassword=internal"},
                {"type":"other","text":"internal"},{"type":"reasoning_text","text":"next"}
            ]}),
            json!({"type":"message","role":"assistant","content":"progress"}),
            json!({"type":"function_call","name":"Read"}),
            json!({"type":"reasoning","rawContent":[{"type":"reasoning_text","text":"done"}]}),
            json!({"type":"message","role":"assistant","timestamp":45000,"content":"answer"}),
            json!({"type":"acp-terminal-state","stopReason":"end_turn"}),
        ];
        let h = read_turn(".workbuddy/projects", &events);
        assert_eq!(h.messages.len(), 5);
        assert_eq!(
            h.messages[1].thinking.as_deref(),
            Some("**checking**\n••••••\nnext")
        );
        assert!(h.messages[1].content.is_empty() && h.messages[2].progress);
        assert_eq!(h.messages[3].thinking.as_deref(), Some("done"));
        assert_eq!(h.messages[4].content, "answer");
        assert!(!serde_json::to_string(&h).unwrap().contains("internal"));
        for folder in [
            ".codebuddy/projects",
            ".deepseek/sessions",
            ".codex/sessions",
        ] {
            let h = read_turn(folder, &events);
            assert!(!serde_json::to_string(&h).unwrap().contains("checking"));
        }

        let h = read_turn(
            ".claude/projects",
            &[
                json!({"type":"user","message":{"content":"question"}}),
                json!({"type":"assistant","timestamp":"2026-12-21T00:00:01Z","message":{
                "content":[{"type":"thinking","thinking":"private thought"},{"type":"text","text":"answer"}],
                "stop_reason":"end_turn"}}),
            ],
        );
        let serialized = serde_json::to_string(&h).unwrap();
        assert!(!serialized.contains("private thought"));
    }

    fn read_turn(folder: &str, events: &[Value]) -> History {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(folder);
        fs::create_dir_all(&path).unwrap();
        let meta = json!({"cwd":path,"sessionId":"one"});
        let lines = std::iter::once(&meta)
            .chain(events)
            .map(Value::to_string)
            .collect::<Vec<_>>();
        fs::write(path.join("one.jsonl"), lines.join("\n")).unwrap();
        let session = crate::discover_local_sessions(dir.path()).remove(0);
        history(dir.path(), &session).unwrap()
    }

    #[test]
    fn request_images_are_inline_only_and_follow_visible_user_turns() {
        let text = "Look\n\n[Attachment: image.png]";
        let png = "data:image/png;base64,iVBORw0KGgo=";
        let history = read_turn(
            ".workbuddy/projects",
            &[
                json!({"type":"message","role":"user","content":[
                    {"type":"input_text","text":text},
                    {"type":"input_image","image_url":png},
                    {"type":"image_url","image_url":{"url":"https://example.invalid/private"}},
                    {"type":"tool_result","content":[{"type":"image","url":png}]}
                ]}),
                json!({"type":"message","role":"assistant","content":[
                    {"type":"output_text","text":text},{"type":"input_image","image_url":png}
                ]}),
            ],
        );
        assert_eq!(history.messages[0].images, [Some(png.to_owned()), None]);
        assert!(history.messages[1].images.is_empty());
        let history = read_turn(
            ".claude/projects",
            &[json!({"type":"user","message":{"role":"user","content":[
                {"type":"text","text":text},
                {"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBORw0KGgo="}}
            ]}})],
        );
        assert_eq!(history.messages[0].images, [Some(png.to_owned())]);
        let history = read_turn(
            ".codex/sessions",
            &[
                json!({"type":"event_msg","payload":{"type":"user_message","message":text}}),
                json!({"type":"response_item","payload":{"type":"message","role":"user","content":[
                    {"type":"input_text","text":text},{"type":"input_image","image_url":png}
                ]}}),
            ],
        );
        assert_eq!(history.messages.len(), 1);
        assert_eq!(history.messages[0].images, [Some(png.to_owned())]);
    }

    #[test]
    fn external_model_updates_are_host_only_and_error_payloads_stay_private() {
        let h = read_turn(
            ".codex/sessions",
            &[
                json!({"type":"turn_context","payload":{"model":"old"}}),
                json!({"type":"event_msg","payload":{"type":"task_complete","error":{"message":"private-error"}}}),
                json!({"type":"event_msg","payload":{"type":"thread_settings_applied","thread_settings":{"model":"private-model"}}}),
            ],
        );
        assert_eq!(h.client_model.as_deref(), Some("private-model"));
        assert!(!serde_json::to_string(&h).unwrap().contains("private-"));
        let h = read_turn(
            ".claude/projects",
            &[
                json!({"type":"assistant","message":{"stop_reason":"end_turn","model":"new"}}),
                json!({"type":"assistant","isSidechain":true,"message":{"stop_reason":"end_turn","model":"other"}}),
            ],
        );
        assert_eq!(h.client_model.as_deref(), Some("new"));
    }

    #[test]
    fn codex_actions_follow_visible_text_and_only_confirmed_edits_have_diffs() {
        let call = json!({"type":"response_item","payload":{"type":"function_call","name":"exec_command","call_id":"1","arguments":{"cmd":"git status private-input"}}});
        let patch =
            "*** Begin Patch\n*** Update File: src/main.rs\n@@\n-old\n+new\n+more\n*** End Patch";
        let events = [
            json!({"type":"event_msg","payload":{"type":"user_message","message":"question"}}),
            call.clone(),
            call,
            json!({"type":"event_msg","payload":{"type":"agent_message","message":"checking"}}),
            json!({"type":"response_item","payload":{"type":"custom_tool_call","name":"apply_patch","call_id":"2","input":patch}}),
            json!({"type":"response_item","payload":{"type":"custom_tool_call_output","call_id":"2","output":{"metadata":{"exit_code":0}}}}),
            json!({"type":"response_item","payload":{"type":"custom_tool_call","name":"apply_patch","call_id":"3","input":patch}}),
            json!({"type":"event_msg","payload":{"type":"patch_apply_end","call_id":"3","success":false}}),
            json!({"type":"response_item","payload":{"type":"reasoning","content":"private-input"}}),
        ];
        let data = serde_json::to_value(read_turn(".codex/sessions", &events)).unwrap();
        assert_eq!(data["thinking"], true);
        assert_eq!(
            data["messages"][0]["activities"],
            json!([{"kind":"command","labels":["status"]}])
        );
        let actions = &data["messages"][1]["activities"];
        assert_eq!(actions.as_array().unwrap().len(), 3);
        assert_eq!(
            actions[1]["change"],
            json!({"file":"main.rs","added":2,"removed":1,"diff":"-old\n+new\n+more\n"})
        );
        assert!(!data.to_string().contains("private-input"));
    }

    #[test]
    fn repeated_codex_events_are_counted_once_per_turn() {
        let turn = [
            json!({"type":"event_msg","payload":{"type":"user_message","message":"question"}}),
            json!({"type":"response_item","payload":{"type":"function_call","name":"exec_command","call_id":"x","arguments":{"cmd":"cargo test"}}}),
            json!({"type":"event_msg","payload":{"type":"exec_command_end","call_id":"x","command":["cargo","test"]}}),
            json!({"type":"event_msg","payload":{"type":"patch_apply_end","call_id":"p","success":true,
                "changes":{"src/a.rs":{"type":"update","unified_diff":"-a\n+b"}}}}),
        ];
        let mut events = turn.to_vec();
        events.push(turn[3].clone());
        events.extend(turn);
        let data = serde_json::to_value(read_turn(".codex/sessions", &events)).unwrap();
        for i in 0..2 {
            let items = &data["messages"][i]["activities"];
            assert_eq!(items.as_array().unwrap().len(), 2);
            assert_eq!(items[1]["change"]["diff"], "-a\n+b\n");
        }
    }

    #[test]
    fn native_edits_and_file_reads_are_bounded_and_redacted() {
        let edit = json!({"type":"user","message":{"content":[{"type":"tool_result","content":"private-output"}]},
            "toolUseResult":{"filePath":"private-dir/config.ts","structuredPatch":[{"lines":["-old","+password = private-output"]}]}});
        for folder in [
            ".claude/projects",
            ".deepseek/projects",
            ".workbuddy/projects",
            ".codebuddy/projects",
        ] {
            let h = read_turn(
                folder,
                &[
                    json!({"type":"message","role":"user","content":"question"}),
                    json!({"type":"assistant","message":{"content":[{"type":"tool_use","name":"Read","input":{"file_path":"private-dir"}}]}}),
                    json!({"type":"function_call","name":"search_files","arguments":"private-dir"}),
                    edit.clone(),
                ],
            );
            let data = serde_json::to_value(h).unwrap();
            let items = &data["messages"][0]["activities"];
            assert_eq!(items[0]["kind"], "read");
            assert_eq!(items[1]["kind"], "search");
            assert_eq!(
                items[2]["change"],
                json!({"file":"config.ts","added":1,"removed":1,"diff":""})
            );
            assert!(!data.to_string().contains("private-"));
        }
        let stream = json!({"type":"fileChange","status":"completed","changes":[
            {"path":"src/a.rs","kind":{"type":"update"},"diff":"--- a\n+++ b\n@@ -1 +1 @@\n-a\n+b"},
            {"path":".env","kind":{"type":"add"},"diff":"private-output"},
            {"path":"huge","kind":{"type":"add"},"diff":"a\n".repeat(12000)}
        ]});
        let items = serde_json::to_value(completed_changes(&stream)).unwrap();
        assert_eq!(items[0]["change"]["diff"], "-a\n+b\n");
        assert_eq!(items[1]["change"]["diff"], "");
        assert_eq!(items[2]["change"]["diff"], "");
    }

    #[test]
    fn only_fold_finished_work_with_a_separate_answer() {
        let mut events = vec![
            json!({"type":"user","message":{"content":"question"}}),
            json!({"type":"assistant","message":{"content":[{"type":"text","text":"checking"}]}}),
            json!({"type":"assistant","message":{"content":[{"type":"tool_use","name":"Read"}]}}),
            json!({"type":"user","message":{"content":[{"type":"tool_result","content":"internal"}]}}),
            json!({"type":"assistant","message":{"content":"answer","stop_reason":"end_turn"}}),
        ];
        for folder in [".claude/projects", ".deepseek/projects"] {
            let h = read_turn(folder, &events);
            assert_eq!(h.messages.len(), 3);
            assert!(h.messages[1].progress && !h.messages[2].progress);
        }
        events.pop();
        assert!(!read_turn(".claude/projects", &events).messages[1].progress);
        events.push(
            json!({"type":"assistant","isApiErrorMessage":true,"message":{"content":"failed"}}),
        );
        events.push(json!({"type":"system","subtype":"turn_duration"}));
        events.push(json!({"type":"user","message":{"content":"retry"}}));
        assert!(!read_turn(".claude/projects", &events).messages[1].progress);

        let mut codex = vec![
            json!({"type":"event_msg","payload":{"type":"user_message","message":"question"}}),
            json!({"type":"event_msg","payload":{"type":"agent_message","message":"checking"}}),
            json!({"type":"response_item","payload":{"type":"message","phase":"commentary","role":"assistant",
                "content":[{"type":"output_text","text":"checking"}]}}),
            json!({"type":"event_msg","payload":{"type":"agent_message","message":"answer","phase":"final_answer"}}),
        ];
        assert!(!read_turn(".codex/sessions", &codex).messages[1].progress);
        codex.push(json!({"type":"event_msg","payload":{"type":"task_complete"}}));
        codex.push(json!({"type":"event_msg","payload":{"type":"task_started"}}));
        let h = read_turn(".codex/sessions", &codex);
        assert_eq!(h.messages.len(), 3);
        assert!(h.messages[1].progress && !h.messages[2].progress);
    }

    #[test]
    fn user_context_is_removed_before_masking_and_rendering() {
        let reminder = "<system-reminder data-role=\"user-context\">\n<user_query>internal</user_query>\n</system-reminder>";
        let user = |content: Value| {
            message(
                &json!({"type":"message","role":"user","content":content}),
                "workbuddy",
            )
        };
        let query = "<user_query>再扫描一次\npassword=dummy\n\n第二段</user_query>";
        let combined = format!("{reminder}\n{reminder}\n{query}");
        for content in [
            json!(combined),
            json!([{"type":"input_text","text":combined}]),
        ] {
            assert_eq!(
                user(content).unwrap().content,
                "再扫描一次\n••••••\n\n第二段"
            );
        }
        assert!(user(json!(reminder)).is_none());
        assert_eq!(
            user(json!(format!("{reminder}\nplain"))).unwrap().content,
            "plain"
        );
        assert!(user(json!(
            "<system-reminder data-role=\"user-context\">internal"
        ))
        .is_none());
        assert!(user(json!("<user_query>  </user_query>")).is_none());
        let claude = json!({"type":"user","message":{"content":[
            {"type":"text","text":"<ide_selection>internal</ide_selection>"},
            {"type":"text","text":"<ide_opened_file>internal</ide_opened_file>\n<div>你好</div>"},
            {"type":"text","text":"第二行"}
        ]}});
        assert_eq!(
            message(&claude, "claude").unwrap().content,
            "<div>你好</div>\n第二行"
        );
    }

    #[test]
    fn masks_credentials_and_multiline_blocks() {
        for sample in [
            "authorization: Bearer dummy",
            "api_key:\ndummy",
            "-----BEGIN PRIVATE KEY-----\ndummy\n-----END PRIVATE KEY-----",
            "sk-dummy",
            "password=dummy",
        ] {
            assert!(!mask(sample).contains("dummy"));
        }
        assert_eq!(mask("hello\n中文"), "hello\n中文");
    }

    #[test]
    fn only_uuid_resume_and_finished_sessions_are_eligible() {
        let id = "12345678-abcd-1234-abcd-123456789abc";
        assert_eq!(
            arguments("codex", Some(id)).unwrap(),
            ["exec", "resume", "--json", id, "-"]
        );
        assert!(arguments("claude", Some(id))
            .unwrap()
            .ends_with(&["--resume".to_owned(), id.to_owned()]));
        assert!(arguments("claude", Some("--continue")).is_none());
        assert!(arguments("workbuddy", Some(id)).is_none());
        for state in [
            AgentSessionState::Running,
            AgentSessionState::WaitingPermission,
            AgentSessionState::Unknown,
            AgentSessionState::WaitingInput,
            AgentSessionState::Retrying,
        ] {
            assert!(!idle(state));
        }
        assert!(idle(AgentSessionState::Completed));
    }

    #[test]
    fn codex_async_questions_survive_ack_and_resolve_independently() {
        let mut pending = questions::Pending::default();
        for id in ["a", "b"] {
            pending.observe(&json!({"type":"response_item","payload":{
                "type":"function_call","name":"request_user_input_async","call_id":id,
                "arguments":{"questions":[{"title":id}]}
            }}));
            pending.observe(&json!({"type":"response_item","payload":{
                "type":"function_call_output","call_id":id,"output":r#"{"accepted":true}"#
            }}));
        }
        assert_eq!(pending.ready().len(), 2);
        let reply =
            json!([{"questionItemId":json!(["request_user_input_async","a",0]).to_string()}]);
        pending.observe(&json!({"type":"response_item","payload":{
            "type":"message","role":"user","content":[{"type":"input_text",
                "text":format!("<send_user_message_question_reply>\n{reply}\n</send_user_message_question_reply>")}]
        }}));
        assert_eq!(pending.ready().len(), 1);
        assert_eq!(pending.ready()[0].title, "b");
        pending.observe(&json!({"type":"event_msg","payload":{"type":"task_complete"}}));
        assert!(pending.is_empty());
    }

    #[test]
    fn codex_question_cards_follow_each_index_without_exposing_tool_data() {
        let args = json!({"questions":[
            {"title":"Choose","options":["One (recommended)","Two"]},
            {"title":"Explain"}
        ],"ignored":"private-argument"});
        let call = json!({"type":"response_item","payload":{
            "type":"function_call","name":"request_user_input_async","call_id":"private-call","arguments":args.to_string()
        }});
        let ack = json!({"type":"response_item","payload":{
            "type":"function_call_output","call_id":"private-call","output":r#"{"accepted":true}"#
        }});
        let mut events = vec![call];
        let read = |events: &[Value]| read_turn(".codex/sessions", events);
        assert!(read(&events).pending_questions.is_empty());
        events.push(ack);
        let history = read(&events);
        assert_eq!(history.pending_questions.len(), 2);
        assert_eq!(
            history.pending_questions[0].options,
            ["One (recommended)", "Two"]
        );
        assert!(!serde_json::to_string(&history)
            .unwrap()
            .contains("private-"));
        for index in 0..2 {
            let reply = json!([{"questionItemId":json!(["request_user_input_async","private-call",index]).to_string(),
                "question":"Choose","answer":""}]);
            events.push(json!({"type":"response_item","payload":{"type":"message","role":"user",
                "content":[{"type":"input_text","text":format!("<send_user_message_question_reply>{reply}</send_user_message_question_reply>")}]}}));
            let current = read(&events);
            assert_eq!(current.codex_question, index == 0);
            if index == 0 {
                assert_eq!(current.pending_questions.len(), 1);
                assert_eq!(
                    current.pending_questions[0].id,
                    history.pending_questions[1].id
                );
            }
        }
    }

    #[test]
    fn codex_restricted_and_rejected_questions_never_reach_the_card() {
        for row in [
            json!({"title":"private-value","isSecret":true}),
            json!({"title":"private-value","options":["api_key"]}),
            json!({"title":"private-value","options":["same","same"]}),
        ] {
            let mut pending = questions::Pending::default();
            pending.observe(&json!({"type":"response_item","payload":{
                "type":"function_call","name":"request_user_input_async","call_id":"x",
                "arguments":{"questions":[row,{"title":"Other"}]}
            }}));
            for accepted in [true, false] {
                pending.observe(&json!({"type":"response_item","payload":{
                    "type":"function_call_output","call_id":"x","output":json!({"accepted":accepted}).to_string()
                }}));
                assert_eq!(pending.is_empty(), !accepted);
                assert!(pending.ready().is_empty());
            }
        }
    }

    #[test]
    fn workbuddy_login_failure_keeps_the_user_turn_and_allows_resume() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join(".workbuddy/projects/repo");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("one.jsonl");
        let user = json!({"type":"message","sessionId":"one","cwd":dir,"role":"user",
            "content":[{"type":"input_text","text":"hello"}]});
        let error = json!({"type":"message","role":"assistant","status":"incomplete",
            "providerData":{"agent":"cli","error":{}},
            "content":[{"type":"output_text","text":"Authentication required. Please use /login command to sign in to your account"}]});
        fs::write(&path, format!("{user}\n{error}\n")).unwrap();
        let session = crate::discover_local_sessions(home.path()).remove(0);
        assert_eq!(session.activity.state, AgentSessionState::Failed);
        let h = history(home.path(), &session).unwrap();
        assert!(h.workbuddy_login);
        assert_eq!(h.messages.len(), 1);
        assert_eq!(h.messages[0].content, "hello");
        let answer = json!({"type":"message","role":"assistant","status":"completed",
            "content":[{"type":"output_text","text":"ok"}]});
        fs::write(&path, format!("{user}\n{error}\n{user}\n{answer}\n")).unwrap();
        let h = history(home.path(), &session).unwrap();
        assert!(!h.workbuddy_login);
        assert_eq!(h.messages.back().unwrap().content, "ok");
    }

    #[test]
    fn delete_only_the_selected_idle_transcript() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join(".codex/sessions");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.jsonl");
        let other = dir.join("other.txt");
        fs::write(&other, "keep").unwrap();
        let write = |event: &str| {
            fs::write(
                &file,
                json!({
                    "type":"event_msg","cwd":dir,"sessionId":"a","payload":{"type":event}
                })
                .to_string(),
            )
            .unwrap()
        };
        write("task_started");
        let running = crate::discover_local_sessions(home.path()).remove(0);
        assert!(delete_transcript(home.path(), &running).is_err());
        write("task_complete");
        let mut done = crate::discover_local_sessions(home.path()).remove(0);
        done.activity.session_id = "other".into();
        assert!(delete_transcript(home.path(), &done).is_err());
        done.activity.session_id = "a".into();
        delete_transcript(home.path(), &done).unwrap();
        assert!(!file.exists() && other.is_file());
    }

    #[test]
    fn codex_desktop_history_reads_visible_blocks_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".codex/sessions");
        fs::create_dir_all(&path).unwrap();
        let lines = [
            json!({"type":"session_meta","payload":{"cwd":path,"id":"desktop"}}),
            json!({"type":"response_item","payload":{"type":"message","role":"developer","content":[{"type":"input_text","text":"internal"}]}}),
            json!({"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"# AGENTS.md instructions for test"},{"type":"input_text","text":"<environment_context>internal"},{"type":"input_text","text":"你好"}]}}),
            json!({"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"你好！"},{"type":"reasoning","text":"hidden"}]}}),
            json!({"type":"event_msg","payload":{"type":"agent_message","message":"你好！"}}),
        ];
        fs::write(
            path.join("desktop.jsonl"),
            lines
                .iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap();
        let sessions = crate::discover_local_sessions(dir.path());
        let h = history(dir.path(), &sessions[0]).unwrap();
        assert_eq!(h.messages.len(), 2);
        assert_eq!(h.messages[0].content, "你好");
        assert_eq!(h.messages[1].content, "你好！");
    }

    #[test]
    fn streams_once_and_does_not_return_tool_or_reasoning_data() {
        let mut out = Output::default();
        for v in [
            json!({"type":"stream_event","event":{"delta":{"type":"text_delta","text":"hello"}}}),
            json!({"type":"assistant","message":{"content":[{"type":"text","text":"hello"}]}}),
            json!({"type":"assistant","message":{"content":[{"type":"tool_use","input":"hidden"}]}}),
            json!({"type":"result","subtype":"success","result":"hello"}),
        ] {
            out.observe(&v).unwrap();
        }
        assert!(out.done && out.answer == "hello");
        let mut out = Output::default();
        for v in [
            json!({"type":"thread.started","thread_id":"id"}),
            json!({"type":"item.completed","item":{"type":"reasoning","text":"hidden"}}),
            json!({"type":"item.completed","item":{"type":"agent_message","text":"visible"}}),
            json!({"type":"turn.completed"}),
        ] {
            out.observe(&v).unwrap();
        }
        assert!(out.done && out.answer == "visible" && out.id.as_deref() == Some("id"));
        assert!(out.observe(&json!({"type":"turn.failed"})).is_err());
    }
}
