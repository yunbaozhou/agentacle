//! Streaming (SSE) conversion: OpenAI `chat.completion.chunk` deltas to Anthropic
//! Messages event stream.
//!
//! Anthropic's stream is a structured event sequence:
//!
//! ```text
//! message_start
//! content_block_start (index 0, type text)
//! content_block_delta* (text_delta)
//! content_block_stop
//! message_delta (stop_reason)
//! message_stop
//! ```
//!
//! OpenAI sends `data: {choices:[{delta:{content|tool_calls}}]}` chunks then
//! `data: [DONE]`. We hold a little state machine to bridge the two.

use serde_json::{json, Value};

use crate::protocols::{map_finish_reason, ResponseTools};

/// Stateful translator from OpenAI SSE chunks to Anthropic SSE events.
#[derive(Default)]
pub struct StreamConverter {
    started: bool,
    text_block_open: bool,
    /// Whether we have emitted the initial events for the message.
    model_name: Option<String>,
    finish_reason: Option<String>,
    /// Guard flag: `finish()` has already been called; subsequent calls
    /// are no-ops.  Prevents duplicate `message_stop` / `message_delta`
    /// events when both `push_chunk("[DONE]")` and the post-loop code
    /// invoke `finish()`.
    finish_emitted: bool,
    /// Token usage captured from the final OpenAI streaming chunk
    /// (only present when `stream_options.include_usage = true`).
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub cache_creation_input_tokens: Option<i64>,
    pub cache_read_input_tokens: Option<i64>,
}

impl StreamConverter {
    pub fn new(model_name: Option<String>) -> Self {
        Self {
            model_name,
            ..Default::default()
        }
    }

    /// Feed one OpenAI SSE `data:` payload (already stripped of the `data: `
    /// prefix). Returns the Anthropic SSE event block(s) to forward, if any.
    ///
    /// `[DONE]` is handled by [`finish`].
    pub fn push_chunk(&mut self, payload: &str) -> String {
        let trimmed = payload.trim();
        if trimmed.is_empty() {
            return String::new();
        }
        if trimmed == "[DONE]" {
            return self.finish();
        }
        let chunk: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(_) => return String::new(),
        };

        let mut out = String::new();

        // Emit message_start + initial content_block_start once.
        if !self.started {
            self.started = true;
            out.push_str(&sse(
                "message_start",
                &json!({
                    "type": "message_start",
                    "message": {
                        "id": chunk.get("id").and_then(|v| v.as_str()).unwrap_or("msg_gateway"),
                        "type": "message",
                        "role": "assistant",
                        "model": self.model_name.as_deref().unwrap_or(""),
                        "content": [],
                        "stop_reason": null,
                        "stop_sequence": null,
                        "usage": { "input_tokens": 0, "output_tokens": 0 }
                    }
                }),
            ));
        }

        let choice = chunk
            .get("choices")
            .and_then(|c| c.as_array())
            .and_then(|a| a.first());
        let delta = choice.and_then(|c| c.get("delta"));

        // Text delta.
        if let Some(text) = delta
            .and_then(|d| d.get("content"))
            .and_then(|c| c.as_str())
        {
            if !text.is_empty() {
                if !self.text_block_open {
                    self.text_block_open = true;
                    out.push_str(&sse(
                        "content_block_start",
                        &json!({
                            "type": "content_block_start",
                            "index": 0,
                            "content_block": { "type": "text", "text": "" }
                        }),
                    ));
                }
                out.push_str(&sse(
                    "content_block_delta",
                    &json!({
                        "type": "content_block_delta",
                        "index": 0,
                        "delta": { "type": "text_delta", "text": text }
                    }),
                ));
            }
        }

        // Capture finish_reason for the closing events.
        if let Some(reason) = choice
            .and_then(|c| c.get("finish_reason"))
            .and_then(|f| f.as_str())
        {
            self.finish_reason = Some(reason.to_string());
        }

        // Capture token usage from the final chunk (sent when
        // `stream_options.include_usage = true`). This chunk typically
        // has an empty `choices` array and a top-level `usage` field.
        if let Some(usage) = chunk.get("usage") {
            if let Some(v) = usage.get("prompt_tokens").and_then(|v| v.as_i64()) {
                self.input_tokens = Some(v);
            }
            if let Some(v) = usage.get("completion_tokens").and_then(|v| v.as_i64()) {
                self.output_tokens = Some(v);
            }
            self.cache_creation_input_tokens = cache_creation_tokens_from_usage(usage);
            self.cache_read_input_tokens = cache_read_tokens_from_usage(usage);
        }

