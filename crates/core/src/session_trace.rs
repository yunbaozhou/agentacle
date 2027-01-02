//! Bounded, read-only projection of session events. Only a masked user preview
//! accompanies metadata. Never expose tool arguments, output or opaque call IDs.
use crate::{session_activity::classify_interactive_tool, LocalSession};
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

pub(crate) mod actions;

#[derive(Default, Serialize)]
pub struct Trace {
    pub turns: Vec<Turn>,
    pub partial: bool,
}

#[derive(Default, Serialize)]
pub struct Turn {
    start: i64,
    end: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    preview: Option<String>,
    steps: Vec<Step>,
    context: Option<u64>,
    window: Option<u64>,
}

#[derive(Default, Serialize)]
pub struct Step {
    kind: &'static str,
    name: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    actions: Vec<&'static str>,
    at: i64,
    end: Option<i64>,
    issue: Option<&'static str>,
    usage: Option<Usage>,
    exit: Option<i32>,
    purpose: Option<&'static str>,
}

#[derive(Serialize)]
struct Usage {
    // Inclusive prompt total across all formats.
    input: u64,
    output: u64,
    read: Option<u64>,
    write: Option<u64>,
}

fn usage(v: &Value, separate_cache: bool) -> Option<Usage> {
    let input = v["input_tokens"]
        .as_u64()
        .or_else(|| v["prompt_tokens"].as_u64())
        .or_else(|| v["inputTokens"].as_u64())?;
    let output = v["output_tokens"]
        .as_u64()
        .or_else(|| v["completion_tokens"].as_u64())
        .or_else(|| v["outputTokens"].as_u64())?;
    let read = [
        &v["cached_input_tokens"],
        &v["prompt_tokens_details"]["cached_tokens"],
        &v["prompt_cache_hit_tokens"],
        &v["cache_read_input_tokens"],
        &v["cached_tokens"],
        &v["cacheReadTokens"],
    ]
    .into_iter()
    .find_map(Value::as_u64);
    let write = v["cache_creation_input_tokens"]
        .as_u64()
        .or_else(|| v["cache_write_input_tokens"].as_u64())
        .or_else(|| v["cacheWriteTokens"].as_u64());
    let input = if separate_cache {
        input
            .checked_add(read.unwrap_or(0))?
            .checked_add(write.unwrap_or(0))?
    } else {
        input
    };
    Some(Usage {
        input,
        output,
        read: read.filter(|&n| n <= input),
        write,
    })
}

fn safe_name(v: &Value) -> Option<String> {
    let s = v.as_str()?;
    let lower = s.to_ascii_lowercase();
    if s.is_empty()
        || s.len() > 96
        || !s
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.:/".contains(&c))
        || s.split(|c: char| !c.is_ascii_alphanumeric())
            .any(|part| part.len() >= 32)
        || [
            "sk-",
            "ghp_",
            "github_pat_",
            "apikey",
            "api_key",
            "api-key",
            "bearer",
            "secret",
            "password",
            "aiza",
        ]
        .iter()
        .any(|m| lower.contains(m))
    {
        return None;
    }
    Some(s.to_owned())
}

pub(crate) fn timestamp(v: &Value) -> Option<i64> {
    v.as_i64()
        .or_else(|| {
            chrono::DateTime::parse_from_rfc3339(v.as_str()?)
                .ok()
                .map(|t| t.timestamp_millis())
        })
        .filter(|t| (0..=8_640_000_000_000_000).contains(t))
}

pub fn read(home: &Path, session: &LocalSession) -> io::Result<Trace> {
    if !matches!(
        session.activity.agent_id.as_str(),
        "workbuddy" | "claude" | "codex" | "deepseek-harness"
    ) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut parser = Parser::default();
    let partial = visit_records(crate::session_chat::checked_file(home, session)?, |v| {
        parser.observe(v, &session.activity.agent_id);
        parser.count < 20000 && parser.trace.turns.len() < 2000
    })?;
    parser.trace.partial |= partial;
    Ok(parser.trace)
}

pub(crate) fn visit_records(
    mut file: std::fs::File,
    mut visit: impl FnMut(&Value) -> bool,
) -> io::Result<bool> {
    let length = file.metadata()?.len();
    let offset = length.saturating_sub(32 * 1024 * 1024);
    file.seek(SeekFrom::Start(offset))?;
    let mut lines = BufReader::new(file.take(length - offset));
    if offset > 0 {
        lines.skip_until(b'\n')?;
    }
    let mut partial = offset > 0;
    let mut line = Vec::new();
    loop {
        line.clear();
        if lines
            .by_ref()
            .take(4 * 1024 * 1024)
            .read_until(b'\n', &mut line)?
            == 0
        {
            break;
        }
        if line.len() == 4 * 1024 * 1024 && line.last() != Some(&b'\n') {
            lines.skip_until(b'\n')?;
            partial = true;
            continue;
        }
        if let Ok(v) = serde_json::from_slice::<Value>(&line) {
            if !visit(&v) {
                partial = true;
                break;
            }
        } else if !line.iter().all(u8::is_ascii_whitespace) {
            partial = true;
        }
    }
    Ok(partial)
}

