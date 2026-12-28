//! Request attribution: which conversation, turn, activity and project a
//! request belongs to. Works only from the request the agent already sent;
//! nothing here is persisted beyond the short labels handed to the log sink.

use super::*;

/// Labels used when nothing better is known, or when prompt text may not be
/// recorded.
pub(crate) const DEFAULT_CONVERSATION_NAME: &str = "Agent conversation";
pub(crate) const DEFAULT_TURN_NAME: &str = "User request";

/// Keep what kind of step a request was, drop what it was about (a file
/// name, a command): the target is taken from the conversation content.
pub(crate) fn redact_intent_target(activity_name: &str) -> String {
    match activity_name.strip_prefix(REQUEST_INTENT_PREFIX) {
        Some(intent) => {
            let kind = intent.split('|').next().unwrap_or_default();
            format!("{REQUEST_INTENT_PREFIX}{kind}|")
        }
        None => String::new(),
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ConversationHint {
    pub(crate) trace: agentacle_core::RequestTrace,
    pub(crate) route: Option<RouteIdentity>,
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) turn_id: String,
    pub(crate) turn_index: i64,
    pub(crate) turn_name: String,
    pub(crate) project: ProjectContext,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ProjectContext {
    pub(crate) id: Option<String>,
    pub(crate) name: Option<String>,
    pub(crate) path: Option<String>,
    pub(crate) session_id: Option<String>,
}

#[derive(Debug)]
pub(crate) struct PendingClaudeProject {
    pub(crate) context: ProjectContext,
    pub(crate) observed_at: std::time::Instant,
}

#[derive(Debug, Default)]
pub(crate) struct ClaudeProjectTracker {
    pub(crate) pending: VecDeque<PendingClaudeProject>,
}

impl ClaudeProjectTracker {
    pub(crate) const MAX_PENDING: usize = 32;
    pub(crate) const MAX_AGE: std::time::Duration = std::time::Duration::from_secs(120);

    pub(crate) fn observe(&mut self, event: &ClaudeHookEvent) {
        if !matches!(
            event.event_name.as_str(),
            "UserPromptSubmit" | "PostToolUse" | "PostToolUseFailure"
        ) {
            return;
        }

        let path = agentacle_core::find_project_root(std::path::Path::new(&event.cwd));
        let Some(name) = path
            .file_name()
            .map(|value| value.to_string_lossy().trim().to_string())
            .filter(|value| !value.is_empty())
        else {
            return;
        };
        let path = path.to_string_lossy().to_string();

        // Parallel tool hooks from one Claude turn may arrive in a burst but
        // lead to one model request. Keep only the newest pending context for
        // that real Claude session.
        self.pending.retain(|pending| {
            pending.context.session_id.as_deref() != Some(event.session_id.as_str())
        });
        self.pending.push_back(PendingClaudeProject {
            context: ProjectContext {
                id: Some(path.clone()),
                name: Some(name),
                path: Some(path),
                session_id: Some(event.session_id.clone()),
            },
            observed_at: std::time::Instant::now(),
        });
        while self.pending.len() > Self::MAX_PENDING {
            self.pending.pop_front();
        }
    }

    pub(crate) fn take(&mut self) -> Option<ProjectContext> {
        let now = std::time::Instant::now();
        self.pending
            .retain(|pending| now.duration_since(pending.observed_at) <= Self::MAX_AGE);
        self.pending.pop_back().map(|pending| pending.context)
    }
}

#[derive(Debug)]
pub(crate) struct ConversationTracker {
    pub(crate) current_id: String,
    pub(crate) current_name: String,
    pub(crate) segment: u64,
    pub(crate) turn_index: i64,
    pub(crate) turn_fingerprint: Option<u64>,
    pub(crate) conversation_root_fingerprint: Option<u64>,
    pub(crate) turn_user_message_count: usize,
    pub(crate) turn_name: String,
}

impl ConversationTracker {
    pub(crate) fn new() -> Self {
        Self {
            current_id: new_conversation_id(1),
            current_name: DEFAULT_CONVERSATION_NAME.to_string(),
            segment: 1,
            turn_index: 0,
            turn_fingerprint: None,
            conversation_root_fingerprint: None,
            turn_user_message_count: 0,
            turn_name: DEFAULT_TURN_NAME.to_string(),
        }
    }

    /// Keep one user-visible matter for one conversation window. Only an
    /// explicit window id or clear/reset signal may create another matter.
    pub(crate) fn observe(
        &mut self,
        body: &Value,
        activity_name: Option<&str>,
    ) -> ConversationHint {
        let initial_name = first_user_text_activity_hint(body)
            .or_else(|| activity_name.map(str::to_string))
            .map(|name| clean_conversation_title(&name));

        // A client-provided id is the authoritative window boundary.
        if let Some(explicit_id) = explicit_conversation_id(body) {
            let same_conversation = explicit_id == self.current_id;
            self.current_id = explicit_id;
            if let Some(name) = explicit_conversation_name(body) {
                self.current_name = clean_conversation_title(&name);
            } else if !same_conversation {
                self.current_name =
                    initial_name.unwrap_or_else(|| DEFAULT_CONVERSATION_NAME.to_string());
            }
            if !same_conversation {
                self.reset_turn();
            }
            self.observe_turn(body, activity_name);
            return self.hint();
        }

        if explicit_reset_requested(body) {
            self.start_new_conversation(initial_name);
            self.observe_turn(body, activity_name);
            return self.hint();
        }

        // Claude IDE starts a fresh chat with a new one-message transcript but
        // does not currently send a conversation id or reset flag. Distinguish
        // that from context compaction: a compacted transcript keeps the
        // current turn text, while a genuinely new window has a new root text.
        if self.should_infer_new_conversation(body) {
            self.start_new_conversation(initial_name.clone());
        }

        // Same conversation — update the name if it's still the default.
        if self.current_name == DEFAULT_CONVERSATION_NAME {
            if let Some(name) = initial_name {
                self.current_name = name;
            }
        }
        self.observe_turn(body, activity_name);
        self.hint()
    }

    pub(crate) fn hint(&self) -> ConversationHint {
        ConversationHint {
            trace: Default::default(),
            route: None,
            id: self.current_id.clone(),
            name: self.current_name.clone(),
            turn_id: format!("{}:turn:{}", self.current_id, self.turn_index.max(1)),
            turn_index: self.turn_index.max(1),
            turn_name: self.turn_name.clone(),
            project: ProjectContext::default(),
        }
    }

    pub(crate) fn start_new_conversation(&mut self, initial_name: Option<String>) {
        self.segment += 1;
        self.current_id = new_conversation_id(self.segment);
        self.current_name =
            initial_name.unwrap_or_else(|| format!("Agent conversation {}", self.segment));
        self.reset_turn();
    }

    pub(crate) fn reset_turn(&mut self) {
        self.turn_index = 0;
        self.turn_fingerprint = None;
        self.conversation_root_fingerprint = None;
        self.turn_user_message_count = 0;
        self.turn_name = DEFAULT_TURN_NAME.to_string();
    }

    pub(crate) fn observe_turn(&mut self, body: &Value, activity_name: Option<&str>) {
        let Some(turn_name) = latest_user_text_activity_hint(body)
            .or_else(|| {
                (self.turn_index == 0)
                    .then(|| activity_name.map(str::to_string))
                    .flatten()
            })
            .map(|name| clean_conversation_title(&name))
        else {
            if self.turn_index == 0 {
                self.turn_index = 1;
            }
            return;
        };
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        turn_name.hash(&mut hasher);
        let fingerprint = hasher.finish();
        let user_message_count = user_message_count(body);
        if self.conversation_root_fingerprint.is_none() {
            self.conversation_root_fingerprint = Some(fingerprint);
        }
        if self.turn_fingerprint != Some(fingerprint)
            || user_message_count > self.turn_user_message_count
        {
            self.turn_index += 1;
            self.turn_fingerprint = Some(fingerprint);
            self.turn_user_message_count = user_message_count;
            self.turn_name = turn_name;
        }
    }

    pub(crate) fn should_infer_new_conversation(&self, body: &Value) -> bool {
        if user_message_count(body) != 1 || self.turn_user_message_count == 0 {
            return false;
        }
        let Some(name) =
            latest_user_text_activity_hint(body).map(|value| clean_conversation_title(&value))
        else {
            return false;
        };
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        name.hash(&mut hasher);
        let fingerprint = hasher.finish();
        self.conversation_root_fingerprint != Some(fingerprint)
            && self.turn_fingerprint != Some(fingerprint)
    }
}

pub(crate) fn user_message_count(body: &Value) -> usize {
    let messages = body
        .get("messages")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter(|item| {
                    item.get("role").and_then(Value::as_str) == Some("user")
                        && item
                            .get("content")
                            .and_then(content_text_for_activity)
                            .is_some()
                })
                .count()
        })
        .unwrap_or(0);
    let input = body
        .get("input")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter(|item| {
                    item.get("role").and_then(Value::as_str) == Some("user")
                        && item
                            .get("content")
                            .and_then(content_text_for_activity)
                            .is_some()
                })
                .count()
        })
        .unwrap_or(0);
    messages + input
}