        out
    }

    /// Emit the closing Anthropic events. Called on `[DONE]` or stream end.
    /// Idempotent: subsequent calls after the first are no-ops.
    pub fn finish(&mut self) -> String {
        if self.finish_emitted {
            return String::new();
        }
        self.finish_emitted = true;

        let mut out = String::new();

        // If nothing was ever emitted, still produce a minimal valid message.
        if !self.started {
            self.started = true;
            out.push_str(&sse(
                "message_start",
                &json!({
                    "type": "message_start",
                    "message": {
                        "id": "msg_gateway",
                        "type": "message",
                        "role": "assistant",
                        "model": self.model_name.as_deref().unwrap_or(""),
                        "content": [],
                        "stop_reason": null,
                        "stop_sequence": null,
                        "usage": { "input_tokens": 0, "output_tokens": 0 }
                    }
                }),
            ));
        }

        if self.text_block_open {
            self.text_block_open = false;
            out.push_str(&sse(
                "content_block_stop",
                &json!({ "type": "content_block_stop", "index": 0 }),
            ));
        }

        let stop_reason = map_finish_reason(self.finish_reason.as_deref());
        let out_tokens = self.output_tokens.unwrap_or(0);
        out.push_str(&sse(
            "message_delta",
            &json!({
                "type": "message_delta",
                "delta": { "stop_reason": stop_reason, "stop_sequence": null },
                "usage": { "output_tokens": out_tokens }
            }),
        ));
        out.push_str(&sse("message_stop", &json!({ "type": "message_stop" })));
        out
    }
}

// Responses API Stream Converter

/// Accumulator for tool call arguments during streaming.
#[derive(Default)]
struct ToolCallAccumulator {
    id: String,
    name: String,
    arguments: String,
    output_index: Option<usize>,
}

/// Stateful translator from OpenAI Chat Completions SSE chunks to OpenAI
/// Responses API SSE events. Used when the upstream provider doesn't support
/// the Responses API natively.
#[derive(Default)]
pub struct ResponsesStreamConverter {
    started: bool,
    response_id: String,
    model_name: Option<String>,
    // Text output state
    current_text: String,
    text_item_open: bool,
    text_item_index: usize,
    output_items: Vec<Value>,
    // Tool call state
    tools: ResponseTools,
    tool_calls: std::collections::BTreeMap<u64, ToolCallAccumulator>,
    tool_item_index: usize,
    // Completion
    finish_reason: Option<String>,
    /// Guard flag: `finish()` has already been called; subsequent calls
    /// are no-ops.  Prevents duplicate `response.completed` events when
    /// both `push_chunk("[DONE]")` and the post-loop code invoke `finish()`.
    finish_emitted: bool,
    /// Token usage from the final chunk
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub cache_creation_input_tokens: Option<i64>,
    pub cache_read_input_tokens: Option<i64>,
}

impl ResponsesStreamConverter {
    pub(crate) fn with_tools(mut self, tools: ResponseTools) -> Self {
        self.tools = tools;
        self
    }

    pub fn new(model_name: Option<String>) -> Self {
        Self {
            model_name,
            response_id: format!(
                "resp_{:x}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0)
            ),
            ..Default::default()
        }
    }

    /// Feed one OpenAI SSE `data:` payload. Returns Responses API SSE events.
    pub fn push_chunk(&mut self, payload: &str) -> String {
        let trimmed = payload.trim();
        if trimmed.is_empty() {
            return String::new();
        }
        if trimmed == "[DONE]" {
            return self.finish();
        }
        let chunk: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(_) => return String::new(),
        };

        let mut out = String::new();

        // Emit response.created + response.in_progress once
        if !self.started {
            self.started = true;
            out.push_str(&responses_sse(
                "response.created",
                &json!({
                    "type": "response.created",
                    "response": self.response_snapshot("in_progress")
                }),
            ));
            out.push_str(&responses_sse(
                "response.in_progress",
                &json!({
                    "type": "response.in_progress",
                    "response": self.response_snapshot("in_progress")
                }),
            ));
        }

        let choice = chunk
            .get("choices")
            .and_then(|c| c.as_array())
            .and_then(|a| a.first());
        let delta = choice.and_then(|c| c.get("delta"));

