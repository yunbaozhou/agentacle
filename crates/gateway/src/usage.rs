//! Token usage: extracting what providers report, and estimating what they
//! do not (input breakdown, locally observable prompt-cache reuse).

use super::*;

#[derive(Debug, Clone)]
pub(crate) struct LocalCacheEstimate {
    pub(crate) eligible_tokens: i64,
    pub(crate) reused_tokens: i64,
    pub(crate) new_tokens: i64,
    pub(crate) hit_count: i64,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct InputBreakdownEstimate {
    pub(crate) message_tokens: i64,
    pub(crate) tool_definition_tokens: i64,
    pub(crate) tool_result_tokens: i64,
    pub(crate) other_tokens: i64,
}

#[derive(Debug, Clone)]
pub(crate) struct LocalCacheSegment {
    pub(crate) hash: u64,
    pub(crate) tokens: i64,
}

#[derive(Debug, Clone)]
pub(crate) struct LocalCacheSnapshot {
    pub(crate) segments: Vec<LocalCacheSegment>,
}

#[derive(Debug, Clone)]
pub(crate) struct PendingLocalCacheEstimate {
    pub(crate) estimate: LocalCacheEstimate,
    pub(crate) scope_name: String,
    pub(crate) snapshot: LocalCacheSnapshot,
}

#[derive(Debug, Default)]
pub(crate) struct LocalCacheEstimator {
    pub(crate) by_scope: HashMap<String, VecDeque<LocalCacheSnapshot>>,
}

/// Lightweight SSE observer for Anthropic streaming responses.
/// Scans byte chunks for `event:` / `data:` line pairs and extracts
/// token usage from `message_start` and `message_delta` events.
/// Does NOT modify the byte stream — purely observational.
pub(crate) struct AnthropicSseObserver {
    pub(crate) buffer: String,
    pub(crate) current_event: Option<String>,
    pub(crate) usage: TokenUsage,
    pub(crate) tx: Option<tokio::sync::oneshot::Sender<TokenUsage>>,
}

impl AnthropicSseObserver {
    pub(crate) fn new(tx: tokio::sync::oneshot::Sender<TokenUsage>) -> Self {
        Self {
            buffer: String::new(),
            current_event: None,
            usage: TokenUsage {
                usage_source: Some("anthropic".into()),
                ..Default::default()
            },
            tx: Some(tx),
        }
    }

    pub(crate) fn feed(&mut self, bytes: &[u8]) {
        self.buffer.push_str(&String::from_utf8_lossy(bytes));
        // Process complete lines.
        while let Some(idx) = self.buffer.find('\n') {
            let line = self.buffer[..idx].trim_end_matches('\r').to_string();
            self.buffer.drain(..=idx);

            if let Some(event_name) = line.strip_prefix("event:") {
                self.current_event = Some(event_name.trim().to_string());
            } else if let Some(data) = line.strip_prefix("data:") {
                let data = data.trim();
                if let Some(ref event) = self.current_event {
                    match event.as_str() {
                        "message_start" => self.extract_start_usage(data),
                        "message_delta" => self.extract_delta_usage(data),
                        _ => {}
                    }
                }
            } else if line.is_empty() {
                // Empty line = end of SSE event block; reset.
                self.current_event = None;
            }
        }
    }

    /// Extract `usage.input_tokens`, `cache_creation_input_tokens`,
    /// `cache_read_input_tokens` from the `message_start` event data.
    pub(crate) fn extract_start_usage(&mut self, data: &str) {
        if let Ok(v) = serde_json::from_str::<Value>(data) {
            if let Some(u) = v.get("message").and_then(|m| m.get("usage")) {
                self.usage.input_tokens = u.get("input_tokens").and_then(|v| v.as_i64());
                self.usage.cache_creation_input_tokens = u
                    .get("cache_creation_input_tokens")
                    .and_then(|v| v.as_i64());
                self.usage.cache_read_input_tokens =
                    u.get("cache_read_input_tokens").and_then(|v| v.as_i64());
            }
        }
    }

