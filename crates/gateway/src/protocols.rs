//! Protocol conversion between Anthropic Messages and OpenAI Chat Completions.
//!
//! Claude Code speaks the Anthropic Messages API (`POST /v1/messages`). When the
//! target provider is OpenAI-compatible we translate the request to
//! `/v1/chat/completions` and translate the response back. See
//! `docs/new_product/04-rest-api-specification.md`.
//!
//! The `model` field on the outbound request is ALWAYS the runtime's model name
//! — never the value the client sent (Claude Code hardcodes Claude model ids).

use chrono;
use serde_json::{json, Map, Value};

/// Convert an Anthropic `/v1/messages` request body into an OpenAI
/// `/v1/chat/completions` request body.
///
/// `model_name` overrides whatever model the client requested.
pub fn anthropic_request_to_openai(body: &Value, model_name: Option<&str>) -> Value {
    let mut messages: Vec<Value> = Vec::new();

    // Anthropic `system` (string or array of text blocks) → leading system message.
    if let Some(system) = body.get("system") {
        if let Some(text) = system_to_text(system) {
            if !text.is_empty() {
                messages.push(json!({ "role": "system", "content": text }));
            }
        }
    }

    // Anthropic `messages` → OpenAI `messages`.
    if let Some(arr) = body.get("messages").and_then(|m| m.as_array()) {
        for msg in arr {
            convert_anthropic_message(msg, &mut messages);
        }
    }

    let mut out = Map::new();
    let model = model_name
        .or_else(|| body.get("model").and_then(|v| v.as_str()))
        .unwrap_or("gpt-4o");
    out.insert("model".into(), json!(model));
    out.insert("messages".into(), json!(messages));

    // max_tokens is required by Anthropic; pass through.
    if let Some(v) = body.get("max_tokens") {
        out.insert("max_tokens".into(), v.clone());
    }
    // Optional sampling params — pass through when present.
    for key in ["temperature", "top_p", "stop_sequences"] {
        if let Some(v) = body.get(key) {
            let openai_key = if key == "stop_sequences" { "stop" } else { key };
            out.insert(openai_key.into(), v.clone());
        }
    }
    if let Some(stream) = body.get("stream") {
        out.insert("stream".into(), stream.clone());
        // Request token usage in streaming responses so the final chunk
        // includes `usage.prompt_tokens` / `usage.completion_tokens`.
        if stream.as_bool() == Some(true) {
            out.insert("stream_options".into(), json!({"include_usage": true}));
        }
    }

    // tools: Anthropic [{name, description, input_schema}]
    //      → OpenAI    [{type:"function", function:{name, description, parameters}}]
    if let Some(tools) = body.get("tools").and_then(|t| t.as_array()) {
        let converted: Vec<Value> = tools.iter().filter_map(convert_anthropic_tool).collect();
        if !converted.is_empty() {
            out.insert("tools".into(), json!(converted));
        }
    }
    if let Some(tool_choice) = body.get("tool_choice") {
        out.insert("tool_choice".into(), convert_tool_choice(tool_choice));
    }

    Value::Object(out)
}

/// Flatten an Anthropic `system` value (string, or array of `{type:text,text}`)
/// into a single string.
fn system_to_text(system: &Value) -> Option<String> {
    match system {
        Value::String(s) => Some(s.clone()),
        Value::Array(blocks) => {
            let mut text = String::new();
            for block in blocks {
                if let Some(t) = block.get("text").and_then(|v| v.as_str()) {
                    text.push_str(t);
                }
            }
            Some(text)
        }
        _ => None,
    }
}

/// Convert one Anthropic message into zero or more OpenAI messages.
///
/// Anthropic content can be a string or an array of blocks (text, tool_use,
/// tool_result). Tool results become separate OpenAI `role:"tool"` messages.
fn convert_anthropic_message(msg: &Value, out: &mut Vec<Value>) {
    let role = msg.get("role").and_then(|r| r.as_str()).unwrap_or("user");
    let content = match msg.get("content") {
        Some(c) => c,
        None => return,
    };

    // Simple string content.
    if let Some(text) = content.as_str() {
        out.push(json!({ "role": role, "content": text }));
        return;
    }

    let blocks = match content.as_array() {
        Some(b) => b,
        None => return,
    };

    let mut text_parts = String::new();
    let mut tool_calls: Vec<Value> = Vec::new();
    let mut tool_results: Vec<Value> = Vec::new();

    for block in blocks {
        match block.get("type").and_then(|t| t.as_str()) {
            Some("text") => {
                if let Some(t) = block.get("text").and_then(|v| v.as_str()) {
                    text_parts.push_str(t);
                }
            }
            Some("tool_use") => {
                let id = block.get("id").and_then(|v| v.as_str()).unwrap_or("");
                let name = block.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let input = block.get("input").cloned().unwrap_or(json!({}));
                tool_calls.push(json!({
                    "id": id,
                    "type": "function",
                    "function": {
                        "name": name,
                        "arguments": input.to_string(),
                    }
                }));
            }
            Some("tool_result") => {
                let tool_use_id = block
                    .get("tool_use_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let result_text = tool_result_to_text(block.get("content"));
                tool_results.push(json!({
                    "role": "tool",
                    "tool_call_id": tool_use_id,
                    "content": result_text,
                }));
            }
            _ => {}
        }
    }

    // Tool results are emitted as standalone tool messages (they precede the
    // assistant turn in OpenAI's model, but Claude Code sends them in user turns;
    // emitting them in order preserves the conversation).
    if !tool_results.is_empty() {
        out.extend(tool_results);
    }

    // Assistant message with tool calls and/or text.
    if !tool_calls.is_empty() {
        let mut m = Map::new();
        m.insert("role".into(), json!(role));
        m.insert(
            "content".into(),
            if text_parts.is_empty() {
                Value::Null
            } else {
                json!(text_parts)
            },
        );
        m.insert("tool_calls".into(), json!(tool_calls));
        out.push(Value::Object(m));
    } else if !text_parts.is_empty() {
        out.push(json!({ "role": role, "content": text_parts }));
    }
}

/// Anthropic tool_result content can be a string or an array of text blocks.
fn tool_result_to_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(blocks)) => {
            let mut text = String::new();
            for block in blocks {
                if let Some(t) = block.get("text").and_then(|v| v.as_str()) {
                    text.push_str(t);
                }
            }
            text
        }
        Some(other) => other.to_string(),
        None => String::new(),
    }
}