        // Text delta
        if let Some(text) = delta
            .and_then(|d| d.get("content"))
            .and_then(|c| c.as_str())
        {
            if !text.is_empty() {
                self.current_text.push_str(text);
                if !self.text_item_open {
                    self.text_item_open = true;
                    self.text_item_index = self.tool_item_index;
                    // Emit output_item.added (message)
                    out.push_str(&responses_sse(
                        "response.output_item.added",
                        &json!({
                            "type": "response.output_item.added",
                            "output_index": self.text_item_index,
                            "item": {
                                "type": "message",
                                "id": format!("msg_{}", self.text_item_index),
                                "role": "assistant",
                                "content": [],
                                "status": "in_progress"
                            }
                        }),
                    ));
                    // Emit content_part.added
                    out.push_str(&responses_sse(
                        "response.content_part.added",
                        &json!({
                            "type": "response.content_part.added",
                            "output_index": self.text_item_index,
                            "content_index": 0,
                            "part": {
                                "type": "output_text",
                                "text": ""
                            }
                        }),
                    ));
                }
                // Emit output_text.delta
                out.push_str(&responses_sse(
                    "response.output_text.delta",
                    &json!({
                        "type": "response.output_text.delta",
                        "output_index": self.text_item_index,
                        "content_index": 0,
                        "delta": text
                    }),
                ));
            }
        }

        // Tool call deltas
        if let Some(tool_calls) = delta
            .and_then(|d| d.get("tool_calls"))
            .and_then(|t| t.as_array())
        {
            for tc in tool_calls {
                let idx = tc.get("index").and_then(Value::as_u64).unwrap_or(0);

                if self.text_item_open {
                    out.push_str(&self.close_text_item());
                    self.tool_item_index += 1;
                }
                let acc = self.tool_calls.entry(idx).or_default();
                if let Some(id) = tc["id"].as_str() {
                    acc.id = id.to_owned();
                }
                if let Some(name) = tc["function"]["name"]
                    .as_str()
                    .filter(|name| !name.is_empty())
                {
                    acc.name = name.to_owned();
                }
                let args_delta = tc["function"]["arguments"].as_str();
                if acc.output_index.is_none() && !acc.id.is_empty() && !acc.name.is_empty() {
                    let output_idx = self.tool_item_index;
                    self.tool_item_index += 1;
                    acc.output_index = Some(output_idx);
                    let mut item = json!({
                        "type":"function_call","id":format!("fc_{output_idx}"),
                        "call_id":acc.id,"name":acc.name,"arguments":"","status":"in_progress"
                    });
                    self.tools
                        .restore(&mut item)
                        .expect("empty in-progress input");
                    out.push_str(&responses_sse(
                        "response.output_item.added",
                        &json!({
                            "type": "response.output_item.added",
                            "output_index": output_idx,
                            "item": item
                        }),
                    ));
                }

                // Arguments delta
                if let Some(args_delta) = args_delta {
                    acc.arguments.push_str(args_delta);
                    // Custom input is a JSON string inside the arguments object.
                    // Do not forward escaped or partial code as a function delta.
                    if self.tools.custom(&acc.name) {
                        continue;
                    }
                    let Some(output_idx) = acc.output_index else {
                        continue;
                    };
                    // Emit function_call_arguments.delta
                    out.push_str(&responses_sse(
                        "response.function_call_arguments.delta",
                        &json!({
                            "type": "response.function_call_arguments.delta",
                            "output_index": output_idx,
                            "delta": args_delta
                        }),
                    ));
                }
            }
        }

        // Capture finish_reason
        if let Some(reason) = choice
            .and_then(|c| c.get("finish_reason"))
            .and_then(|f| f.as_str())
        {
            self.finish_reason = Some(reason.to_string());
        }

        // Capture token usage
        if let Some(usage) = chunk.get("usage") {
            if let Some(v) = usage.get("prompt_tokens").and_then(|v| v.as_i64()) {
                self.input_tokens = Some(v);
            }
            if let Some(v) = usage.get("completion_tokens").and_then(|v| v.as_i64()) {
                self.output_tokens = Some(v);
            }
            self.cache_creation_input_tokens = cache_creation_tokens_from_usage(usage);
            self.cache_read_input_tokens = cache_read_tokens_from_usage(usage);
        }