    /// Extract `usage.output_tokens` from the `message_delta` event data.
    /// This is the last usage-bearing event, so it also signals completion.
    pub(crate) fn extract_delta_usage(&mut self, data: &str) {
        if let Ok(v) = serde_json::from_str::<Value>(data) {
            if let Some(u) = v.get("usage") {
                self.usage.output_tokens = u.get("output_tokens").and_then(|v| v.as_i64());
            }
        }
        // message_delta is the last usage event — flush.
        self.flush();
    }

    pub(crate) fn flush(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(self.usage.clone());
        }
    }
}

impl Drop for AnthropicSseObserver {
    fn drop(&mut self) {
        // If the stream ended without a message_delta (e.g. connection drop),
        // still send whatever usage we captured.
        self.flush();
    }
}

/// Extract token usage from an Anthropic Messages API response JSON.
pub(crate) fn extract_anthropic_usage(body: &Value) -> Option<TokenUsage> {
    let usage = body.get("usage")?;
    let input = usage.get("input_tokens").and_then(|v| v.as_i64());
    let output = usage.get("output_tokens").and_then(|v| v.as_i64());
    if input.is_none() && output.is_none() {
        return None;
    }
    Some(TokenUsage {
        input_tokens: input,
        output_tokens: output,
        usage_source: Some("anthropic".into()),
        cache_creation_input_tokens: usage
            .get("cache_creation_input_tokens")
            .and_then(|v| v.as_i64()),
        cache_read_input_tokens: usage
            .get("cache_read_input_tokens")
            .and_then(|v| v.as_i64()),
        cache_creation_count: None,
        cache_hit_count: None,
        cache_source: None,
        ..Default::default()
    })
}

pub(crate) fn extract_openai_usage(body: &Value) -> Option<TokenUsage> {
    let usage = body.get("usage")?;
    let input = usage.get("prompt_tokens").and_then(|v| v.as_i64());
    let output = usage.get("completion_tokens").and_then(|v| v.as_i64());
    if input.is_none() && output.is_none() {
        return None;
    }
    Some(TokenUsage {
        input_tokens: input,
        output_tokens: output,
        cache_creation_input_tokens: cache_creation_tokens_from_usage(usage),
        cache_read_input_tokens: cache_read_tokens_from_usage(usage),
        cache_creation_count: None,
        cache_hit_count: None,
        cache_source: None,
        ..Default::default()
    })
}

pub(crate) fn normalize_provider_usage(mut usage: TokenUsage) -> TokenUsage {
    // OpenAI reports a prompt total. Anthropic already splits the three input categories.
    let read = usage.cache_read_input_tokens.unwrap_or_default();
    let write = usage.cache_creation_input_tokens.unwrap_or_default();
    let mut input = usage.input_tokens.unwrap_or_default();
    if usage.usage_source.as_deref() != Some("anthropic") {
        if read.saturating_add(write) > input {
            return TokenUsage::default();
        }
        input = input.saturating_sub(read).saturating_sub(write);
    }
    if read < 0 || write < 0 || input < 0 || usage.output_tokens.is_some_and(|n| n < 0) {
        return TokenUsage::default();
    }
    if usage.input_tokens.is_some() {
        usage.input_tokens = Some(input);
    }
    usage.usage_source = Some(
        if usage.input_tokens.is_some() && usage.output_tokens.is_some() {
            "reported"
        } else {
            "missing"
        }
        .into(),
    );
    let provider_cache_seen =
        usage.cache_creation_input_tokens.is_some() || usage.cache_read_input_tokens.is_some();
    if !provider_cache_seen {
        return usage;
    }

    usage.cache_creation_count = usage.cache_creation_count.or_else(|| {
        Some(if usage.cache_creation_input_tokens.unwrap_or(0) > 0 {
            1
        } else {
            0
        })
    });
    usage.cache_hit_count = usage.cache_hit_count.or_else(|| {
        Some(if usage.cache_read_input_tokens.unwrap_or(0) > 0 {
            1
        } else {
            0
        })
    });
    usage.cache_source = usage.cache_source.or_else(|| Some("provider".into()));
    usage
}