pub(crate) fn extract_activity_hint(body: &Value) -> Option<String> {
    metadata_activity_hint(body).or_else(|| latest_user_text_activity_hint(body))
}

pub(crate) const REQUEST_INTENT_PREFIX: &str = "__agt_request_intent_v2__:";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RequestIntent {
    pub(crate) kind: &'static str,
    pub(crate) target: Option<String>,
}

/// Describe the observable input stage of this model call. We deliberately
/// classify what the request is processing instead of predicting which tool
/// the model might choose after the request has been sent.
pub(crate) fn request_purpose_activity_name(
    body: &Value,
    activity_name: Option<&str>,
) -> Option<String> {
    let _ = activity_name;
    let intent = classify_request_purpose(body);
    let target = intent.target.unwrap_or_default().replace('|', " ");
    Some(format!("{REQUEST_INTENT_PREFIX}{}|{target}", intent.kind))
}

pub(crate) fn classify_request_purpose(body: &Value) -> RequestIntent {
    if !latest_input_contains_tool_result(body) {
        return RequestIntent {
            kind: "analyze",
            target: None,
        };
    }

    let Some(context) = latest_tool_context(body) else {
        return RequestIntent {
            kind: "tool_result",
            target: None,
        };
    };
    let name = context.name.to_ascii_lowercase();
    let arguments = context.arguments.to_string();
    let haystack = format!("{name} {arguments}").to_ascii_lowercase();
    if [
        "cargo test",
        "npm test",
        "npm run build",
        "pytest",
        "dotnet test",
        "go test",
        "test_result",
        "test-result",
        "lint",
        "typecheck",
    ]
    .iter()
    .any(|keyword| haystack.contains(keyword))
    {
        RequestIntent {
            kind: "test_result",
            target: test_target(&haystack),
        }
    } else if ["apply_patch", "write_file", "edit_file", "replace_in_file"]
        .iter()
        .any(|keyword| haystack.contains(keyword))
    {
        RequestIntent {
            kind: "change_result",
            target: purpose_target(&context.arguments, "change"),
        }
    } else if [
        "search",
        "find",
        "grep",
        "ripgrep",
        "rg ",
        "glob",
        "select-string",
    ]
    .iter()
    .any(|keyword| haystack.contains(keyword))
    {
        RequestIntent {
            kind: "search_result",
            target: purpose_target(&context.arguments, "search"),
        }
    } else if [
        "read_file",
        "get-content",
        "view_file",
        "open_file",
        "read_mcp_resource",
    ]
    .iter()
    .any(|keyword| haystack.contains(keyword))
    {
        RequestIntent {
            kind: "file_result",
            target: purpose_target(&context.arguments, "file"),
        }
    } else if ["git diff", "git status", "git show", "git log"]
        .iter()
        .any(|keyword| haystack.contains(keyword))
    {
        RequestIntent {
            kind: "inspection_result",
            target: Some("Git changes".to_string()),
        }
    } else if name.contains("shell") || name.contains("command") || name.contains("exec") {
        RequestIntent {
            kind: "command_result",
            target: command_family(&haystack),
        }
    } else {
        RequestIntent {
            kind: "tool_result",
            target: friendly_tool_name(&context.name),
        }
    }
}