        out
    }

    /// Whether the converter captured a `finish_reason` from the upstream
    /// stream. Some providers omit the `[DONE]` marker but still send a
    /// proper `finish_reason` in the last chunk. This lets the caller
    /// treat such streams as normally completed rather than failed.
    pub fn finished(&self) -> bool {
        self.finish_reason.is_some()
    }

    /// Emit closing events. Called on [DONE] or stream end.
    /// Idempotent: subsequent calls after the first are no-ops.
    pub fn finish(&mut self) -> String {
        if self.finish_emitted {
            return String::new();
        }
        self.finish_emitted = true;

        let mut out = String::new();

        if !self.started {
            self.started = true;
            out.push_str(&responses_sse(
                "response.created",
                &json!({
                    "type": "response.created",
                    "response": self.response_snapshot("in_progress")
                }),
            ));
        }

        // Close text item if open
        if self.text_item_open {
            out.push_str(&self.close_text_item());
        }

        // Close tool call items
        for acc in self.tool_calls.values() {
            let Some(output_idx) = acc.output_index else {
                continue;
            };
            let mut item = json!({
                "type": "function_call",
                "id": format!("fc_{}", output_idx),
                "call_id": acc.id,
                "name": acc.name,
                "arguments": acc.arguments,
                "status": "completed"
            });
            if let Err(message) = self.tools.restore(&mut item) {
                return responses_sse(
                    "response.failed",
                    &json!({
                        "type":"response.failed","response":{"id":self.response_id,"status":"failed",
                        "error":{"type":"server_error","message":message}}
                    }),
                );
            }
            if item["type"] == "custom_tool_call" {
                out.push_str(&responses_sse(
                    "response.custom_tool_call_input.delta",
                    &json!({
                        "type":"response.custom_tool_call_input.delta","output_index":output_idx,
                        "item_id":item["id"],"delta":item["input"]
                    }),
                ));
                out.push_str(&responses_sse(
                    "response.custom_tool_call_input.done",
                    &json!({
                        "type":"response.custom_tool_call_input.done","output_index":output_idx,
                        "item_id":item["id"],"input":item["input"]
                    }),
                ));
            } else {
                out.push_str(&responses_sse(
                    "response.function_call_arguments.done",
                    &json!({
                        "type": "response.function_call_arguments.done",
                        "output_index": output_idx,
                        "arguments": acc.arguments
                    }),
                ));
            }
            out.push_str(&responses_sse(
                "response.output_item.done",
                &json!({
                    "type": "response.output_item.done",
                    "output_index": output_idx,
                    "item": item
                }),
            ));
            self.output_items.push(item);
        }

        // Emit response.completed
        let status = if self.finish_reason.as_deref() == Some("tool_calls") {
            "completed"
        } else {
            "completed"
        };
        out.push_str(&responses_sse(
            "response.completed",
            &json!({
                "type": "response.completed",
                "response": self.response_snapshot(status)
            }),
        ));

        out
    }

    fn close_text_item(&mut self) -> String {
        if !self.text_item_open {
            return String::new();
        }
        self.text_item_open = false;
        self.output_items.push(json!({
            "type": "message",
            "id": format!("msg_{}", self.text_item_index),
            "role": "assistant",
            "content": [{
                "type": "output_text",
                "text": self.current_text.clone()
            }],
            "status": "completed"
        }));

        let mut out = String::new();
        let idx = self.text_item_index;

        // output_text.done
        out.push_str(&responses_sse(
            "response.output_text.done",
            &json!({
                "type": "response.output_text.done",
                "output_index": idx,
                "content_index": 0,
                "text": self.current_text
            }),
        ));

        // content_part.done
        out.push_str(&responses_sse(
            "response.content_part.done",
            &json!({
                "type": "response.content_part.done",
                "output_index": idx,
                "content_index": 0,
                "part": {
                    "type": "output_text",
                    "text": self.current_text
                }
            }),
        ));

        // output_item.done
        out.push_str(&responses_sse(
            "response.output_item.done",
            &json!({
                "type": "response.output_item.done",
                "output_index": idx,
                "item": {
                    "type": "message",
                    "id": format!("msg_{}", idx),
                    "role": "assistant",
                    "content": [{
                        "type": "output_text",
                        "text": self.current_text
                    }],
                    "status": "completed"
                }
            }),
        ));

        out
    }

    fn response_snapshot(&self, status: &str) -> Value {
        let model = self.model_name.as_deref().unwrap_or("unknown");
        let input_tokens = self.input_tokens.unwrap_or(0);
        let output_tokens = self.output_tokens.unwrap_or(0);

        json!({
            "id": self.response_id,
            "object": "response",
            "created_at": chrono::Utc::now().timestamp(),
            "status": status,
            "model": model,
            "output": self.output_items.clone(),
            "usage": {
                "input_tokens": input_tokens,
                "output_tokens": output_tokens,
                "total_tokens": input_tokens + output_tokens
            }
        })
    }

    /// Extract token usage for the deferred logging phase.
    pub fn into_usage(self) -> crate::TokenUsage {
        crate::TokenUsage {
            input_tokens: self.input_tokens,
            output_tokens: self.output_tokens,
            cache_creation_input_tokens: self.cache_creation_input_tokens,
            cache_read_input_tokens: self.cache_read_input_tokens,
            ..Default::default()
        }
    }
}