pub(crate) fn attach_local_cache_to_optional_usage(
    usage: Option<TokenUsage>,
    estimate: LocalCacheEstimate,
) -> Option<TokenUsage> {
    Some(attach_local_cache_estimate(
        usage.unwrap_or_default(),
        estimate,
    ))
}

pub(crate) fn attach_local_cache_estimate(
    mut usage: TokenUsage,
    estimate: LocalCacheEstimate,
) -> TokenUsage {
    usage.local_cache_eligible_tokens = Some(estimate.eligible_tokens);
    usage.local_cache_reused_tokens = Some(estimate.reused_tokens);
    usage.local_cache_new_tokens = Some(estimate.new_tokens);
    usage.local_cache_hit_count = Some(estimate.hit_count);
    usage.local_cache_source = Some("context-reuse:v1".into());
    usage
}

pub(crate) fn token_usage_with_input_breakdown(estimate: InputBreakdownEstimate) -> TokenUsage {
    attach_input_breakdown_estimate(TokenUsage::default(), estimate)
}

pub(crate) fn attach_input_breakdown_estimate(
    mut usage: TokenUsage,
    estimate: InputBreakdownEstimate,
) -> TokenUsage {
    let estimated_input_tokens = estimate.message_tokens
        + estimate.tool_definition_tokens
        + estimate.tool_result_tokens
        + estimate.other_tokens;
    if usage.input_tokens.is_none() && usage.output_tokens.is_none() && estimated_input_tokens > 0 {
        usage.usage_source = Some("estimated".into());
    }
    usage.message_input_tokens = Some(estimate.message_tokens);
    usage.tool_definition_input_tokens = Some(estimate.tool_definition_tokens);
    usage.tool_result_input_tokens = Some(estimate.tool_result_tokens);
    usage.other_input_tokens = Some(estimate.other_tokens);
    usage.input_breakdown_source = Some("request-structure:v1".into());
    usage
}

pub(crate) fn estimate_local_cache(
    state: &GatewayState,
    scope_name: &str,
    body: &Value,
) -> PendingLocalCacheEstimate {
    let snapshot = LocalCacheSnapshot {
        segments: cacheable_prefix_segments(body),
    };
    let estimate = state
        .local_cache
        .lock()
        .map(|estimator| estimator.estimate(scope_name, &snapshot))
        .unwrap_or_else(|_| LocalCacheEstimator::estimate_from_history(None, &snapshot));
    PendingLocalCacheEstimate {
        estimate,
        scope_name: scope_name.to_string(),
        snapshot,
    }
}

pub(crate) fn record_local_cache_snapshot(
    state: &GatewayState,
    pending: &PendingLocalCacheEstimate,
) {
    if let Ok(mut estimator) = state.local_cache.lock() {
        estimator.record(&pending.scope_name, pending.snapshot.clone());
    }
}

impl LocalCacheEstimator {
    pub(crate) const MAX_SCOPES: usize = 128;
    pub(crate) const MAX_HISTORY_PER_SCOPE: usize = 32;

    pub(crate) fn estimate(
        &self,
        scope_name: &str,
        current: &LocalCacheSnapshot,
    ) -> LocalCacheEstimate {
        Self::estimate_from_history(self.by_scope.get(scope_name), current)
    }