/// Resolve titles for chat and trace lists. Keep prompts out of the shared
/// activity inventory, and read the beginning even when history is truncated.
pub fn chat_title(home: &Path, session: &LocalSession) -> Option<String> {
    let file = crate::session_chat::checked_file(home, session).ok()?;
    first_request_title(
        file,
        &session.activity.agent_id,
        &session.activity.session_id,
    )
}

fn first_request_title(reader: impl Read, agent: &str, session_id: &str) -> Option<String> {
    let lines = BufReader::new(reader.take(4 * 1024 * 1024)).lines();
    for line in lines.take(128).map_while(Result::ok) {
        let Ok(record) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if record["sessionId"]
            .as_str()
            .is_some_and(|id| id != session_id)
        {
            continue;
        }
        if let Some(preview) = user_preview(&record, agent) {
            // A masked line may have been an attachment marker.
            let title = preview.split("••••••").next()?.trim_end();
            return (!title.is_empty()).then(|| title.to_owned());
        }
    }
    None
}

fn user_preview(v: &Value, agent: &str) -> Option<String> {
    let message = crate::session_chat::message(v, agent)?;
    if message.role != crate::session_chat::Role::User {
        return None;
    }
    // Drop inline attachment bodies and Codex desktop context before clipping.
    let content = message.content.trim();
    let content = if agent == "codex" && content.starts_with("# Files mentioned by the user:") {
        content.split_once("# My request:")?.1.trim()
    } else {
        content
    };
    if content.starts_with("# AGENTS.md") || content.starts_with('<') {
        return None;
    }
    let mut chars = content
        .lines()
        .take_while(|line| !line.trim_start().starts_with("[Attachment:"))
        .flat_map(str::split_whitespace)
        .flat_map(|word| word.chars().chain(std::iter::once(' ')));
    let mut preview: String = chars.by_ref().take(160).collect();
    if chars.any(|c| !c.is_whitespace()) {
        preview.push('…');
    }
    let preview = preview.trim_end();
    (!preview.is_empty()).then(|| preview.to_owned())
}

#[derive(Default)]
struct Parser {
    trace: Trace,
    calls: HashMap<String, usize>,
    messages: HashMap<String, usize>,
    model: Option<String>,
    window: Option<u64>,
    count: usize,
    codex_records: bool,
    last_total: Option<u64>,
    harness_step: Option<usize>,
}

impl Parser {
    fn begin(&mut self, at: i64) {
        self.calls.clear();
        self.messages.clear();
        self.trace.turns.push(Turn {
            start: at,
            end: at,
            window: self.window,
            ..Default::default()
        });
    }

    fn turn(&mut self, at: i64) -> &mut Turn {
        if self.trace.turns.is_empty() {
            self.begin(at);
        }
        let t = self.trace.turns.last_mut().unwrap();
        t.start = t.start.min(at);
        t.end = t.end.max(at);
        t
    }

    fn push(&mut self, step: Step) -> usize {
        self.count += 1;
        let t = self.turn(step.at);
        t.steps.push(step);
        t.steps.len() - 1
    }

    fn model(
        &mut self,
        at: i64,
        id: Option<&str>,
        usage: Option<Usage>,
        issue: Option<&'static str>,
        purpose: Option<&'static str>,
    ) {
        // Claude can repeat a message for each block. WorkBuddy may put the
        // same usage on each parallel call. Only count each message once.
        let name = self.model.clone();
        if let Some(i) = id.and_then(|id| self.messages.get(id)).copied() {
            let step = &mut self.turn(at).steps[i];
            if usage.is_some() {
                step.usage = usage;
            }
            if issue.is_some() {
                step.issue = issue;
            }
            return;
        }
        let i = self.push(Step {
            at,
            kind: "model",
            name,
            usage,
            issue,
            purpose,
            ..Default::default()
        });
        if let Some(id) = id {
            self.messages.insert(id.to_owned(), i);
        }
    }

    fn tool(&mut self, at: i64, id: &Value, call: &Value) {
        let name = safe_name(&call["name"]);
        let wait = name
            .as_deref()
            .and_then(classify_interactive_tool)
            .is_some();
        let i = self.push(Step {
            at,
            actions: actions::identify(name.as_deref().unwrap_or_default(), call),
            name,
            kind: if wait { "wait" } else { "tool" },
            ..Default::default()
        });
        if let Some(id) = id.as_str() {
            self.calls.insert(id.to_owned(), i);
        }
    }