/// Format a Responses API SSE event: `event: <type>\ndata: <json>\n\n`
fn responses_sse(event_type: &str, data: &Value) -> String {
    format!("event: {event_type}\ndata: {data}\n\n")
}

/// Format an Anthropic SSE event block: `event: <name>\ndata: <json>\n\n`.
fn sse(event: &str, data: &Value) -> String {
    format!("event: {event}\ndata: {data}\n\n")
}

/// Format a Gemini streaming SSE event.
///
/// Gemini uses a simpler SSE format than Anthropic/OpenAI: just `data: <json>\n\n`
/// without the `event:` field.
fn gemini_sse(data: &Value) -> String {
    format!("data: {data}\n\n")
}

/// Stateful translator from OpenAI Chat Completions SSE chunks to Gemini
/// GenerateContent SSE events. Used when the gateway proxies a Gemini CLI
/// request to an OpenAI-compatible provider.
#[derive(Default)]
pub struct GeminiStreamConverter {
    model_name: Option<String>,
    /// Accumulated text from streaming chunks
    accumulated_text: String,
    /// Whether we've seen any text delta
    has_text: bool,
    /// Finish reason from the last chunk
    finish_reason: Option<String>,
    /// Guard flag: `finish()` has already been called
    finish_emitted: bool,
    /// Token usage from the final chunk
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub cache_creation_input_tokens: Option<i64>,
    pub cache_read_input_tokens: Option<i64>,
}

impl GeminiStreamConverter {
    pub fn new(model_name: Option<String>) -> Self {
        Self {
            model_name,
            ..Default::default()
        }
    }

    /// Feed one OpenAI SSE `data:` payload. Returns Gemini SSE events to forward.
    ///
    /// `[DONE]` is handled by [`finish`].
    pub fn push_chunk(&mut self, payload: &str) -> String {
        let trimmed = payload.trim();
        if trimmed.is_empty() {
            return String::new();
        }
        if trimmed == "[DONE]" {
            return self.finish();
        }
        let chunk: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(_) => return String::new(),
        };

        let mut out = String::new();

        let choice = chunk
            .get("choices")
            .and_then(|c| c.as_array())
            .and_then(|a| a.first());
        let delta = choice.and_then(|c| c.get("delta"));

        // Text delta to Gemini streaming event
        if let Some(text) = delta
            .and_then(|d| d.get("content"))
            .and_then(|c| c.as_str())
        {
            if !text.is_empty() {
                self.has_text = true;
                self.accumulated_text.push_str(text);
                // Emit streaming chunk
                out.push_str(&gemini_sse(&json!({
                    "candidates": [{
                        "content": {
                            "role": "model",
                            "parts": [{ "text": text }]
                        }
                    }]
                })));
            }
        }

        // Capture finish_reason
        if let Some(reason) = choice
            .and_then(|c| c.get("finish_reason"))
            .and_then(|f| f.as_str())
        {
            self.finish_reason = Some(reason.to_string());
        }

        // Capture token usage from the final chunk
        if let Some(usage) = chunk.get("usage") {
            if let Some(v) = usage.get("prompt_tokens").and_then(|v| v.as_i64()) {
                self.input_tokens = Some(v);
            }
            if let Some(v) = usage.get("completion_tokens").and_then(|v| v.as_i64()) {
                self.output_tokens = Some(v);
            }
            self.cache_creation_input_tokens = cache_creation_tokens_from_usage(usage);
            self.cache_read_input_tokens = cache_read_tokens_from_usage(usage);
        }