pub(crate) fn test_target(context: &str) -> Option<String> {
    for label in [
        "cargo test",
        "npm run build",
        "npm test",
        "pytest",
        "dotnet test",
        "go test",
        "typecheck",
        "lint",
    ] {
        if context.contains(label) {
            return Some(label.to_string());
        }
    }
    Some("test or build".to_string())
}

pub(crate) fn command_family(context: &str) -> Option<String> {
    for label in [
        "cargo",
        "npm",
        "pnpm",
        "yarn",
        "node",
        "python",
        "git",
        "powershell",
    ] {
        if context.contains(label) {
            return Some(label.to_string());
        }
    }
    Some("command".to_string())
}

pub(crate) fn friendly_tool_name(name: &str) -> Option<String> {
    let value = name
        .replace(['_', '-'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    (!value.is_empty()).then(|| truncate_chars(&value, 60))
}

pub(crate) fn tool_target(arguments: &Value) -> Option<String> {
    if let Value::String(raw) = arguments {
        let parsed = serde_json::from_str::<Value>(raw).ok()?;
        return tool_target(&parsed);
    }
    let object = arguments.as_object()?;
    for key in [
        "path",
        "file_path",
        "filename",
        "uri",
        "pattern",
        "query",
        "q",
        "ref_id",
    ] {
        if let Some(value) = object.get(key).and_then(Value::as_str) {
            let cleaned = value.split_whitespace().collect::<Vec<_>>().join(" ");
            if !cleaned.is_empty() {
                return Some(truncate_chars(&cleaned, 100));
            }
        }
    }
    None
}

pub(crate) fn purpose_target(arguments: &Value, purpose: &str) -> Option<String> {
    tool_target(arguments).or_else(|| target_from_argument_text(&argument_text(arguments), purpose))
}

pub(crate) fn argument_text(arguments: &Value) -> String {
    match arguments {
        Value::String(value) => value.clone(),
        Value::Object(object) => object
            .get("command")
            .or_else(|| object.get("SOURCE"))
            .or_else(|| object.get("source"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| arguments.to_string()),
        _ => arguments.to_string(),
    }
}

pub(crate) fn target_from_argument_text(text: &str, purpose: &str) -> Option<String> {
    if purpose == "change" {
        for marker in ["*** Update File:", "*** Add File:", "*** Delete File:"] {
            if let Some(rest) = text.split(marker).nth(1) {
                let target = rest.lines().next().unwrap_or("").trim();
                if !target.is_empty() {
                    return Some(truncate_chars(target, 100));
                }
            }
        }
    }

    let parts = text.split_whitespace().collect::<Vec<_>>();
    let candidate = match purpose {
        "search" => parts
            .iter()
            .position(|part| part.eq_ignore_ascii_case("rg"))
            .and_then(|index| {
                parts[index + 1..]
                    .iter()
                    .find(|part| !part.starts_with('-'))
                    .copied()
            }),
        "file" => parts
            .iter()
            .position(|part| {
                ["get-content", "read_file", "view_file", "open_file"]
                    .iter()
                    .any(|name| part.to_ascii_lowercase().contains(name))
            })
            .and_then(|index| parts.get(index + 1).copied()),
        _ => None,
    }?;
    let cleaned = candidate.trim_matches(['"', '\'', ',', ';', '(', ')']);
    (!cleaned.is_empty()).then(|| truncate_chars(cleaned, 100))
}

pub(crate) fn latest_input_contains_tool_result(body: &Value) -> bool {
    if let Some(messages) = body.get("messages").and_then(Value::as_array) {
        return messages.last().is_some_and(contains_tool_result);
    }
    if let Some(input) = body.get("input") {
        return match input {
            Value::Array(items) => items.last().is_some_and(contains_tool_result),
            value => contains_tool_result(value),
        };
    }
    if let Some(contents) = body.get("contents").and_then(Value::as_array) {
        return contents.last().is_some_and(contains_tool_result);
    }
    false
}

pub(crate) fn contains_tool_result(value: &Value) -> bool {
    match value {
        Value::Object(map) => {
            let kind = map.get("type").and_then(Value::as_str).unwrap_or("");
            kind == "tool_result"
                || kind == "function_call_output"
                || map.contains_key("functionResponse")
                || map.contains_key("function_response")
                || map.values().any(contains_tool_result)
        }
        Value::Array(items) => items.iter().any(contains_tool_result),
        _ => false,
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ToolCallContext {
    pub(crate) name: String,
    pub(crate) arguments: Value,
}

pub(crate) fn latest_tool_context(value: &Value) -> Option<ToolCallContext> {
    let mut contexts = Vec::new();
    collect_tool_context(value, &mut contexts);
    contexts.pop()
}

pub(crate) fn collect_tool_context(value: &Value, contexts: &mut Vec<ToolCallContext>) {
    match value {
        Value::Object(map) => {
            let kind = map.get("type").and_then(Value::as_str).unwrap_or("");
            let is_tool_call = matches!(kind, "tool_use" | "function_call");
            if is_tool_call {
                let name = map.get("name").and_then(Value::as_str).unwrap_or("");
                let arguments = map
                    .get("input")
                    .or_else(|| map.get("arguments"))
                    .or_else(|| map.get("args"))
                    .cloned()
                    .unwrap_or(Value::Null);
                contexts.push(ToolCallContext {
                    name: name.to_string(),
                    arguments,
                });
            }
            for key in ["functionCall", "function_call"] {
                if let Some(call) = map.get(key).and_then(Value::as_object) {
                    let name = call.get("name").and_then(Value::as_str).unwrap_or("");
                    let arguments = call
                        .get("args")
                        .or_else(|| call.get("arguments"))
                        .cloned()
                        .unwrap_or(Value::Null);
                    contexts.push(ToolCallContext {
                        name: name.to_string(),
                        arguments,
                    });
                }
            }
            for child in map.values() {
                collect_tool_context(child, contexts);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_tool_context(item, contexts);
            }
        }
        _ => {}
    }
}

pub(crate) fn observe_conversation(
    state: &GatewayState,
    agent: &str,
    project: ProjectContext,
    body: &Value,
    activity_name: Option<&str>,
) -> ConversationHint {
    let uncorrelated = project.id.is_none()
        && project.session_id.is_none()
        && explicit_conversation_id(body).is_none();
    if uncorrelated {
        let mut hint = ConversationTracker::new().observe(body, activity_name);
        hint.trace.identity = "independent".into();
        hint.project = project;
        return hint;
    }
    let key = json!([
        agent,
        project.id,
        project.session_id,
        explicit_conversation_id(body)
    ])
    .to_string();
    let mut hint = state
        .conversation
        .lock()
        .map(|mut trackers| {
            if trackers.len() >= 1024 && !trackers.contains_key(&key) {
                if let Some(old) = trackers.keys().next().cloned() {
                    trackers.remove(&old);
                }
            }
            trackers
                .entry(key)
                .or_insert_with(ConversationTracker::new)
                .observe(body, activity_name)
        })
        .unwrap_or_else(|_| ConversationTracker::new().observe(body, activity_name));
    hint.trace.identity = if explicit_conversation_id(body).is_some() {
        "conversation"
    } else if project.session_id.is_some() {
        "session"
    } else {
        "project"
    }
    .into();
    hint.project = project;
    hint
}

pub(crate) fn local_cache_scope(conversation: &ConversationHint, model: &str) -> String {
    let project_or_session = conversation
        .project
        .id
        .as_deref()
        .or(conversation.project.session_id.as_deref())
        .unwrap_or(&conversation.id);
    let provider = conversation
        .route
        .as_ref()
        .map(|route| route.provider_instance_id.as_str())
        .unwrap_or_default();
    let session = conversation
        .project
        .session_id
        .as_deref()
        .unwrap_or_default();
    let window = if conversation.trace.identity == "session" {
        session
    } else {
        &conversation.id
    };
    format!("{provider}\0{model}\0{project_or_session}\0{session}\0{window}")
}

pub(crate) fn new_conversation_id(segment: u64) -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    format!(
        "conversation-{}-{segment}-{}",
        chrono::Utc::now().timestamp_millis(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

pub(crate) fn metadata_value<'a>(body: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    let metadata = body.get("metadata")?.as_object()?;
    keys.iter().find_map(|key| metadata.get(*key))
}

/// Project attribution is accepted only from explicit local metadata. Prompt
/// text is deliberately ignored because guessing a repository from user
/// content would make token accounting misleading.
pub(crate) fn extract_project_context(headers: &HeaderMap, body: &Value) -> ProjectContext {
    let field = |header: &str, keys: &[&str], max_len: usize| {
        headers
            .get(header)
            // Callers set up before the rename still send `x-runtimedeck-*`.
            .or_else(|| headers.get(header.replacen("x-agentacle-", "x-runtimedeck-", 1)))
            .and_then(|value| value.to_str().ok())
            .and_then(|value| clean_project_field(value, max_len))
            .or_else(|| {
                project_metadata_value(body, keys)
                    .and_then(Value::as_str)
                    .and_then(|value| clean_project_field(value, max_len))
            })
    };

    let path = field(
        "x-agentacle-project-path",
        &[
            "project_path",
            "projectPath",
            "workspace_path",
            "workspacePath",
        ],
        4096,
    );
    let name = field(
        "x-agentacle-project-name",
        &[
            "project_name",
            "projectName",
            "workspace_name",
            "workspaceName",
        ],
        160,
    )
    .or_else(|| path.as_deref().and_then(project_name_from_path));
    let id = field(
        "x-agentacle-project-id",
        &["project_id", "projectId", "workspace_id", "workspaceId"],
        256,
    )
    .or_else(|| path.clone());

    ProjectContext {
        id,
        name,
        path,
        session_id: field("x-agentacle-session-id", &["session_id", "sessionId"], 180),
    }
}

pub(crate) fn project_context_for_request(
    state: &GatewayState,
    agent_id: &str,
    headers: &HeaderMap,
    body: &Value,
) -> ProjectContext {
    let explicit = extract_project_context(headers, body);
    if agent_id != "claude" {
        return explicit;
    }

    let hook = state
        .claude_projects
        .lock()
        .ok()
        .and_then(|mut projects| projects.take());
    let Some(hook) = hook else {
        return explicit;
    };

    merge_project_context(explicit, hook)
}

pub(crate) fn merge_project_context(
    explicit: ProjectContext,
    hook: ProjectContext,
) -> ProjectContext {
    // Explicit caller metadata is authoritative; the local hook fills fields
    // that Claude's API request does not expose and supplies its real session.
    ProjectContext {
        id: explicit.id.or(hook.id),
        name: explicit.name.or(hook.name),
        path: explicit.path.or(hook.path),
        session_id: hook.session_id.or(explicit.session_id),
    }
}

pub(crate) fn project_metadata_value<'a>(body: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    if let Some(value) = keys.iter().find_map(|key| body.get(*key)) {
        return Some(value);
    }
    let metadata = body.get("metadata")?;
    if let Some(value) = keys.iter().find_map(|key| metadata.get(*key)) {
        return Some(value);
    }
    let own = metadata
        .get("agentacle")
        .or_else(|| metadata.get("runtimedeck"))?;
    keys.iter().find_map(|key| own.get(*key))
}

pub(crate) fn clean_project_field(value: &str, max_len: usize) -> Option<String> {
    let value = value.trim();
    (!value.is_empty() && value.chars().count() <= max_len).then(|| value.to_string())
}

pub(crate) fn project_name_from_path(path: &str) -> Option<String> {
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .find(|part| !part.is_empty())
        .and_then(|part| clean_project_field(part, 160))
}

/// The conversation id the agent itself uses for this request: the id its
/// transcript is stored under. Agents state it for their own providers, so
/// reading it reveals nothing about the conversation's content.
pub(crate) fn agent_session_id(
    agent_id: &str,
    headers: &HeaderMap,
    body: &Value,
) -> Option<String> {
    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned)
    };
    let stated = match agent_id {
        "claude" => header("x-claude-code-session-id").or_else(|| claude_metadata_session(body)),
        // The thread is what Codex stores a transcript under. Older versions
        // spelled the headers with underscores.
        "codex" => header("thread-id")
            .or_else(|| header("session-id"))
            .or_else(|| header("session_id"))
            .or_else(|| header("conversation_id"))
            .or_else(|| {
                body.get("prompt_cache_key")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            }),
        _ => None,
    }?;
    // Both agents name transcripts by UUID; anything else is not that id.
    let id = stated.trim();
    (id.len() == 36 && uuid::Uuid::parse_str(id).is_ok()).then(|| id.to_ascii_lowercase())
}

/// Claude Code states its session in `metadata.user_id`: a JSON object in
/// current versions, a `…_session_<id>` suffix in older ones.
fn claude_metadata_session(body: &Value) -> Option<String> {
    let user_id = body.get("metadata")?.get("user_id")?.as_str()?;
    if let Ok(fields) = serde_json::from_str::<Value>(user_id) {
        return fields.get("session_id")?.as_str().map(str::to_owned);
    }
    user_id
        .rsplit_once("_session_")
        .map(|(_, id)| id.to_owned())
}

pub(crate) fn explicit_conversation_id(body: &Value) -> Option<String> {
    metadata_value(
        body,
        &["conversation_id", "conversationId", "thread_id", "threadId"],
    )
    .and_then(|v| v.as_str())
    .and_then(clean_activity_hint)
}

pub(crate) fn explicit_conversation_name(body: &Value) -> Option<String> {
    metadata_value(
        body,
        &[
            "conversation_name",
            "conversationName",
            "thread_name",
            "threadName",
        ],
    )
    .and_then(|v| v.as_str())
    .and_then(clean_activity_hint)
}

pub(crate) fn explicit_activity_id(body: &Value) -> Option<String> {
    metadata_value(
        body,
        &[
            "activity_id",
            "activityId",
            "task_id",
            "taskId",
            "window_id",
            "windowId",
        ],
    )
    .and_then(|v| v.as_str())
    .and_then(clean_activity_hint)
}

pub(crate) fn explicit_reset_requested(body: &Value) -> bool {
    metadata_value(
        body,
        &[
            "conversation_reset",
            "conversationReset",
            "context_reset",
            "contextReset",
            "clear",
        ],
    )
    .and_then(|v| v.as_bool())
    .unwrap_or(false)
}

pub(crate) fn metadata_activity_hint(body: &Value) -> Option<String> {
    let metadata = body.get("metadata")?.as_object()?;
    for key in [
        "activity_name",
        "activityName",
        "task_description",
        "taskDescription",
        "summary",
        "description",
    ] {
        if let Some(text) = metadata.get(key).and_then(|v| v.as_str()) {
            if let Some(clean) = clean_activity_hint(text) {
                return Some(clean);
            }
        }
    }
    None
}

pub(crate) fn latest_user_text_activity_hint(body: &Value) -> Option<String> {
    if let Some(messages) = body.get("messages").and_then(|v| v.as_array()) {
        for message in messages.iter().rev() {
            if message.get("role").and_then(|v| v.as_str()) != Some("user") {
                continue;
            }
            if let Some(content) = message.get("content") {
                if let Some(text) = content_text_for_activity(content) {
                    return Some(text);
                }
            }
        }
    }
    responses_input_text_activity_hint(body, true)
}

pub(crate) fn first_user_text_activity_hint(body: &Value) -> Option<String> {
    if let Some(messages) = body.get("messages").and_then(|v| v.as_array()) {
        for message in messages {
            if message.get("role").and_then(|v| v.as_str()) != Some("user") {
                continue;
            }
            if let Some(content) = message.get("content") {
                if let Some(text) = content_text_for_activity(content) {
                    return Some(text);
                }
            }
        }
    }
    responses_input_text_activity_hint(body, false)
}

pub(crate) fn content_text_for_activity(content: &Value) -> Option<String> {
    match content {
        Value::String(text) => clean_activity_hint(text),
        Value::Array(blocks) => {
            // Iterate in reverse and skip system-reminder / IDE-file blocks so
            // the activity hint reflects the user's actual instruction.
            for block in blocks.iter().rev() {
                let kind = block.get("type").and_then(|v| v.as_str()).unwrap_or("");
                if !matches!(kind, "text" | "input_text" | "output_text") {
                    continue;
                }
                if let Some(text) = block
                    .get("text")
                    .or_else(|| block.get("output"))
                    .and_then(|v| v.as_str())
                {
                    if is_system_injected_block(text) {
                        continue;
                    }
                    if let Some(clean) = clean_activity_hint(text) {
                        return Some(clean);
                    }
                }
            }
            None
        }
        _ => None,
    }
}

pub(crate) fn responses_input_text_activity_hint(body: &Value, latest: bool) -> Option<String> {
    let input = body.get("input")?;
    match input {
        Value::String(text) => clean_activity_hint(text),
        Value::Array(items) => {
            let iter: Box<dyn Iterator<Item = &Value>> = if latest {
                Box::new(items.iter().rev())
            } else {
                Box::new(items.iter())
            };
            for item in iter {
                if item.get("role").and_then(|v| v.as_str()) != Some("user") {
                    continue;
                }
                if let Some(content) = item.get("content") {
                    if let Some(text) = content_text_for_activity(content) {
                        return Some(text);
                    }
                }
            }
            None
        }
        _ => None,
    }
}

pub(crate) fn is_system_injected_block(text: &str) -> bool {
    let trimmed = text.trim();
    trimmed.starts_with("<system-reminder>")
        || trimmed.starts_with("<ide_opened_file>")
        || trimmed.starts_with("<ide_selection>")
}

pub(crate) fn clean_activity_hint(text: &str) -> Option<String> {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let cleaned = collapsed
        .trim_matches(|ch: char| ch == '"' || ch == '\'' || ch == '`')
        .trim();
    // Use character count, not byte length, so CJK text is measured correctly.
    if cleaned.chars().count() < 4 {
        return None;
    }
    Some(truncate_chars(cleaned, 120))
}

pub(crate) fn clean_conversation_title(text: &str) -> String {
    let mut cleaned = text.trim();
    if let Some(rest) = cleaned.strip_prefix("<session>") {
        cleaned = rest.trim();
    }
    for prefix in ["优化：", "优化:", "继续：", "继续:"] {
        if let Some(rest) = cleaned.strip_prefix(prefix) {
            cleaned = rest.trim();
            break;
        }
    }
    let without_number = cleaned
        .char_indices()
        .find(|(_, ch)| !ch.is_ascii_digit())
        .and_then(|(idx, _)| cleaned.get(idx..))
        .and_then(|rest| {
            rest.strip_prefix('、')
                .or_else(|| rest.strip_prefix('.'))
                .or_else(|| rest.strip_prefix(')'))
        })
        .map(str::trim)
        .filter(|value| !value.is_empty());
    without_number.unwrap_or(cleaned).to_string()
}

pub(crate) fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (idx, ch) in text.chars().enumerate() {
        if idx >= max_chars {
            out.push_str("...");
            return out;
        }
        out.push(ch);
    }
    out
}