    fn result(&mut self, at: i64, id: &Value, v: &Value, extra: &Value) {
        let exit = [
            &v["exit_code"],
            &v["exitCode"],
            &extra["exitCode"],
            &v["output"]["exit_code"],
        ]
        .into_iter()
        .find_map(|n| i32::try_from(n.as_i64()?).ok())
        .or_else(|| {
            v["output"]
                .as_str()
                .or_else(|| v["output"]["text"].as_str())?
                .lines()
                .take(3)
                .find_map(|line| line.strip_prefix("Exit code: ")?.trim().parse().ok())
        });
        let failed = exit.is_some_and(|n| n != 0)
            || v["providerData"]["error"].as_bool() == Some(true)
            || v["providerData"]["error"]
                .as_str()
                .is_some_and(|s| !s.is_empty())
            || v["is_error"] == true
            || v["isError"] == true
            || matches!(v["status"].as_str(), Some("failed" | "error"))
            || extra["isError"] == true;
        let issue = failed.then_some("toolFailed");
        if let Some(i) = id.as_str().and_then(|id| self.calls.remove(id)) {
            let step = &mut self.turn(at).steps[i];
            step.end = (at > step.at).then_some(at);
            step.exit = exit;
            step.issue = issue;
        } else {
            self.push(Step {
                at,
                name: safe_name(&v["name"]),
                kind: "result",
                issue,
                exit,
                ..Default::default()
            });
        }
    }

    fn mark(&mut self, at: i64, kind: &'static str, issue: Option<&'static str>) {
        self.push(Step {
            at,
            kind,
            issue,
            ..Default::default()
        });
    }

    fn observe(&mut self, v: &Value, agent: &str) {
        if agent == "deepseek-harness" {
            if let Some(at) = timestamp(&v["time"]) {
                self.harness(at, v);
            }
            return;
        }
        let Some(at) = timestamp(&v["timestamp"]) else {
            return;
        };
        let ty = v["type"].as_str().unwrap_or_default();
        if agent == "codex" {
            self.codex(at, ty, v);
        } else if matches!(agent, "workbuddy" | "codebuddy" | "deepseek")
            && !matches!(ty, "assistant" | "user" | "system")
        {
            self.workbuddy(at, ty, v, agent);
        } else {
            self.claude(at, ty, v);
        }
    }

    fn harness(&mut self, at: i64, v: &Value) {
        let data = &v["data"];
        let msg = &data["message"];
        match v["type"].as_str().unwrap_or_default() {
            "turn/start" => {
                self.harness_step = None;
                self.begin(at);
            }
            "step/start" => {
                self.harness_step = Some(self.push(Step {
                    kind: "model",
                    at,
                    name: self.model.clone(),
                    ..Default::default()
                }));
            }
            "step/end" => self.harness_step = None,
            "user/message" => {
                if let Some(preview) = user_preview(v, "deepseek-harness") {
                    self.turn(at).preview = Some(preview);
                }
            }
            "request/context" => {
                self.model = safe_name(&data["model"]);
                self.window = data["contextWindow"].as_u64();
                if let Some(t) = self.trace.turns.last_mut() {
                    t.window = self.window;
                }
            }
            "assistant/message" | "assistant/attempt" => {
                let attempt = v["type"] == "assistant/attempt";
                if !attempt && msg["source"]["kind"] != "model" {
                    return;
                }
                // A step also includes the tools. Stop model timing at the reply.
                let index = self.harness_step.take().unwrap_or_else(|| {
                    self.push(Step {
                        kind: "model",
                        at,
                        ..Default::default()
                    })
                });
                let name = safe_name(&msg["source"]["model"]).or_else(|| self.model.clone());
                let step = &mut self.turn(at).steps[index];
                step.name = name;
                step.end = (at > step.at).then_some(at);
                step.usage = usage(&data["usage"], true);
                // Attempts may also be cancelled. Only report an explicit error.
                if attempt
                    && data["stream"]
                        .as_array()
                        .and_then(|stream| stream.last())
                        .is_some_and(|event| event["chunk"]["reason"]["kind"] == "error")
                {
                    step.issue = Some("modelFailed");
                }
            }
            // The same calls also appear inside assistant content, without timings.
            "tool/call" => self.tool(at, &data["callId"], data),
            "tool/result" => self.result(at, &msg["toolCallId"], msg, &Value::Null),
            "compaction/end" => self.mark(at, "summary", None),
            "turn/end" => {
                self.harness_step = None;
                let issue = match data["reason"]["kind"].as_str() {
                    Some("completed") => None,
                    Some("aborted" | "cancelled") => Some("cancelled"),
                    Some("max-tokens") => Some("truncated"),
                    _ => Some("failed"),
                };
                self.mark(at, "finish", issue);
            }
            _ => (),
        }
    }