    pub(crate) fn estimate_from_history(
        history: Option<&VecDeque<LocalCacheSnapshot>>,
        current: &LocalCacheSnapshot,
    ) -> LocalCacheEstimate {
        let eligible_tokens = current.total_tokens();
        let reused_tokens = history
            .map(|items| {
                items
                    .iter()
                    .map(|previous| previous.common_prefix_tokens(current))
                    .max()
                    .unwrap_or(0)
            })
            .unwrap_or(0)
            .min(eligible_tokens);
        let new_tokens = (eligible_tokens - reused_tokens).max(0);
        let hit_count = if reused_tokens >= 64 { 1 } else { 0 };
        LocalCacheEstimate {
            eligible_tokens,
            reused_tokens,
            new_tokens,
            hit_count,
        }
    }

    pub(crate) fn record(&mut self, scope_name: &str, snapshot: LocalCacheSnapshot) {
        if snapshot.segments.is_empty() {
            return;
        }
        if !self.by_scope.contains_key(scope_name) && self.by_scope.len() >= Self::MAX_SCOPES {
            if let Some(oldest) = self.by_scope.keys().next().cloned() {
                self.by_scope.remove(&oldest);
            }
        }
        let history = self.by_scope.entry(scope_name.to_string()).or_default();
        history.push_back(snapshot);
        while history.len() > Self::MAX_HISTORY_PER_SCOPE {
            history.pop_front();
        }
    }
}

impl LocalCacheSnapshot {
    pub(crate) fn total_tokens(&self) -> i64 {
        self.segments.iter().map(|s| s.tokens).sum()
    }

    pub(crate) fn common_prefix_tokens(&self, other: &LocalCacheSnapshot) -> i64 {
        self.segments
            .iter()
            .zip(other.segments.iter())
            .take_while(|(a, b)| a.hash == b.hash)
            .map(|(_, b)| b.tokens)
            .sum()
    }
}

pub(crate) fn estimate_input_breakdown(body: &Value) -> InputBreakdownEstimate {
    let mut estimate = InputBreakdownEstimate::default();

    if let Some(system) = body.get("system") {
        estimate.message_tokens += estimate_value_tokens(system);
    }
    if let Some(instructions) = body.get("instructions") {
        estimate.message_tokens += estimate_value_tokens(instructions);
    }
    if let Some(tools) = body.get("tools") {
        estimate.tool_definition_tokens += estimate_value_tokens(tools);
    }

    let mut known_top_level = 0_i64;
    known_top_level += body.get("system").map(estimate_value_tokens).unwrap_or(0);
    known_top_level += body
        .get("instructions")
        .map(estimate_value_tokens)
        .unwrap_or(0);
    known_top_level += body.get("tools").map(estimate_value_tokens).unwrap_or(0);

    if let Some(messages) = body.get("messages").and_then(|v| v.as_array()) {
        for message in messages {
            estimate_message_breakdown(message, &mut estimate);
        }
        known_top_level += estimate_value_tokens(&Value::Array(messages.clone()));
    }
    if let Some(input) = body.get("input") {
        estimate_responses_input_breakdown(input, &mut estimate);
        known_top_level += estimate_value_tokens(input);
    }

    // Account for request-side knobs such as thinking, metadata, tool_choice,
    // and max_tokens without treating them as user/assistant message content.
    let full = estimate_value_tokens(body);
    let categorized =
        estimate.message_tokens + estimate.tool_definition_tokens + estimate.tool_result_tokens;
    estimate.other_tokens = (full - known_top_level).max(0);
    if estimate.other_tokens == 0 && full > categorized {
        estimate.other_tokens = (full - categorized).max(0);
    }
    estimate
}

pub(crate) fn estimate_message_breakdown(message: &Value, estimate: &mut InputBreakdownEstimate) {
    let content = match message.get("content") {
        Some(content) => content,
        None => {
            estimate.other_tokens += estimate_value_tokens(message);
            return;
        }
    };
    estimate_content_breakdown(content, estimate);
}