fn convert_anthropic_tool(tool: &Value) -> Option<Value> {
    let name = tool.get("name")?.as_str()?;
    let mut function = Map::new();
    function.insert("name".into(), json!(name));
    if let Some(desc) = tool.get("description") {
        function.insert("description".into(), desc.clone());
    }
    if let Some(schema) = tool.get("input_schema") {
        function.insert("parameters".into(), schema.clone());
    }
    Some(json!({ "type": "function", "function": function }))
}

fn convert_tool_choice(tool_choice: &Value) -> Value {
    // Anthropic: {type:"auto"|"any"|"tool", name?} → OpenAI: "auto"|"required"|{type:function,...}
    match tool_choice.get("type").and_then(|t| t.as_str()) {
        Some("auto") => json!("auto"),
        Some("any") => json!("required"),
        Some("tool") => {
            let name = tool_choice
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            json!({ "type": "function", "function": { "name": name } })
        }
        _ => json!("auto"),
    }
}

/// Convert a non-streaming OpenAI `/v1/chat/completions` response into an
/// Anthropic Messages response.
pub fn openai_response_to_anthropic(body: &Value, model_name: Option<&str>) -> Value {
    let choice = body
        .get("choices")
        .and_then(|c| c.as_array())
        .and_then(|a| a.first());

    let message = choice.and_then(|c| c.get("message"));
    let finish_reason = choice
        .and_then(|c| c.get("finish_reason"))
        .and_then(|f| f.as_str());

    let mut content: Vec<Value> = Vec::new();

    // Text content.
    if let Some(text) = message
        .and_then(|m| m.get("content"))
        .and_then(|c| c.as_str())
    {
        if !text.is_empty() {
            content.push(json!({ "type": "text", "text": text }));
        }
    }

    // Tool calls → tool_use blocks.
    if let Some(tool_calls) = message
        .and_then(|m| m.get("tool_calls"))
        .and_then(|t| t.as_array())
    {
        for call in tool_calls {
            let id = call.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let function = call.get("function");
            let name = function
                .and_then(|f| f.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let arguments = function
                .and_then(|f| f.get("arguments"))
                .and_then(|v| v.as_str())
                .unwrap_or("{}");
            let input: Value = serde_json::from_str(arguments).unwrap_or(json!({}));
            content.push(json!({
                "type": "tool_use",
                "id": id,
                "name": name,
                "input": input,
            }));
        }
    }

    let stop_reason = map_finish_reason(finish_reason);

    let usage = body.get("usage");
    let input_tokens = usage
        .and_then(|u| u.get("prompt_tokens"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let output_tokens = usage
        .and_then(|u| u.get("completion_tokens"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);

    let id = body
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("msg_gateway");

    json!({
        "id": id,
        "type": "message",
        "role": "assistant",
        "model": model_name.unwrap_or_else(|| body.get("model").and_then(|v| v.as_str()).unwrap_or("")),
        "content": content,
        "stop_reason": stop_reason,
        "stop_sequence": null,
        "usage": {
            "input_tokens": input_tokens,
            "output_tokens": output_tokens,
        }
    })
}

/// OpenAI finish_reason → Anthropic stop_reason.
pub fn map_finish_reason(reason: Option<&str>) -> &'static str {
    match reason {
        Some("stop") => "end_turn",
        Some("length") => "max_tokens",
        Some("tool_calls") => "tool_use",
        Some("content_filter") => "end_turn",
        _ => "end_turn",
    }
}

// ─── Responses API ↔ Chat Completions ────────────────────────────────────────

/// Convert an OpenAI Responses API request body into a Chat Completions request body.
///
/// Codex CLI sends requests in Responses API format (`input[]`, `instructions`).
/// This function translates to Chat Completions format (`messages[]`) for providers
/// that don't natively support the Responses API.
pub fn responses_request_to_chat_completions(body: &Value, model_name: Option<&str>) -> Value {
    translate_responses_request(body, model_name).0
}

pub(crate) fn translate_responses_request(
    body: &Value,
    model_name: Option<&str>,
) -> (Value, ResponseTools) {
    let (tools, names) = ResponseTools::collect(body);
    let mut messages: Vec<Value> = Vec::new();

    // `instructions` → system message
    if let Some(instructions) = body.get("instructions").and_then(|v| v.as_str()) {
        if !instructions.is_empty() {
            messages.push(json!({ "role": "system", "content": instructions }));
        }
    }

    // `input[]` → `messages[]`
    if let Some(input) = body.get("input").and_then(|v| v.as_array()) {
        convert_responses_input(input, &mut messages, &names);
    }

    let mut out = Map::new();
    let model = model_name
        .or_else(|| body.get("model").and_then(|v| v.as_str()))
        .unwrap_or("gpt-4o");
    out.insert("model".into(), json!(model));
    out.insert("messages".into(), json!(messages));

    // Stream handling
    if let Some(stream) = body.get("stream") {
        out.insert("stream".into(), stream.clone());
        if stream.as_bool() == Some(true) {
            out.insert("stream_options".into(), json!({"include_usage": true}));
        }
    }

    if !tools.is_empty() {
        out.insert("tools".into(), Value::Array(tools));
    }

    // Optional parameters
    for key in ["temperature", "top_p", "max_tokens", "max_output_tokens"] {
        if let Some(v) = body.get(key) {
            let chat_key = if key == "max_output_tokens" {
                "max_tokens"
            } else {
                key
            };
            out.insert(chat_key.into(), v.clone());
        }
    }

    // tool_choice: Responses API uses a different format than Chat Completions
    if let Some(tool_choice) = body.get("tool_choice") {
        out.insert(
            "tool_choice".into(),
            convert_responses_tool_choice(tool_choice, &names),
        );
    }

    // Strip Responses-specific fields that Chat Completions doesn't understand.
    // These are silently ignored (no-op for Chat Completions providers).
    for key in ["previous_response_id", "reasoning", "truncation"] {
        let _ = body.get(key); // Explicitly ignore
    }

    (Value::Object(out), names)
}

// Chat Completions has a single function namespace. Only reverse aliases
// declared by this request, never infer a namespace from a model-supplied name.
#[derive(Default)]
pub(crate) struct ResponseTools(std::collections::HashMap<String, ResponseTool>);

struct ResponseTool {
    namespace: Option<String>,
    name: String,
    custom: bool,
}

impl ResponseTools {
    fn collect(body: &Value) -> (Vec<Value>, Self) {
        let mut tools = Vec::new();
        let mut names = Self::default();
        let additional = body["input"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|item| item["type"] == "additional_tools" && item["role"] == "developer");
        for group in std::iter::once(body).chain(additional) {
            for tool in group["tools"].as_array().into_iter().flatten() {
                if tool["type"] == "namespace" {
                    if let Some(namespace) = tool["name"].as_str() {
                        for child in tool["tools"].as_array().into_iter().flatten() {
                            names.add(child, Some(namespace), &mut tools);
                        }
                    }
                } else {
                    names.add(tool, None, &mut tools);
                }
            }
        }
        (tools, names)
    }

    fn add(&mut self, tool: &Value, namespace: Option<&str>, tools: &mut Vec<Value>) {
        let custom = tool["type"] == "custom";
        let mut converted = if custom {
            json!({"type":"function","function":{
                "name":tool["name"], "description":tool["description"].as_str().unwrap_or_default(),
                "parameters":{"type":"object","properties":{"input":{"type":"string"}},
                    "required":["input"],"additionalProperties":false}
            }})
        } else if let Some(function) = convert_responses_tool(tool) {
            function
        } else {
            return;
        };
        let Some(name) = converted["function"]["name"]
            .as_str()
            .filter(|n| !n.is_empty())
        else {
            return;
        };
        let mut alias = match namespace {
            Some(ns) => format!("{ns}__{name}"),
            None => name.to_owned(),
        };
        if alias.len() > 64
            || !alias
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
            || self.0.contains_key(&alias)
        {
            if self
                .0
                .values()
                .any(|t| t.namespace.as_deref() == namespace && t.name == name)
            {
                return;
            }
            let mut index = self.0.len();
            loop {
                alias = format!("codex_tool_{index}");
                if !self.0.contains_key(&alias) {
                    break;
                }
                index += 1;
            }
        }
        self.0.insert(
            alias.clone(),
            ResponseTool {
                name: name.to_owned(),
                namespace: namespace.map(str::to_owned),
                custom,
            },
        );
        converted["function"]["name"] = json!(alias);
        tools.push(converted);
    }

    fn alias<'a>(&'a self, item: &'a Value) -> &'a str {
        let name = item["name"].as_str().unwrap_or_default();
        let ns = item["namespace"].as_str();
        let mut matches = self.0.iter().filter(|(_, tool)| tool.name == name);
        if let Some((alias, _)) = matches
            .clone()
            .find(|(_, tool)| tool.namespace.as_deref() == ns)
        {
            return alias;
        }
        // Codex can omit the default namespace in recorded calls.
        if ns.is_none() {
            if let (Some((alias, _)), None) = (matches.next(), matches.next()) {
                return alias;
            }
        }
        name
    }

    pub(crate) fn custom(&self, name: &str) -> bool {
        self.0.get(name).is_some_and(|tool| tool.custom)
    }

    pub(crate) fn restore(&self, item: &mut Value) -> Result<(), &'static str> {
        if item["type"] != "function_call" {
            return Ok(());
        }
        let Some(tool) = item["name"].as_str().and_then(|name| self.0.get(name)) else {
            return Ok(());
        };
        item["name"] = json!(tool.name);
        if let Some(ns) = &tool.namespace {
            item["namespace"] = json!(ns);
        }
        if tool.custom {
            let input = if item["status"] == "in_progress" {
                String::new()
            } else {
                #[derive(serde::Deserialize)]
                #[serde(deny_unknown_fields)]
                struct CustomInput {
                    input: String,
                }
                serde_json::from_str::<CustomInput>(item["arguments"].as_str().unwrap_or_default())
                    .map_err(|_| "invalid custom tool input")?
                    .input
            };
            if let Some(fields) = item.as_object_mut() {
                fields.remove("arguments");
            }
            item["type"] = json!("custom_tool_call");
            item["input"] = json!(input);
        }
        Ok(())
    }
}

/// Convert a Responses API tool definition (flattened) to Chat Completions format (nested).
///
/// Responses API: `{type: "function", name: "...", description: "...", parameters: {...}}`
/// Chat Completions: `{type: "function", function: {name: "...", description: "...", parameters: {...}}}`
///
/// If the tool already has a `function` key (already in Chat Completions format), pass through.
/// Non-function tool types (e.g. `web_search_preview`, `code_interpreter`) are filtered out
/// because Chat Completions providers don't support them.
fn convert_responses_tool(tool: &Value) -> Option<Value> {
    let tool_type = tool.get("type").and_then(|t| t.as_str()).unwrap_or("");

    if tool_type != "function" {
        // Non-function tools (web_search, code_interpreter, etc.) are not
        // supported by Chat Completions providers. Filter them out.
        return None;
    }

    // Already in Chat Completions format (has nested `function` key)?
    if tool.get("function").is_some() {
        return Some(tool.clone());
    }

    // Flatten → nest: move name/description/parameters into a `function` object.
    let mut function = Map::new();
    if let Some(name) = tool.get("name") {
        function.insert("name".into(), name.clone());
    }
    if let Some(desc) = tool.get("description") {
        function.insert("description".into(), desc.clone());
    }
    if let Some(params) = tool.get("parameters") {
        function.insert("parameters".into(), params.clone());
    }
    // strict field if present
    if let Some(strict) = tool.get("strict") {
        function.insert("strict".into(), strict.clone());
    }

    Some(json!({ "type": "function", "function": function }))
}

/// Convert Responses API `tool_choice` to Chat Completions format.
///
/// Responses API: `"auto" | "none" | "required" | {type: "function", name: "..."}`
/// Chat Completions: `"auto" | "none" | "required" | {type: "function", function: {name: "..."}}`
fn convert_responses_tool_choice(tool_choice: &Value, names: &ResponseTools) -> Value {
    match tool_choice {
        Value::String(s) => match s.as_str() {
            "auto" | "none" | "required" => tool_choice.clone(),
            _ => json!("auto"),
        },
        Value::Object(obj) => {
            if obj.get("name").is_some_and(Value::is_string) {
                let name = names.alias(tool_choice);
                json!({ "type": "function", "function": { "name": name } })
            } else {
                json!("auto")
            }
        }
        _ => json!("auto"),
    }
}

/// Convert Responses API `input[]` items to Chat Completions `messages[]`.
fn convert_responses_input(input: &[Value], messages: &mut Vec<Value>, names: &ResponseTools) {
    let mut i = 0;
    while i < input.len() {
        let item = &input[i];
        let item_type = item.get("type").and_then(|t| t.as_str());

        match item_type {
            Some("message") => {
                let role = item
                    .get("role")
                    .and_then(|r| r.as_str())
                    .map(chat_role_for_responses_role)
                    .unwrap_or("user");
                let content = item.get("content");
                let text = responses_content_to_text(content);
                messages.push(json!({ "role": role, "content": text }));
            }
            Some("function_call" | "custom_tool_call") => {
                // Collect consecutive function_call items into one assistant message
                let mut tool_calls: Vec<Value> = Vec::new();
                while i < input.len() {
                    let curr = &input[i];
                    if !matches!(
                        curr["type"].as_str(),
                        Some("function_call" | "custom_tool_call")
                    ) {
                        break;
                    }
                    let id = curr.get("id").and_then(|v| v.as_str()).unwrap_or("");
                    let call_id = curr.get("call_id").and_then(|v| v.as_str()).unwrap_or(id);
                    let name = names.alias(curr);
                    let arguments = if curr["type"] == "custom_tool_call" {
                        json!({"input":curr["input"]}).to_string()
                    } else {
                        curr["arguments"].as_str().unwrap_or("{}").to_owned()
                    };
                    tool_calls.push(json!({
                        "id": call_id,
                        "type": "function",
                        "function": {
                            "name": name,
                            "arguments": arguments
                        }
                    }));
                    i += 1;
                }
                messages.push(json!({
                    "role": "assistant",
                    "content": null,
                    "tool_calls": tool_calls
                }));
                continue; // Don't increment i again
            }
            Some("function_call_output" | "custom_tool_call_output") => {
                let call_id = item.get("call_id").and_then(|v| v.as_str()).unwrap_or("");
                let output = responses_content_to_text(item.get("output"));
                messages.push(json!({
                    "role": "tool",
                    "tool_call_id": call_id,
                    "content": output
                }));
            }
            _ => {
                // Unknown type, try to extract text content
                if let Some(text) = item.get("content").and_then(|c| c.as_str()) {
                    messages.push(json!({ "role": "user", "content": text }));
                }
            }
        }
        i += 1;
    }
}

fn chat_role_for_responses_role(role: &str) -> &'static str {
    match role {
        "assistant" => "assistant",
        "system" | "developer" => "system",
        "tool" => "tool",
        "function" => "function",
        _ => "user",
    }
}

/// Extract text from Responses API content field.
/// Content can be: string, array of {type: "input_text"/"output_text", text}
fn responses_content_to_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(parts)) => {
            let mut text = String::new();
            for part in parts {
                if let Some(t) = part.get("text").and_then(|v| v.as_str()) {
                    text.push_str(t);
                }
            }
            text
        }
        Some(other) => other.to_string(),
        None => String::new(),
    }
}