        out
    }

    /// Whether the converter captured a `finish_reason` from the upstream stream.
    pub fn finished(&self) -> bool {
        self.finish_reason.is_some()
    }

    /// Emit the final Gemini event with finish reason and usage.
    /// Called on `[DONE]` or stream end. Idempotent.
    pub fn finish(&mut self) -> String {
        if self.finish_emitted {
            return String::new();
        }
        self.finish_emitted = true;

        let gemini_finish_reason = match self.finish_reason.as_deref() {
            Some("stop") => "STOP",
            Some("length") => "MAX_TOKENS",
            Some("tool_calls") => "STOP",
            Some("content_filter") => "SAFETY",
            _ => "STOP",
        };

        let model = self.model_name.as_deref().unwrap_or("unknown");
        let input_tokens = self.input_tokens.unwrap_or(0);
        let output_tokens = self.output_tokens.unwrap_or(0);

        gemini_sse(&json!({
            "candidates": [{
                "content": {
                    "role": "model",
                    "parts": []
                },
                "finishReason": gemini_finish_reason
            }],
            "usageMetadata": {
                "promptTokenCount": input_tokens,
                "candidatesTokenCount": output_tokens,
                "totalTokenCount": input_tokens + output_tokens
            },
            "modelVersion": model
        }))
    }

    /// Extract token usage for the deferred logging phase.
    pub fn into_usage(self) -> crate::TokenUsage {
        crate::TokenUsage {
            input_tokens: self.input_tokens,
            output_tokens: self.output_tokens,
            cache_creation_input_tokens: self.cache_creation_input_tokens,
            cache_read_input_tokens: self.cache_read_input_tokens,
            ..Default::default()
        }
    }
}