pub(crate) fn estimate_responses_input_breakdown(
    input: &Value,
    estimate: &mut InputBreakdownEstimate,
) {
    match input {
        Value::String(text) => estimate.message_tokens += estimate_tokens(text),
        Value::Array(items) => {
            for item in items {
                estimate_responses_input_item_breakdown(item, estimate);
            }
        }
        _ => estimate.message_tokens += estimate_value_tokens(input),
    }
}

pub(crate) fn estimate_responses_input_item_breakdown(
    item: &Value,
    estimate: &mut InputBreakdownEstimate,
) {
    if let Some(content) = item.get("content") {
        estimate_content_breakdown(content, estimate);
        return;
    }
    estimate_content_block_breakdown(item, estimate);
}

pub(crate) fn estimate_content_breakdown(content: &Value, estimate: &mut InputBreakdownEstimate) {
    match content {
        Value::String(text) => {
            estimate.message_tokens += estimate_tokens(text);
        }
        Value::Array(blocks) => {
            for block in blocks {
                estimate_content_block_breakdown(block, estimate);
            }
        }
        _ => {
            estimate.message_tokens += estimate_value_tokens(content);
        }
    }
}

pub(crate) fn estimate_content_block_breakdown(
    block: &Value,
    estimate: &mut InputBreakdownEstimate,
) {
    let kind = block.get("type").and_then(|v| v.as_str()).unwrap_or("");
    match kind {
        "tool_result" | "function_call_output" | "computer_call_output" => {
            estimate.tool_result_tokens += estimate_value_tokens(block);
        }
        "tool_use" | "function_call" | "custom_tool_call" => {
            estimate.tool_definition_tokens += estimate_value_tokens(block);
        }
        "text" | "input_text" | "output_text" => {
            if let Some(text) = block
                .get("text")
                .or_else(|| block.get("output"))
                .and_then(|v| v.as_str())
            {
                estimate.message_tokens += estimate_tokens(text);
            } else {
                estimate.message_tokens += estimate_value_tokens(block);
            }
        }
        _ => {
            estimate.other_tokens += estimate_value_tokens(block);
        }
    }
}

pub(crate) fn estimate_value_tokens(value: &Value) -> i64 {
    estimate_tokens(&canonical_json(value))
}

pub(crate) fn cacheable_prefix_segments(body: &Value) -> Vec<LocalCacheSegment> {
    let mut out = Vec::new();
    if let Some(system) = body.get("system") {
        push_value_segments(&mut out, "system", system);
    }
    if let Some(instructions) = body.get("instructions") {
        push_value_segments(&mut out, "instructions", instructions);
    }
    if let Some(tools) = body.get("tools") {
        push_value_segments(&mut out, "tools", tools);
    }
    if let Some(messages) = body.get("messages").and_then(|v| v.as_array()) {
        for (idx, message) in messages.iter().enumerate() {
            push_value_segments(&mut out, &format!("message:{idx}"), message);
        }
    }
    if let Some(input) = body.get("input") {
        push_value_segments(&mut out, "input", input);
    }
    out
}

pub(crate) fn push_value_segments(out: &mut Vec<LocalCacheSegment>, label: &str, value: &Value) {
    match value {
        Value::String(text) => push_text_segments(out, label, text),
        Value::Array(items) => {
            for (idx, item) in items.iter().enumerate() {
                push_value_segments(out, &format!("{label}:{idx}"), item);
            }
        }
        Value::Object(map) => {
            if let Some(text) = map.get("text").and_then(|v| v.as_str()) {
                let kind = map.get("type").and_then(|v| v.as_str()).unwrap_or("text");
                push_text_segments(out, &format!("{label}:{kind}"), text);
            } else if let Some(content) = map.get("content") {
                let role = map
                    .get("role")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown");
                push_value_segments(out, &format!("{label}:{role}"), content);
            } else {
                let canonical = canonical_json(value);
                push_text_segments(out, label, &canonical);
            }
        }
        _ => {
            let canonical = canonical_json(value);
            push_text_segments(out, label, &canonical);
        }
    }
}