/// Convert a Chat Completions response into a Responses API response.
pub fn chat_completions_response_to_responses(body: &Value, model_name: Option<&str>) -> Value {
    let choice = body
        .get("choices")
        .and_then(|c| c.as_array())
        .and_then(|a| a.first());

    let message = choice.and_then(|c| c.get("message"));

    let mut output: Vec<Value> = Vec::new();
    let mut item_id = 0usize;

    // Text content → message item
    if let Some(text) = message
        .and_then(|m| m.get("content"))
        .and_then(|c| c.as_str())
    {
        if !text.is_empty() {
            output.push(json!({
                "type": "message",
                "id": format!("msg_{:x}", item_id),
                "role": "assistant",
                "content": [{
                    "type": "output_text",
                    "text": text
                }],
                "status": "completed"
            }));
            item_id += 1;
        }
    }

    // Tool calls → function_call items
    if let Some(tool_calls) = message
        .and_then(|m| m.get("tool_calls"))
        .and_then(|t| t.as_array())
    {
        for call in tool_calls {
            let id = call.get("id").and_then(|v| v.as_str()).unwrap_or("");
            let function = call.get("function");
            let name = function
                .and_then(|f| f.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let arguments = function
                .and_then(|f| f.get("arguments"))
                .and_then(|v| v.as_str())
                .unwrap_or("{}");
            output.push(json!({
                "type": "function_call",
                "id": format!("fc_{:x}", item_id),
                "call_id": id,
                "name": name,
                "arguments": arguments,
                "status": "completed"
            }));
            item_id += 1;
        }
    }

    // Usage conversion
    let usage = body.get("usage");
    let input_tokens = usage
        .and_then(|u| u.get("prompt_tokens").and_then(|v| v.as_u64()))
        .unwrap_or(0);
    let output_tokens = usage
        .and_then(|u| u.get("completion_tokens").and_then(|v| v.as_u64()))
        .unwrap_or(0);

    let model = model_name.unwrap_or_else(|| {
        body.get("model")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown")
    });

    let id = body
        .get("id")
        .and_then(|v| v.as_str())
        .map(|s| format!("resp_{}", &s[s.len().saturating_sub(8)..]))
        .unwrap_or_else(|| "resp_gateway".to_string());

    json!({
        "id": id,
        "object": "response",
        "created_at": chrono::Utc::now().timestamp(),
        "status": "completed",
        "model": model,
        "output": output,
        "usage": {
            "input_tokens": input_tokens,
            "output_tokens": output_tokens,
            "total_tokens": input_tokens + output_tokens
        }
    })
}

// ─── Gemini GenerateContent ↔ OpenAI Chat Completions ────────────────────────

/// Convert a Gemini GenerateContent request body into an OpenAI
/// `/v1/chat/completions` request body.
///
/// Gemini CLI sends requests in its native format (`contents[]`,
/// `systemInstruction`, `generationConfig`). This translates to Chat
/// Completions for OpenAI-compatible providers.
pub fn gemini_request_to_openai(body: &Value, model_name: Option<&str>) -> Value {
    let mut messages: Vec<Value> = Vec::new();

    // systemInstruction → system message
    if let Some(system) = body.get("systemInstruction") {
        if let Some(text) = gemini_parts_to_text(system.get("parts")) {
            if !text.is_empty() {
                messages.push(json!({ "role": "system", "content": text }));
            }
        }
    }

    // contents[] → messages[]
    if let Some(contents) = body.get("contents").and_then(|c| c.as_array()) {
        for content in contents {
            let role = content
                .get("role")
                .and_then(|r| r.as_str())
                .unwrap_or("user");
            // Gemini uses "model" for assistant role
            let openai_role = if role == "model" { "assistant" } else { role };

            if let Some(text) = gemini_parts_to_text(content.get("parts")) {
                if !text.is_empty() {
                    messages.push(json!({ "role": openai_role, "content": text }));
                }
            }
        }
    }

    let mut out = Map::new();
    let model = model_name
        .or_else(|| body.get("model").and_then(|v| v.as_str()))
        .unwrap_or("gemini-2.5-pro");
    out.insert("model".into(), json!(model));
    out.insert("messages".into(), json!(messages));

    // generationConfig → OpenAI parameters
    if let Some(config) = body.get("generationConfig") {
        if let Some(v) = config.get("maxOutputTokens") {
            out.insert("max_tokens".into(), v.clone());
        }
        if let Some(v) = config.get("temperature") {
            out.insert("temperature".into(), v.clone());
        }
        if let Some(v) = config.get("topP") {
            out.insert("top_p".into(), v.clone());
        }
        if let Some(v) = config.get("stopSequences") {
            out.insert("stop".into(), v.clone());
        }
    }

    // Streaming: Gemini uses alt=sse query param, not body field.
    // We inject stream=true for the upstream provider when converting.
    // The gateway handler will check for :streamGenerateContent in the path.

    Value::Object(out)
}

/// Extract text from Gemini `parts` array.
/// Each part has `{ "text": "..." }` — we join all text parts.
fn gemini_parts_to_text(parts: Option<&Value>) -> Option<String> {
    let arr = parts?.as_array()?;
    let mut text = String::new();
    for part in arr {
        if let Some(t) = part.get("text").and_then(|v| v.as_str()) {
            text.push_str(t);
        }
    }
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

/// Convert a non-streaming OpenAI `/v1/chat/completions` response into a
/// Gemini GenerateContent response.
pub fn openai_response_to_gemini(body: &Value, model_name: Option<&str>) -> Value {
    let choice = body
        .get("choices")
        .and_then(|c| c.as_array())
        .and_then(|a| a.first());

    let message = choice.and_then(|c| c.get("message"));
    let finish_reason = choice
        .and_then(|c| c.get("finish_reason"))
        .and_then(|f| f.as_str());

    // Text content → candidates[0].content.parts[0].text
    let text = message
        .and_then(|m| m.get("content"))
        .and_then(|c| c.as_str())
        .unwrap_or("");

    let parts = if text.is_empty() {
        json!([])
    } else {
        json!([{ "text": text }])
    };

    // Map finish reason: OpenAI → Gemini
    let gemini_finish_reason = match finish_reason {
        Some("stop") => "STOP",
        Some("length") => "MAX_TOKENS",
        Some("tool_calls") => "STOP",
        Some("content_filter") => "SAFETY",
        _ => "STOP",
    };

    // Usage conversion
    let usage = body.get("usage");
    let prompt_tokens = usage
        .and_then(|u| u.get("prompt_tokens"))
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let completion_tokens = usage
        .and_then(|u| u.get("completion_tokens"))
        .and_then(|v| v.as_i64())
        .unwrap_or(0);

    let model = model_name.unwrap_or_else(|| {
        body.get("model")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown")
    });

    json!({
        "candidates": [{
            "content": {
                "role": "model",
                "parts": parts
            },
            "finishReason": gemini_finish_reason
        }],
        "usageMetadata": {
            "promptTokenCount": prompt_tokens,
            "candidatesTokenCount": completion_tokens,
            "totalTokenCount": prompt_tokens + completion_tokens
        },
        "modelVersion": model
    })
}

/// Map OpenAI SSE chunk delta content to Gemini SSE event format.
///
/// Gemini streaming SSE sends events like:
/// ```text
/// data: {"candidates":[{"content":{"parts":[{"text":"..."}]}}]}
/// ```
///
/// OpenAI sends:
/// ```text
/// data: {"choices":[{"delta":{"content":"..."}}]}
/// ```
///
/// This converts a single OpenAI streaming chunk's text delta to a Gemini
/// streaming event payload. Returns `None` if there's no text delta.
pub fn openai_stream_delta_to_gemini(chunk: &Value) -> Option<Value> {
    let choice = chunk
        .get("choices")
        .and_then(|c| c.as_array())
        .and_then(|a| a.first());

    let delta = choice?.get("delta")?;
    let text = delta.get("content")?.as_str()?;

    if text.is_empty() {
        return None;
    }

    Some(json!({
        "candidates": [{
            "content": {
                "role": "model",
                "parts": [{ "text": text }]
            }
        }]
    }))
}

/// Build the final Gemini streaming chunk with finish reason and usage.
///
/// Called when the OpenAI stream ends (either `[DONE]` or a chunk with
/// `finish_reason`).
pub fn gemini_stream_finish_event(
    finish_reason: Option<&str>,
    usage: Option<&Value>,
    model_name: Option<&str>,
) -> Value {
    let gemini_finish_reason = match finish_reason {
        Some("stop") => "STOP",
        Some("length") => "MAX_TOKENS",
        Some("tool_calls") => "STOP",
        Some("content_filter") => "SAFETY",
        _ => "STOP",
    };

    let prompt_tokens = usage
        .and_then(|u| u.get("prompt_tokens"))
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let completion_tokens = usage
        .and_then(|u| u.get("completion_tokens"))
        .and_then(|v| v.as_i64())
        .unwrap_or(0);

    let model = model_name.unwrap_or("unknown");

    json!({
        "candidates": [{
            "content": {
                "role": "model",
                "parts": []
            },
            "finishReason": gemini_finish_reason
        }],
        "usageMetadata": {
            "promptTokenCount": prompt_tokens,
            "candidatesTokenCount": completion_tokens,
            "totalTokenCount": prompt_tokens + completion_tokens
        },
        "modelVersion": model
    })
}

/// Parse a Gemini API path into model name and action.
///
/// Gemini API paths look like:
/// - `models/gemini-2.5-pro:generateContent`
/// - `models/gemini-2.5-pro:streamGenerateContent`
///
/// Returns `(model_name, action)` where action is `"generateContent"` or
/// `"streamGenerateContent"`.
pub fn parse_gemini_path(path: &str) -> Option<(String, String)> {
    // Strip leading slash if present
    let path = path.strip_prefix('/').unwrap_or(path);

    // Expected format: "models/{model}:{action}"
    let rest = path.strip_prefix("models/")?;

    // Split on ':' to get model and action
    let (model, action) = rest.split_once(':')?;

    if model.is_empty() || action.is_empty() {
        return None;
    }

    Some((model.to_string(), action.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_system_and_messages_and_forces_model() {
        let body = json!({
            "model": "claude-sonnet-4-5",
            "system": "You are helpful.",
            "max_tokens": 1024,
            "temperature": 0.7,
            "messages": [
                { "role": "user", "content": "Hello" }
            ]
        });
        let out = anthropic_request_to_openai(&body, Some("deepseek-chat"));
        assert_eq!(out["model"], "deepseek-chat"); // forced, not claude
        assert_eq!(out["max_tokens"], 1024);
        assert_eq!(out["temperature"], 0.7);
        let messages = out["messages"].as_array().unwrap();
        assert_eq!(messages[0]["role"], "system");
        assert_eq!(messages[0]["content"], "You are helpful.");
        assert_eq!(messages[1]["role"], "user");
        assert_eq!(messages[1]["content"], "Hello");
    }

    #[test]
    fn converts_system_block_array() {
        let body = json!({
            "system": [{ "type": "text", "text": "A" }, { "type": "text", "text": "B" }],
            "messages": []
        });
        let out = anthropic_request_to_openai(&body, Some("m"));
        assert_eq!(out["messages"][0]["content"], "AB");
    }

    #[test]
    fn converts_content_blocks_to_text() {
        let body = json!({
            "messages": [
                { "role": "user", "content": [
                    { "type": "text", "text": "part1 " },
                    { "type": "text", "text": "part2" }
                ]}
            ]
        });
        let out = anthropic_request_to_openai(&body, Some("m"));
        assert_eq!(out["messages"][0]["content"], "part1 part2");
    }

    #[test]
    fn converts_tools() {
        let body = json!({
            "messages": [],
            "tools": [{
                "name": "get_weather",
                "description": "Get weather",
                "input_schema": { "type": "object", "properties": {} }
            }],
            "tool_choice": { "type": "auto" }
        });
        let out = anthropic_request_to_openai(&body, Some("m"));
        let tools = out["tools"].as_array().unwrap();
        assert_eq!(tools[0]["type"], "function");
        assert_eq!(tools[0]["function"]["name"], "get_weather");
        assert_eq!(out["tool_choice"], "auto");
    }

    #[test]
    fn converts_tool_use_message() {
        let body = json!({
            "messages": [
                { "role": "assistant", "content": [
                    { "type": "tool_use", "id": "t1", "name": "search", "input": { "q": "x" } }
                ]}
            ]
        });
        let out = anthropic_request_to_openai(&body, Some("m"));
        let msg = &out["messages"][0];
        assert_eq!(msg["role"], "assistant");
        let calls = msg["tool_calls"].as_array().unwrap();
        assert_eq!(calls[0]["id"], "t1");
        assert_eq!(calls[0]["function"]["name"], "search");
        // arguments is a JSON string
        assert_eq!(calls[0]["function"]["arguments"], "{\"q\":\"x\"}");
    }

    #[test]
    fn converts_tool_result_to_tool_message() {
        let body = json!({
            "messages": [
                { "role": "user", "content": [
                    { "type": "tool_result", "tool_use_id": "t1", "content": "42" }
                ]}
            ]
        });
        let out = anthropic_request_to_openai(&body, Some("m"));
        let msg = &out["messages"][0];
        assert_eq!(msg["role"], "tool");
        assert_eq!(msg["tool_call_id"], "t1");
        assert_eq!(msg["content"], "42");
    }

    #[test]
    fn converts_openai_response_with_text() {
        let resp = json!({
            "id": "chatcmpl-1",
            "choices": [{
                "message": { "role": "assistant", "content": "Hi there" },
                "finish_reason": "stop"
            }],
            "usage": { "prompt_tokens": 10, "completion_tokens": 5 }
        });
        let out = openai_response_to_anthropic(&resp, Some("claude-sonnet-4-5"));
        assert_eq!(out["type"], "message");
        assert_eq!(out["role"], "assistant");
        assert_eq!(out["model"], "claude-sonnet-4-5");
        assert_eq!(out["content"][0]["type"], "text");
        assert_eq!(out["content"][0]["text"], "Hi there");
        assert_eq!(out["stop_reason"], "end_turn");
        assert_eq!(out["usage"]["input_tokens"], 10);
        assert_eq!(out["usage"]["output_tokens"], 5);
    }

    #[test]
    fn converts_openai_response_with_tool_calls() {
        let resp = json!({
            "choices": [{
                "message": {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{
                        "id": "call_1",
                        "function": { "name": "search", "arguments": "{\"q\":\"rust\"}" }
                    }]
                },
                "finish_reason": "tool_calls"
            }]
        });
        let out = openai_response_to_anthropic(&resp, Some("m"));
        assert_eq!(out["content"][0]["type"], "tool_use");
        assert_eq!(out["content"][0]["name"], "search");
        assert_eq!(out["content"][0]["input"]["q"], "rust");
        assert_eq!(out["stop_reason"], "tool_use");
    }

    #[test]
    fn responses_developer_role_maps_to_chat_system_role() {
        let body = json!({
            "model": "gpt-5.5",
            "input": [{
                "type": "message",
                "role": "developer",
                "content": [{ "type": "input_text", "text": "Follow project rules." }]
            }]
        });

        let out = responses_request_to_chat_completions(&body, Some("qwen3-coder-plus"));
        let messages = out["messages"].as_array().unwrap();

        assert_eq!(out["model"], "qwen3-coder-plus");
        assert_eq!(messages[0]["role"], "system");
        assert_eq!(messages[0]["content"], "Follow project rules.");
    }

    #[test]
    fn codex_tool_aliases_are_request_local_and_preserve_tool_choice() {
        let body = json!({
            "tools":[{"type":"function","name":"clock__sleep"}],
            "input":[
                {"type":"additional_tools","role":"user","tools":[{"type":"function","name":"ignored"}]},
                {"type":"additional_tools","role":"developer","tools":[
                    {"type":"namespace","name":"clock","tools":[{"type":"function","name":"sleep"}]},
                    {"type":"namespace","name":"functions","tools":[{"type":"custom","name":"exec"}]}
                ]},
                {"type":"custom_tool_call","name":"exec","call_id":"c","input":"text(42)"}
            ],
            "tool_choice":{"type":"function","namespace":"clock","name":"sleep"}
        });
        let (chat, names) = translate_responses_request(&body, None);
        assert_eq!(chat["tools"].as_array().unwrap().len(), 3);
        let alias = &chat["tools"][1]["function"]["name"];
        assert_ne!(alias, "clock__sleep");
        assert_eq!(chat["tool_choice"]["function"]["name"], *alias);
        assert_eq!(
            chat["messages"][0]["tool_calls"][0]["function"]["name"],
            "functions__exec"
        );
        let mut call = json!({"type":"function_call","name":alias,"arguments":"{}"});
        ResponseTools::default().restore(&mut call).unwrap();
        assert_eq!(call["name"], *alias);
        names.restore(&mut call).unwrap();
        assert_eq!(call["namespace"], "clock");
        assert_eq!(call["name"], "sleep");
    }

    #[test]
    fn responses_tools_flattened_to_nested_function() {
        let body = json!({
            "model": "gpt-4o",
            "input": [{ "type": "message", "role": "user", "content": "hi" }],
            "tools": [
                {
                    "type": "function",
                    "name": "get_weather",
                    "description": "Get weather",
                    "parameters": { "type": "object", "properties": {} }
                },
                {
                    "type": "function",
                    "name": "search",
                    "description": "Search the web",
                    "parameters": { "type": "object", "properties": { "q": { "type": "string" } } },
                    "strict": false
                }
            ]
        });

        let out = responses_request_to_chat_completions(&body, Some("some-model"));
        let tools = out["tools"].as_array().unwrap();

        // First tool: flattened → nested
        assert_eq!(tools[0]["type"], "function");
        assert_eq!(tools[0]["function"]["name"], "get_weather");
        assert_eq!(tools[0]["function"]["description"], "Get weather");
        assert_eq!(tools[0]["function"]["parameters"]["type"], "object");
        // `name` should NOT be at the top level anymore
        assert!(tools[0].get("name").is_none());

        // Second tool: strict field preserved
        assert_eq!(tools[1]["function"]["name"], "search");
        assert_eq!(tools[1]["function"]["strict"], false);
    }

    #[test]
    fn responses_tools_already_nested_pass_through() {
        let body = json!({
            "input": [],
            "tools": [{
                "type": "function",
                "function": {
                    "name": "already_nested",
                    "parameters": {}
                }
            }]
        });

        let out = responses_request_to_chat_completions(&body, Some("m"));
        let tools = out["tools"].as_array().unwrap();
        assert_eq!(tools[0]["function"]["name"], "already_nested");
    }

    #[test]
    fn responses_non_function_tools_are_filtered_out() {
        let body = json!({
            "input": [],
            "tools": [
                { "type": "web_search_preview" },
                { "type": "code_interpreter", "container": { "type": "auto" } }
            ]
        });

        let out = responses_request_to_chat_completions(&body, Some("m"));
        // Non-function tools should be filtered out, so tools array should be empty or absent
        let tools = out.get("tools").and_then(|t| t.as_array());
        assert!(tools.is_none() || tools.unwrap().is_empty());
    }

    #[test]
    fn responses_mixed_tools_keep_only_functions() {
        let body = json!({
            "input": [],
            "tools": [
                { "type": "web_search_preview" },
                { "type": "function", "name": "get_weather", "parameters": {} },
                { "type": "code_interpreter", "container": { "type": "auto" } },
                { "type": "function", "name": "search", "parameters": {} }
            ]
        });

        let out = responses_request_to_chat_completions(&body, Some("m"));
        let tools = out["tools"].as_array().unwrap();
        // Only function tools should remain
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0]["type"], "function");
        assert_eq!(tools[1]["type"], "function");
    }

    #[test]
    fn responses_tool_choice_string_passthrough() {
        for choice in ["auto", "none", "required"] {
            let body = json!({
                "input": [],
                "tool_choice": choice
            });
            let out = responses_request_to_chat_completions(&body, Some("m"));
            assert_eq!(out["tool_choice"], choice);
        }
    }

    #[test]
    fn responses_tool_choice_object_conversion() {
        let body = json!({
            "input": [],
            "tool_choice": { "type": "function", "name": "get_weather" }
        });
        let out = responses_request_to_chat_completions(&body, Some("m"));
        assert_eq!(out["tool_choice"]["type"], "function");
        assert_eq!(out["tool_choice"]["function"]["name"], "get_weather");
    }

    // ─── Gemini GenerateContent ↔ OpenAI Chat Completions ──────────────────

    #[test]
    fn gemini_request_basic_conversion() {
        let body = json!({
            "contents": [
                { "role": "user", "parts": [{ "text": "Hello" }] }
            ],
            "generationConfig": {
                "maxOutputTokens": 4096,
                "temperature": 0.7,
                "topP": 0.95
            }
        });
        let out = gemini_request_to_openai(&body, Some("gemini-2.5-pro"));
        assert_eq!(out["model"], "gemini-2.5-pro");
        assert_eq!(out["max_tokens"], 4096);
        assert_eq!(out["temperature"], 0.7);
        assert_eq!(out["top_p"], 0.95);
        let messages = out["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0]["role"], "user");
        assert_eq!(messages[0]["content"], "Hello");
    }

    #[test]
    fn gemini_request_with_system_instruction() {
        let body = json!({
            "systemInstruction": {
                "parts": [{ "text": "You are helpful." }]
            },
            "contents": [
                { "role": "user", "parts": [{ "text": "Hi" }] }
            ]
        });
        let out = gemini_request_to_openai(&body, Some("m"));
        let messages = out["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0]["role"], "system");
        assert_eq!(messages[0]["content"], "You are helpful.");
        assert_eq!(messages[1]["role"], "user");
    }

    #[test]
    fn gemini_request_model_role_maps_to_assistant() {
        let body = json!({
            "contents": [
                { "role": "user", "parts": [{ "text": "What is Rust?" }] },
                { "role": "model", "parts": [{ "text": "Rust is a systems language." }] },
                { "role": "user", "parts": [{ "text": "Thanks!" }] }
            ]
        });
        let out = gemini_request_to_openai(&body, Some("m"));
        let messages = out["messages"].as_array().unwrap();
        assert_eq!(messages.len(), 3);
        assert_eq!(messages[0]["role"], "user");
        assert_eq!(messages[1]["role"], "assistant");
        assert_eq!(messages[2]["role"], "user");
    }

    #[test]
    fn gemini_request_model_override() {
        let body = json!({
            "contents": []
        });
        let out = gemini_request_to_openai(&body, Some("forced-model"));
        assert_eq!(out["model"], "forced-model");
    }

    #[test]
    fn openai_response_to_gemini_basic() {
        let resp = json!({
            "id": "chatcmpl-1",
            "model": "gemini-2.5-pro",
            "choices": [{
                "message": { "role": "assistant", "content": "Hi there" },
                "finish_reason": "stop"
            }],
            "usage": { "prompt_tokens": 10, "completion_tokens": 5 }
        });
        let out = openai_response_to_gemini(&resp, Some("gemini-2.5-pro"));
        assert_eq!(out["candidates"][0]["content"]["role"], "model");
        assert_eq!(
            out["candidates"][0]["content"]["parts"][0]["text"],
            "Hi there"
        );
        assert_eq!(out["candidates"][0]["finishReason"], "STOP");
        assert_eq!(out["usageMetadata"]["promptTokenCount"], 10);
        assert_eq!(out["usageMetadata"]["candidatesTokenCount"], 5);
        assert_eq!(out["usageMetadata"]["totalTokenCount"], 15);
        assert_eq!(out["modelVersion"], "gemini-2.5-pro");
    }

    #[test]
    fn openai_response_to_gemini_finish_reason_mapping() {
        let make_resp = |reason: &str| {
            json!({
                "choices": [{
                    "message": { "role": "assistant", "content": "x" },
                    "finish_reason": reason
                }]
            })
        };
        assert_eq!(
            openai_response_to_gemini(&make_resp("stop"), None)["candidates"][0]["finishReason"],
            "STOP"
        );
        assert_eq!(
            openai_response_to_gemini(&make_resp("length"), None)["candidates"][0]["finishReason"],
            "MAX_TOKENS"
        );
        assert_eq!(
            openai_response_to_gemini(&make_resp("tool_calls"), None)["candidates"][0]
                ["finishReason"],
            "STOP"
        );
        assert_eq!(
            openai_response_to_gemini(&make_resp("content_filter"), None)["candidates"][0]
                ["finishReason"],
            "SAFETY"
        );
    }

    #[test]
    fn parse_gemini_path_valid() {
        let (model, action) = parse_gemini_path("models/gemini-2.5-pro:generateContent").unwrap();
        assert_eq!(model, "gemini-2.5-pro");
        assert_eq!(action, "generateContent");

        let (model, action) =
            parse_gemini_path("models/gemini-2.5-flash:streamGenerateContent").unwrap();
        assert_eq!(model, "gemini-2.5-flash");
        assert_eq!(action, "streamGenerateContent");
    }

    #[test]
    fn parse_gemini_path_with_leading_slash() {
        let (model, action) = parse_gemini_path("/models/gemini-2.5-pro:generateContent").unwrap();
        assert_eq!(model, "gemini-2.5-pro");
        assert_eq!(action, "generateContent");
    }

    #[test]
    fn parse_gemini_path_invalid() {
        assert!(parse_gemini_path("invalid").is_none());
        assert!(parse_gemini_path("models/").is_none());
        assert!(parse_gemini_path("models/gemini-pro").is_none());
        assert!(parse_gemini_path("models/:action").is_none());
    }

    #[test]
    fn openai_stream_delta_to_gemini_with_text() {
        let chunk = json!({
            "choices": [{
                "delta": { "content": "Hello" },
                "finish_reason": null
            }]
        });
        let out = openai_stream_delta_to_gemini(&chunk).unwrap();
        assert_eq!(out["candidates"][0]["content"]["role"], "model");
        assert_eq!(out["candidates"][0]["content"]["parts"][0]["text"], "Hello");
    }

    #[test]
    fn openai_stream_delta_to_gemini_empty() {
        let chunk = json!({
            "choices": [{
                "delta": { "content": "" },
                "finish_reason": null
            }]
        });
        assert!(openai_stream_delta_to_gemini(&chunk).is_none());
    }
}