use super::{cache_creation_tokens_from_usage, cache_read_tokens_from_usage};

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(content: &str) -> String {
        json!({
            "id": "chatcmpl-x",
            "choices": [{ "delta": { "content": content }, "finish_reason": null }]
        })
        .to_string()
    }

    #[test]
    fn emits_message_start_then_text_delta() {
        let mut conv = StreamConverter::new(Some("claude-sonnet-4-5".to_string()));
        let out = conv.push_chunk(&chunk("Hello"));
        assert!(out.contains("event: message_start"));
        assert!(out.contains("\"model\":\"claude-sonnet-4-5\""));
        assert!(out.contains("event: content_block_start"));
        assert!(out.contains("event: content_block_delta"));
        assert!(out.contains("\"text\":\"Hello\""));
    }

    #[test]
    fn second_delta_does_not_repeat_block_start() {
        let mut conv = StreamConverter::new(Some("m".to_string()));
        conv.push_chunk(&chunk("A"));
        let out = conv.push_chunk(&chunk("B"));
        assert!(!out.contains("message_start"));
        assert!(!out.contains("content_block_start"));
        assert!(out.contains("\"text\":\"B\""));
    }

    #[test]
    fn done_emits_closing_events() {
        let mut conv = StreamConverter::new(Some("m".to_string()));
        conv.push_chunk(&chunk("Hi"));
        let out = conv.push_chunk("[DONE]");
        assert!(out.contains("event: content_block_stop"));
        assert!(out.contains("event: message_delta"));
        assert!(out.contains("event: message_stop"));
    }

    #[test]
    fn maps_finish_reason_into_message_delta() {
        let mut conv = StreamConverter::new(Some("m".to_string()));
        let payload = json!({
            "choices": [{ "delta": { "content": "x" }, "finish_reason": "length" }]
        })
        .to_string();
        conv.push_chunk(&payload);
        let out = conv.finish();
        assert!(out.contains("\"stop_reason\":\"max_tokens\""));
    }

    #[test]
    fn empty_stream_still_valid() {
        let mut conv = StreamConverter::new(Some("m".to_string()));
        let out = conv.finish();
        assert!(out.contains("event: message_start"));
        assert!(out.contains("event: message_stop"));
    }

    #[test]
    fn malformed_custom_arguments_never_emit_a_completed_call() {
        let (_, tools) = crate::protocols::translate_responses_request(
            &json!({"tools":[{"type":"custom","name":"exec"}]}),
            None,
        );
        let mut conv = ResponsesStreamConverter::new(None).with_tools(tools);
        conv.push_chunk(&chunk("checking"));
        let added = conv.push_chunk(
            &json!({"choices":[{"delta":{"tool_calls":[
                {"index":0,"id":"call_1","function":{"name":"exec","arguments":"{broken"}}
            ]}}]})
            .to_string(),
        );
        assert!(added.contains("\"output_index\":1"));
        assert!(added.contains("\"type\":\"custom_tool_call\""));
        assert!(!added.contains("broken"));
        let finished = conv.finish();
        assert!(finished.contains("response.failed"));
        assert!(!finished.contains("response.output_item.done"));
        assert!(!finished.contains("response.completed"));
        assert!(!finished.contains("broken"));
    }

    #[test]
    fn completed_response_contains_output_items() {
        let mut conv = ResponsesStreamConverter::new(Some("m".to_string()));
        conv.push_chunk(&chunk("Hello"));
        let out = conv.finish();
        assert!(out.contains("\"output\":[{"));
        assert!(out.contains("\"type\":\"message\""));
        assert!(out.contains("\"text\":\"Hello\""));
    }

    #[test]
    fn captures_deepseek_prompt_cache_usage_from_usage_chunk() {
        let mut conv = StreamConverter::new(Some("m".to_string()));
        let payload = json!({
            "choices": [],
            "usage": {
                "prompt_tokens": 100,
                "completion_tokens": 20,
                "prompt_cache_hit_tokens": 70,
                "prompt_cache_miss_tokens": 30
            }
        })
        .to_string();

        conv.push_chunk(&payload);

        assert_eq!(conv.input_tokens, Some(100));
        assert_eq!(conv.output_tokens, Some(20));
        assert_eq!(conv.cache_read_input_tokens, Some(70));
        assert_eq!(conv.cache_creation_input_tokens, None);
    }

    #[test]
    fn streaming_cache_miss_is_not_a_write() {
        let mut conv = StreamConverter::new(Some("m".to_string()));
        let payload = json!({
            "choices": [],
            "usage": {
                "prompt_tokens": 100,
                "completion_tokens": 20,
                "prompt_tokens_details": {
                    "cached_tokens": 64
                }
            }
        })
        .to_string();

        conv.push_chunk(&payload);

        assert_eq!(conv.input_tokens, Some(100));
        assert_eq!(conv.output_tokens, Some(20));
        assert_eq!(conv.cache_read_input_tokens, Some(64));
        assert_eq!(conv.cache_creation_input_tokens, None);
    }

    // GeminiStreamConverter tests

    #[test]
    fn gemini_converter_emits_text_delta() {
        let mut conv = GeminiStreamConverter::new(Some("gemini-2.5-pro".to_string()));
        let out = conv.push_chunk(&chunk("Hello"));
        assert!(out.contains("data:"));
        assert!(out.contains("\"text\":\"Hello\""));
        assert!(out.contains("\"role\":\"model\""));
    }

    #[test]
    fn gemini_converter_done_emits_finish() {
        let mut conv = GeminiStreamConverter::new(Some("gemini-2.5-pro".to_string()));
        conv.push_chunk(&chunk("Hi"));
        let out = conv.push_chunk("[DONE]");
        assert!(out.contains("\"finishReason\":\"STOP\""));
        assert!(out.contains("\"usageMetadata\""));
        assert!(out.contains("\"modelVersion\":\"gemini-2.5-pro\""));
    }

    #[test]
    fn gemini_converter_finish_reason_mapping() {
        let mut conv = GeminiStreamConverter::new(None);
        let payload = json!({
            "choices": [{ "delta": { "content": "x" }, "finish_reason": "length" }]
        })
        .to_string();
        conv.push_chunk(&payload);
        let out = conv.finish();
        assert!(out.contains("\"finishReason\":\"MAX_TOKENS\""));
    }

    #[test]
    fn gemini_converter_captures_usage() {
        let mut conv = GeminiStreamConverter::new(None);
        let payload = json!({
            "choices": [],
            "usage": {
                "prompt_tokens": 50,
                "completion_tokens": 25
            }
        })
        .to_string();
        conv.push_chunk(&payload);
        assert_eq!(conv.input_tokens, Some(50));
        assert_eq!(conv.output_tokens, Some(25));
    }

    #[test]
    fn gemini_converter_empty_stream() {
        let mut conv = GeminiStreamConverter::new(Some("m".to_string()));
        let out = conv.finish();
        assert!(out.contains("\"finishReason\":\"STOP\""));
        assert!(out.contains("\"parts\":[]"));
    }
}