    fn workbuddy(&mut self, at: i64, ty: &str, v: &Value, agent: &str) {
        let data = &v["providerData"];
        let summary = data["isSummary"] == true || data["isCompactInternal"] == true;
        if ty == "message" && v["role"] == "user" && !summary {
            self.begin(at);
            self.turn(at).preview = user_preview(v, agent);
            return;
        }
        let assistant = ty == "message" && v["role"] == "assistant";
        if assistant || ty == "function_call" {
            let usage = usage(&data["rawUsage"], false).or_else(|| usage(&data["usage"], false));
            self.model = safe_name(&data["responseModelId"])
                .or_else(|| safe_name(&data["model"]))
                .or_else(|| safe_name(&data["requestModelId"]))
                .or_else(|| self.model.take());
            if assistant || usage.is_some() {
                self.model(
                    at,
                    data["messageId"].as_str(),
                    usage,
                    (v["status"] == "failed").then_some("modelFailed"),
                    summary.then_some("summary"),
                );
            }
        }
        match ty {
            "session-meta" => {
                self.window = v["contextWindow"].as_u64();
                if let Some(t) = self.trace.turns.last_mut() {
                    t.window = self.window;
                }
            }
            "context-usage" => {
                if let Some(t) = self.trace.turns.last_mut() {
                    t.context = v["contextTokens"].as_u64();
                }
            }
            "function_call" => self.tool(at, &v["callId"], v),
            "function_call_result" => self.result(at, &v["callId"], v, &data["toolResult"]),
            "acp-terminal-state" => self.mark(
                at,
                "finish",
                match v["stopReason"].as_str() {
                    _ if !v["error"].is_null() && v["error"] != false => Some("failed"),
                    Some("error" | "failed" | "refusal") => Some("failed"),
                    Some("max_tokens" | "max_turn_requests") => Some("truncated"),
                    Some("cancelled") => Some("cancelled"),
                    _ => None,
                },
            ),
            _ => (),
        }
    }

    fn codex(&mut self, at: i64, ty: &str, v: &Value) {
        let p = &v["payload"];
        match (ty, p["type"].as_str().unwrap_or_default()) {
            ("event_msg", "task_started") => {
                self.window = p["model_context_window"].as_u64().or(self.window);
                self.begin(at);
            }
            ("event_msg", "user_message") => {
                if self.trace.turns.last().is_none_or(|t| !t.steps.is_empty()) {
                    self.begin(at);
                }
                if let Some(preview) = user_preview(v, "codex") {
                    self.turn(at).preview = Some(preview);
                }
            }
            ("response_item", "message") if p["role"] == "user" => {
                // This envelope often duplicates user_message. Only fill an empty turn.
                if let Some(turn) = self
                    .trace
                    .turns
                    .last_mut()
                    .filter(|t| t.steps.is_empty() && t.preview.is_none())
                {
                    turn.preview = user_preview(v, "codex");
                }
            }
            ("turn_context", _) => self.model = safe_name(&p["model"]),
            ("token_usage_record", _) => {
                if let Some(u) = usage(&p["usage"], false) {
                    self.codex_records = true;
                    self.model = safe_name(&p["model"]).or_else(|| self.model.take());
                    self.model(at, p["response_id"].as_str(), Some(u), None, None);
                }
            }
            ("event_msg", "token_count") if !self.codex_records => {
                let info = &p["info"];
                if let Some(window) = info["model_context_window"].as_u64() {
                    self.window = Some(window);
                    self.turn(at).window = Some(window);
                }
                let total = info["total_token_usage"]["total_tokens"].as_u64();
                if total.is_some() && total == self.last_total {
                    return;
                }
                if let Some(u) = usage(&info["last_token_usage"], false) {
                    self.last_total = total;
                    self.model(at, None, Some(u), None, None);
                }
            }
            ("response_item", "function_call" | "custom_tool_call") => {
                self.tool(at, &p["call_id"], p)
            }
            ("response_item", "function_call_output" | "custom_tool_call_output") => {
                self.result(at, &p["call_id"], p, &Value::Null)
            }
            ("event_msg", "stream_error") => self.mark(at, "model", Some("retry")),
            ("event_msg", "error") | ("error", _) => self.mark(at, "model", Some("modelFailed")),
            ("event_msg", "task_complete") => {
                self.mark(at, "finish", (!p["error"].is_null()).then_some("failed"))
            }
            ("event_msg", "turn_aborted") => self.mark(at, "finish", Some("cancelled")),
            ("compacted", _) | ("event_msg", "context_compacted") => self.mark(at, "summary", None),
            _ => (),
        }
    }