pub(crate) fn push_text_segments(out: &mut Vec<LocalCacheSegment>, label: &str, text: &str) {
    const CHUNK_CHARS: usize = 2048;
    if text.is_empty() {
        out.push(local_segment(&format!("{label}:")));
        return;
    }
    let mut buf = String::new();
    for ch in text.chars() {
        buf.push(ch);
        if buf.chars().count() >= CHUNK_CHARS {
            out.push(local_segment(&format!("{label}:{buf}")));
            buf.clear();
        }
    }
    if !buf.is_empty() {
        out.push(local_segment(&format!("{label}:{buf}")));
    }
}

pub(crate) fn local_segment(content: &str) -> LocalCacheSegment {
    LocalCacheSegment {
        hash: hash_str(content),
        tokens: estimate_tokens(content),
    }
}

pub(crate) fn hash_str(content: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    content.hash(&mut hasher);
    hasher.finish()
}

pub(crate) fn canonical_json(value: &Value) -> String {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            let parts: Vec<String> = keys
                .into_iter()
                .map(|key| format!("{:?}:{}", key, canonical_json(&map[key])))
                .collect();
            format!("{{{}}}", parts.join(","))
        }
        Value::Array(items) => {
            let parts: Vec<String> = items.iter().map(canonical_json).collect();
            format!("[{}]", parts.join(","))
        }
        Value::String(s) => format!("{s:?}"),
        _ => value.to_string(),
    }
}

pub(crate) fn estimate_tokens(text: &str) -> i64 {
    let mut cjk = 0_i64;
    let mut ascii = 0_i64;
    let mut other = 0_i64;
    for ch in text.chars() {
        if ch.is_whitespace() {
            continue;
        }
        if is_cjk(ch) {
            cjk += 1;
        } else if ch.is_ascii() {
            ascii += 1;
        } else {
            other += 1;
        }
    }
    let ascii_tokens = (ascii + 3) / 4;
    let other_tokens = (other + 1) / 2;
    (cjk + ascii_tokens + other_tokens).max(1)
}

pub(crate) fn is_cjk(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0x20000..=0x2A6DF
            | 0x2A700..=0x2B73F
            | 0x2B740..=0x2B81F
            | 0x2B820..=0x2CEAF
    )
}

pub(crate) fn cache_read_tokens_from_usage(usage: &Value) -> Option<i64> {
    first_i64_at_paths(
        usage,
        &[
            &["prompt_tokens_details", "cached_tokens"],
            &["prompt_token_details", "cached_tokens"],
            &["input_tokens_details", "cached_tokens"],
            &["input_token_details", "cached_tokens"],
            &["cached_tokens"],
            &["cache_read_input_tokens"],
            &["prompt_cache_hit_tokens"],
        ],
    )
}

pub(crate) fn cache_creation_tokens_from_usage(usage: &Value) -> Option<i64> {
    // A cache miss does not imply a billable cache write.
    first_i64_at_paths(
        usage,
        &[
            &["prompt_tokens_details", "cache_write_tokens"],
            &["input_tokens_details", "cache_write_tokens"],
            &["prompt_tokens_details", "cache_creation_tokens"],
            &["prompt_token_details", "cache_creation_tokens"],
            &["input_tokens_details", "cache_creation_tokens"],
            &["input_token_details", "cache_creation_tokens"],
            &["cache_creation_input_tokens"],
        ],
    )
}

pub(crate) fn first_i64_at_paths(usage: &Value, paths: &[&[&str]]) -> Option<i64> {
    for path in paths {
        let mut current = usage;
        let mut found = true;
        for key in *path {
            match current.get(*key) {
                Some(v) => current = v,
                None => {
                    found = false;
                    break;
                }
            }
        }
        if found {
            if let Some(v) = current.as_i64() {
                return Some(v);
            }
        }
    }
    None
}