    fn claude(&mut self, at: i64, ty: &str, v: &Value) {
        let msg = &v["message"];
        let blocks = msg["content"].as_array().into_iter().flatten();
        match ty {
            "user" => {
                let mut results = false;
                for block in blocks.filter(|b| b["type"] == "tool_result") {
                    results = true;
                    self.result(at, &block["tool_use_id"], block, &v["toolUseResult"]);
                }
                if !results && v["isMeta"] != true {
                    if v["isCompactSummary"] == true {
                        self.mark(at, "summary", None);
                    } else {
                        self.begin(at);
                        self.turn(at).preview = user_preview(v, "claude");
                    }
                }
            }
            "assistant" => {
                self.model = safe_name(&msg["model"]);
                let issue = if v["isApiErrorMessage"] == true || !v["error"].is_null() {
                    Some("modelFailed")
                } else if msg["stop_reason"] == "max_tokens" {
                    Some("truncated")
                } else {
                    None
                };
                self.model(
                    at,
                    msg["id"].as_str(),
                    usage(&msg["usage"], true),
                    issue,
                    None,
                );
                for block in blocks.filter(|b| b["type"] == "tool_use") {
                    self.tool(at, &block["id"], block);
                }
            }
            "system" => match v["subtype"].as_str() {
                Some("turn_duration") => self.mark(at, "finish", None),
                Some("api_error") => self.mark(at, "model", Some("modelFailed")),
                Some("retry" | "retrying") => self.mark(at, "model", Some("retry")),
                Some("compact_boundary") => self.mark(at, "summary", None),
                _ => (),
            },
            _ => (),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    #[test]
    fn actions_preserve_call_timing_and_never_forward_command_text() {
        let mut parser = Parser::default();
        let batch = r#"await eval(load("helper"))(["git ls-remote origin", "git rev-parse HEAD", `git diff --cached -- private-file`])"#;
        let single = r#"await tools.exec_command({cmd:`git commit -m "private-message"`})"#;
        for (id, input) in [("a", batch), ("b", single)] {
            parser.codex(
                100,
                "response_item",
                &json!({"payload":{
                    "type":"custom_tool_call","name":"exec","call_id":id,"input":input
                }}),
            );
        }
        parser.codex(
            788,
            "response_item",
            &json!({"payload":{
                "type":"custom_tool_call_output","call_id":"b","output":"private-output"
            }}),
        );
        let steps = &parser.trace.turns[0].steps;
        assert_eq!(steps[0].actions, ["remoteRefs", "revision", "staged"]);
        assert_eq!(steps[0].end, None);
        assert_eq!(steps[1].actions, ["commit"]);
        assert_eq!(steps[1].end, Some(788));
        assert!(!serde_json::to_string(steps).unwrap().contains("private-"));
        assert!(actions::identify("exec", &json!({"input":"print('git push')"})).is_empty());
        assert_eq!(
            actions::identify("Bash", &json!({"input":{"command":"cargo test"}})),
            ["test"]
        );
        assert_eq!(
            actions::identify(
                "run_shell",
                &json!({"arguments":r#"{"command":"rg private-pattern"}"#})
            ),
            ["search"]
        );
    }

    #[test]
    fn harness_trace_pairs_native_steps_and_excludes_private_content() {
        let temp = tempfile::tempdir().unwrap();
        let id = format!("session-{}", uuid::Uuid::new_v4());
        let dir = temp
            .path()
            .join(".agentacle/harness/sessions/repo")
            .join(&id);
        fs::create_dir_all(&dir).unwrap();
        let records = [
            json!({"type":"session","id":id,"cwd":dir,"delegationDepth":0}),
            json!({"type":"turn/start","time":100}),
            json!({"type":"step/start","time":110}),
            json!({"type":"user/message","time":111,"data":{"role":"user","source":{"kind":"user"},"content":"Check\npassword=private\n[Attachment: doc]\nprivate"}}),
            json!({"type":"user/message","time":112,"data":{"role":"user","source":{"kind":"internal"},"content":"private"}}),
            json!({"type":"request/context","time":113,"data":{"model":"demo","contextWindow":8192}}),
            json!({"type":"assistant/message","time":140,"data":{
                "message":{"role":"assistant","source":{"kind":"model","model":"demo"},
                    "content":[{"type":"reasoning","text":"private"},{"type":"tool-call","id":"private-id","name":"read"}]},
                "usage":{"inputTokens":10,"cacheReadTokens":60,"cacheWriteTokens":5,"outputTokens":4,"totalTokens":79}
            }}),
            json!({"type":"tool/call","time":150,"data":{"callId":"private-id","name":"read","arguments":"private"}}),
            json!({"type":"tool/result","time":180,"data":{"message":{"toolCallId":"private-id","isError":true,"content":"private"}}}),
            json!({"type":"step/end","time":181}),
            json!({"type":"step/start","time":190}),
            json!({"type":"assistant/message","time":210,"data":{"message":{"source":{"kind":"model"},"content":"private"}}}),
            json!({"type":"turn/end","time":220,"data":{"reason":{"kind":"completed"}}}),
            json!({"type":"turn/start","time":300}),
            json!({"type":"turn/end","time":320,"data":{"reason":{"kind":"aborted"}}}),
        ];
        fs::write(
            dir.join("session.v4.jsonl"),
            records.map(|v| v.to_string()).join("\n"),
        )
        .unwrap();
        let session = crate::discover_local_sessions(temp.path()).pop().unwrap();
        let trace = read(temp.path(), &session).unwrap();
        assert!(!trace.partial);
        assert_eq!(trace.turns.len(), 2);
        let t = &trace.turns[0];
        assert_eq!((t.start, t.end, t.window), (100, 220, Some(8192)));
        assert_eq!(t.preview.as_deref(), Some("Check ••••••"));
        assert_eq!(t.steps.len(), 4);
        let model = &t.steps[0];
        assert_eq!(
            (model.kind, model.name.as_deref(), model.at, model.end),
            ("model", Some("demo"), 110, Some(140))
        );
        let u = model.usage.as_ref().unwrap();
        assert_eq!(
            (u.input, u.output, u.read, u.write),
            (75, 4, Some(60), Some(5))
        );
        let tool = &t.steps[1];
        assert_eq!(
            (tool.kind, tool.at, tool.end, tool.issue),
            ("tool", 150, Some(180), Some("toolFailed"))
        );
        assert_eq!(tool.actions, ["read"]);
        assert_eq!((t.steps[2].at, t.steps[2].end), (190, Some(210)));
        assert!(t.steps[2].usage.is_none());
        assert_eq!((t.steps[3].kind, t.steps[3].issue), ("finish", None));
        assert_eq!(trace.turns[1].steps[0].issue, Some("cancelled"));
        assert!(!serde_json::to_string(&trace).unwrap().contains("private"));
    }

    #[test]
    fn harness_trace_handles_live_and_partial_steps_without_inventing_usage() {
        let mut p = Parser::default();
        for event in [
            json!({"type":"assistant/attempt","time":110,"data":{"stream":[{"type":"chunk","chunk":{
                "type":"finish","reason":{"kind":"error","error":{"message":"private"}}}}]}}),
            json!({"type":"turn/end","time":120,"data":{"reason":{"kind":"error"}}}),
            json!({"type":"turn/start","time":200}),
            json!({"type":"step/start","time":210}),
        ] {
            p.observe(&event, "deepseek-harness");
        }
        let failed = &p.trace.turns[0].steps;
        assert_eq!(failed[0].issue, Some("modelFailed"));
        assert_eq!(failed[0].end, None);
        assert_eq!(failed[1].issue, Some("failed"));
        let live = &p.trace.turns[1].steps[0];
        assert_eq!((live.kind, live.at, live.end), ("model", 210, None));
        assert!(live.usage.is_none());
        assert!(!serde_json::to_string(&p.trace).unwrap().contains("private"));
    }

    #[test]
    fn workbuddy_pairs_calls_and_only_previews_masked_user_text() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join(".workbuddy/projects/repo");
        fs::create_dir_all(&root).unwrap();
        let file = root.join("one.jsonl");
        let data = json!({"messageId":"private-id","model":"demo","rawUsage":{
            "prompt_tokens":100,"completion_tokens":7,"prompt_tokens_details":{"cached_tokens":60}
        }});
        let lines=[
          json!({"sessionId":"one","cwd":root,"type":"message","timestamp":1000,"role":"user","content":"Check this\npassword=private-prompt\n\n[Attachment: file]\nprivate-document"}),
          json!({"type":"function_call","timestamp":1020,"callId":"a","name":"read_file","arguments":"private-path","providerData":data}),
          json!({"type":"function_call","timestamp":1030,"callId":"b","name":"run_shell","providerData":data}),
          json!({"type":"function_call_result","timestamp":1080,"callId":"b","status":"failed","output":{"text":"Exit code: 2\nprivate-output"}}),
          json!({"type":"function_call_result","timestamp":1090,"callId":"a","status":"completed"}),
          json!({"type":"acp-terminal-state","timestamp":1100,"stopReason":"end_turn"}),
          json!({"type":"context-usage","timestamp":1110,"contextTokens":71}),
          json!({"type":"message","timestamp":1200,"role":"user"}),
          json!({"type":"function_call","timestamp":1210,"callId":"a","name":"sk-private-placeholder"}),
          json!({"type":"function_call_result","timestamp":1205,"callId":"a"}),
          json!({"type":"acp-terminal-state","timestamp":1300,"stopReason":"max_tokens"})
        ].map(|v|v.to_string()).join("\n");
        fs::write(&file, format!("{lines}\n{{")).unwrap();
        let mut s = crate::discover_local_sessions(temp.path()).pop().unwrap();
        let trace = read(temp.path(), &s).unwrap();
        assert!(trace.partial);
        assert_eq!(trace.turns.len(), 2);
        let t = &trace.turns[0];
        assert_eq!(t.preview.as_deref(), Some("Check this ••••••"));
        assert_eq!(t.context, Some(71));
        assert_eq!(t.end, 1100);
        assert_eq!(t.steps.len(), 4);
        let u = t.steps[0].usage.as_ref().unwrap();
        assert_eq!((u.input, u.read, u.output), (100, Some(60), 7));
        assert_eq!(t.steps[1].end, Some(1090));
        assert_eq!(t.steps[2].end, Some(1080));
        assert_eq!(t.steps[2].exit, Some(2));
        assert_eq!(t.steps[2].issue, Some("toolFailed"));
        assert_eq!(trace.turns[1].steps[0].end, None);
        assert_eq!(trace.turns[1].steps[1].issue, Some("truncated"));
        assert!(!serde_json::to_string(&trace).unwrap().contains("private"));
        s.file = temp.path().join("other.jsonl");
        fs::write(&s.file, lines).unwrap();
        assert!(read(temp.path(), &s).is_err());
    }

    #[test]
    fn completed_codex_turn_with_error_reports_failure_without_details() {
        let mut parser = Parser::default();
        parser.codex(1, "event_msg", &json!({"payload":{"type":"task_started"}}));
        parser.codex(
            2,
            "event_msg",
            &json!({"payload":{"type":"task_complete","error":{"message":"private"}}}),
        );
        assert_eq!(
            parser.trace.turns[0].steps.last().unwrap().issue,
            Some("failed")
        );
        assert!(!serde_json::to_string(&parser.trace)
            .unwrap()
            .contains("private"));
    }

    #[test]
    fn codex_prefers_visible_user_events_and_keeps_previews_in_their_turn() {
        let mut p = Parser::default();
        let item = json!({"timestamp":1001,"type":"response_item","payload":{
            "type":"message","role":"user","content":[
                {"type":"input_text","text":"# AGENTS.md instructions"},
                {"type":"input_text","text":"fallback"}
            ]
        }});
        let start = json!({"timestamp":1000,"type":"event_msg","payload":{"type":"task_started"}});
        p.observe(&start, "codex");
        p.observe(&item, "codex");
        p.observe(
            &json!({"timestamp":1002,"type":"event_msg","payload":{
                "type":"user_message","message":"visible"
            }}),
            "codex",
        );
        p.observe(&item, "codex");
        p.observe(&start, "codex");
        p.observe(&item, "codex");
        assert_eq!(p.trace.turns.len(), 2);
        assert_eq!(p.trace.turns[0].preview.as_deref(), Some("visible"));
        assert_eq!(p.trace.turns[1].preview.as_deref(), Some("fallback"));
    }

    #[test]
    fn new_agents_inherit_first_request_titles_without_title_registration() {
        let records = [
            json!({"type":"message","role":"assistant","content":"welcome"}),
            json!({"type":"message","role":"user","isMeta":true,"content":"internal"}),
            json!({"type":"message","role":"user","content":"首次请求\n[Attachment: file]\nprivate"}),
            json!({"type":"message","role":"user","content":"follow-up"}),
        ];
        let transcript = records.map(|v| v.to_string()).join("\n");
        assert_eq!(
            first_request_title(transcript.as_bytes(), "future-agent", "one").as_deref(),
            Some("首次请求")
        );
    }

    #[test]
    fn chat_titles_use_the_first_visible_request_without_reading_attachment_bodies() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path();
        let claude = home.join(".claude/projects/repo");
        let id = format!("session-{}", uuid::Uuid::new_v4());
        let harness = home.join(".agentacle/harness/sessions/repo").join(&id);
        fs::create_dir_all(&claude).unwrap();
        fs::create_dir_all(&harness).unwrap();
        let lines = |records: Vec<Value>| {
            records
                .iter()
                .map(Value::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        };
        fs::write(claude.join("one.jsonl"), lines(vec![
            json!({"sessionId":"one","cwd":claude,"type":"user","isMeta":true,"message":{"content":"internal"}}),
            json!({"sessionId":"other","type":"user","message":{"content":"other session"}}),
            json!({"type":"user","message":{"content":[{"type":"tool_result","content":"hidden"}]}}),
            json!({"sessionId":"one","type":"user","message":{"content":[{"type":"text","text":"修复\n 会话标题\n\n[Attachment: doc]\nprivate"}]}}),
            json!({"type":"assistant","message":{"content":"x".repeat(70000)}}),
            json!({"type":"user","message":{"content":"follow-up"}}),
        ])).unwrap();
        fs::write(harness.join("session.v4.jsonl"), lines(vec![
            json!({"type":"session","id":id,"cwd":harness,"delegationDepth":0}),
            json!({"type":"user/message","data":{"role":"user","source":{"kind":"internal"},"content":"hidden"}}),
            json!({"type":"user/message","data":{"role":"user","source":{"kind":"user"},"content":"检查页面\npassword=private\nmore"}}),
        ])).unwrap();
        let sessions = crate::discover_local_sessions(home);
        assert_eq!(sessions.len(), 2);
        for s in sessions {
            assert!(s.title.is_none());
            let expected = if s.activity.agent_id == "claude" {
                "修复 会话标题"
            } else {
                "检查页面"
            };
            assert_eq!(chat_title(home, &s).as_deref(), Some(expected));
            assert!(chat_title(&home.join("other"), &s).is_none());
        }
    }

    #[test]
    fn codex_chat_title_skips_workspace_context_and_stays_on_the_first_request() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join(".codex/sessions");
        fs::create_dir_all(&dir).unwrap();
        let records = [
            json!({"type":"session_meta","payload":{"id":"one","cwd":dir}}),
            json!({"type":"response_item","payload":{"type":"message","role":"user","content":[
                {"type":"input_text","text":"# AGENTS.md instructions for repo"},
                {"type":"input_text","text":"<environment_context>internal</environment_context>"},
                {"type":"input_text","text":"修复会话列表\n[Attachment: image.png]"}
            ]}}),
            json!({"type":"event_msg","payload":{"type":"user_message","message":"继续"}}),
        ];
        fs::write(
            dir.join("one.jsonl"),
            records.map(|v| v.to_string()).join("\n"),
        )
        .unwrap();
        let sessions = crate::discover_local_sessions(temp.path());
        assert_eq!(
            chat_title(temp.path(), &sessions[0]).as_deref(),
            Some("修复会话列表")
        );
    }

    #[test]
    fn preview_excludes_context_attachments_and_hidden_blocks() {
        let mut p = Parser::default();
        for payload in [
            json!({"type":"task_started"}),
            json!({"type":"user_message","message":"# Files mentioned by the user:\nfile\n# My request:\n请检查这个页面"}),
            json!({"type":"task_complete"}),
            json!({"type":"task_started"}),
            json!({"type":"user_message","message":"[Attachment: file]\nprivate-document"}),
        ] {
            p.observe(
                &json!({"timestamp":1000,"type":"event_msg","payload":payload}),
                "codex",
            );
        }
        assert_eq!(p.trace.turns.len(), 2);
        assert_eq!(p.trace.turns[0].preview.as_deref(), Some("请检查这个页面"));
        assert!(p.trace.turns[1].preview.is_none());
        p.observe(
            &json!({"timestamp":2000,"type":"user","message":{"content":[
                {"type":"thinking","text":"hidden"},{"type":"text","text":"测".repeat(165)}
            ]}}),
            "claude",
        );
        assert_eq!(
            p.trace.turns[2].preview,
            Some(format!("{}…", "测".repeat(160)))
        );
    }

    #[test]
    fn codex_does_not_bill_the_token_count_echo_or_duplicate_turn_start() {
        let mut p = Parser::default();
        for row in [
            json!({"timestamp":"2026-07-01T00:00:00Z","type":"event_msg","payload":{"type":"task_started","model_context_window":4096}}),
            json!({"timestamp":"2026-07-01T00:00:01Z","type":"event_msg","payload":{"type":"user_message"}}),
            json!({"timestamp":"2026-07-01T00:00:02Z","type":"response_item","payload":{"type":"custom_tool_call","name":"request_user_input","call_id":"one"}}),
            json!({"timestamp":"2026-07-01T00:00:03Z","type":"token_usage_record","payload":{"response_id":"m","model":"demo","usage":{"input_tokens":20,"output_tokens":7,"cached_input_tokens":9}}}),
            json!({"timestamp":"2026-07-01T00:00:04Z","type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":20,"output_tokens":7}}}}),
            json!({"timestamp":"2026-07-01T00:00:05Z","type":"response_item","payload":{"type":"custom_tool_call_output","call_id":"one"}}),
            json!({"timestamp":"2026-07-01T00:00:06Z","type":"event_msg","payload":{"type":"turn_aborted"}}),
        ] {
            p.observe(&row, "codex");
        }
        assert_eq!(p.trace.turns.len(), 1);
        let t = &p.trace.turns[0];
        assert_eq!(t.steps.len(), 3);
        assert_eq!(t.window, Some(4096));
        assert_eq!(t.steps[0].kind, "wait");
        assert_eq!(t.steps[0].end.unwrap() - t.steps[0].at, 3000);
        assert_eq!(t.steps[1].usage.as_ref().unwrap().input, 20);
        assert_eq!(t.steps[2].issue, Some("cancelled"));
    }

    #[test]
    fn claude_folds_blocks_and_tool_results_into_the_original_turn() {
        let mut p = Parser::default();
        p.claude(1, "user", &json!({"message":{"content":"start"}}));
        p.claude(2,"assistant",&json!({"message":{"id":"m","model":"demo","usage":{"input_tokens":10,"output_tokens":1}}}));
        p.claude(3,"assistant",&json!({"message":{"id":"m","model":"demo","usage":{"input_tokens":10,"output_tokens":8,"cache_creation_input_tokens":5,"cache_read_input_tokens":60},"content":[{"type":"tool_use","id":"a","name":"Bash"}]}}));
        p.claude(4,"user",&json!({"message":{"content":[{"type":"tool_result","tool_use_id":"a","is_error":true}]}}));
        assert_eq!(p.trace.turns.len(), 1);
        let steps = &p.trace.turns[0].steps;
        assert_eq!(steps.len(), 2);
        let u = steps[0].usage.as_ref().unwrap();
        assert_eq!((u.input, u.output), (75, 8));
        assert_eq!(steps[1].issue, Some("toolFailed"));
        assert_eq!(steps[1].end, Some(4));
    }
}
