//! Upstream calls: one function per (client protocol, provider protocol)
//! pair, plus the stream relays and converters that go with them.

use super::*;

/// Gemini client → OpenAI-compatible provider: translate the request to Chat
/// Completions, forward, then translate the response back to Gemini format.
pub(crate) async fn forward_gemini(
    state: &GatewayState,
    target: &RuntimeTarget,
    gemini_body: &Value,
    wants_stream: bool,
) -> (
    Response,
    Option<TokenUsage>,
    Option<tokio::sync::oneshot::Receiver<TokenUsage>>,
) {
    let url = join_url(&target.base_url, "/chat/completions");
    let openai_body = gemini_request_to_openai(gemini_body, target.model_name.as_deref());

    // Inject stream=true if this is a streaming request
    let mut openai_body = openai_body;
    if wants_stream {
        if let Some(obj) = openai_body.as_object_mut() {
            obj.insert("stream".into(), json!(true));
            obj.insert("stream_options".into(), json!({"include_usage": true}));
        }
    }

    let mut req = state.client.post(&url).json(&openai_body);
    req = apply_auth(req, target);

    let upstream = match req.send().await {
        Ok(r) => r,
        Err(err) => {
            return (
                error_response(StatusCode::BAD_GATEWAY, &format!("upstream error: {err}")),
                None,
                None,
            )
        }
    };

    if !upstream.status().is_success() {
        let status =
            StatusCode::from_u16(upstream.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
        let text = upstream.text().await.unwrap_or_default();
        return (error_response(status, &text), None, None);
    }

    if wants_stream {
        let (resp, usage_rx) = stream_openai_to_gemini(upstream, target.model_name.clone()).await;
        (resp, None, Some(usage_rx))
    } else {
        match upstream.json::<Value>().await {
            Ok(openai_resp) => {
                let usage = extract_openai_usage(&openai_resp);
                let gemini = openai_response_to_gemini(&openai_resp, target.model_name.as_deref());
                (json_response(StatusCode::OK, &gemini), usage, None)
            }
            Err(err) => (
                error_response(
                    StatusCode::BAD_GATEWAY,
                    &format!("invalid upstream JSON: {err}"),
                ),
                None,
                None,
            ),
        }
    }
}

/// Stream an OpenAI SSE response, converting each chunk into Gemini SSE.
/// Returns the response and a oneshot receiver that delivers token usage
/// once the stream has been fully consumed.
pub(crate) async fn stream_openai_to_gemini(
    upstream: reqwest::Response,
    model_name: Option<String>,
) -> (Response, tokio::sync::oneshot::Receiver<TokenUsage>) {
    let mut converter = GeminiStreamConverter::new(model_name);
    let mut byte_stream = upstream.bytes_stream();
    let (usage_tx, usage_rx) = tokio::sync::oneshot::channel();

    let out_stream = async_stream::stream! {
        let mut buf = String::new();
        while let Some(item) = byte_stream.next().await {
            let bytes = match item {
                Ok(b) => b,
                Err(_) => break,
            };
            buf.push_str(&String::from_utf8_lossy(&bytes));
            // Process complete SSE lines
            while let Some(idx) = buf.find('\n') {
                let line = buf[..idx].trim().to_string();
                buf.drain(..=idx);
                if let Some(payload) = line.strip_prefix("data:") {
                    let converted = converter.push_chunk(payload.trim());
                    if !converted.is_empty() {
                        yield Ok::<_, std::io::Error>(bytes::Bytes::from(converted));
                    }
                }
            }
        }
        // Flush closing events
        let tail = converter.finish();
        if !tail.is_empty() {
            yield Ok(bytes::Bytes::from(tail));
        }
        let _ = usage_tx.send(TokenUsage {
            input_tokens: converter.input_tokens,
            output_tokens: converter.output_tokens,
            cache_creation_input_tokens: converter.cache_creation_input_tokens,
            cache_read_input_tokens: converter.cache_read_input_tokens,
            ..Default::default()
        });
    };

    let resp = Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/event-stream")
        .header("cache-control", "no-cache")
        .body(Body::from_stream(out_stream))
        .unwrap();
    (resp, usage_rx)
}

/// Anthropic → Anthropic: forward unchanged, only rewriting the model + auth.
pub(crate) async fn forward_anthropic(
    state: &GatewayState,
    target: &RuntimeTarget,
    body: &Value,
    client_headers: &HeaderMap,
    wants_stream: bool,
) -> (
    Response,
    Option<TokenUsage>,
    Option<tokio::sync::oneshot::Receiver<TokenUsage>>,
) {
    let url = anthropic_messages_url(&target.base_url);

    // Overwrite the runtime's model only when one is configured;
    // otherwise pass the client's model through unchanged.
    let mut out_body = body.clone();
    if let Some(ref model_name) = target.model_name {
        if let Some(obj) = out_body.as_object_mut() {
            obj.insert("model".into(), Value::String(model_name.clone()));
        }
    }

    let mut req = state.client.post(&url).json(&out_body);
    req = apply_auth(req, target);
    // Anthropic requires the version header; pass the client's through or default.
    let version = client_headers
        .get("anthropic-version")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("2023-06-01");
    req = req.header("anthropic-version", version);

    let upstream = match req.send().await {
        Ok(r) => r,
        Err(err) => {
            return (
                error_response(StatusCode::BAD_GATEWAY, &format!("upstream error: {err}")),
                None,
                None,
            )
        }
    };

    relay_passthrough(upstream, wants_stream).await
}

/// Anthropic → OpenAI-compatible: translate request, send, translate response.
///
/// Returns `(response, immediate_usage, deferred_usage)`. At most one of the
/// two usage carriers is `Some`: non-streaming populates `immediate_usage`,
/// streaming populates `deferred_usage` (fires when the stream completes).
pub(crate) async fn forward_openai(
    state: &GatewayState,
    target: &RuntimeTarget,
    anthropic_body: &Value,
    wants_stream: bool,
) -> (
    Response,
    Option<TokenUsage>,
    Option<tokio::sync::oneshot::Receiver<TokenUsage>>,
) {
    let url = join_url(&target.base_url, "/chat/completions");
    let openai_body = anthropic_request_to_openai(anthropic_body, target.model_name.as_deref());

    let mut req = state.client.post(&url).json(&openai_body);
    req = apply_auth(req, target);

    let upstream = match req.send().await {
        Ok(r) => r,
        Err(err) => {
            return (
                error_response(StatusCode::BAD_GATEWAY, &format!("upstream error: {err}")),
                None,
                None,
            )
        }
    };

    if !upstream.status().is_success() {
        let status =
            StatusCode::from_u16(upstream.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
        let text = upstream.text().await.unwrap_or_default();
        return (error_response(status, &text), None, None);
    }

    if wants_stream {
        let (resp, usage_rx) =
            stream_openai_to_anthropic(upstream, target.model_name.clone()).await;
        (resp, None, Some(usage_rx))
    } else {
        match upstream.json::<Value>().await {
            Ok(openai_resp) => {
                let usage = extract_openai_usage(&openai_resp);
                let anthropic =
                    openai_response_to_anthropic(&openai_resp, target.model_name.as_deref());
                (json_response(StatusCode::OK, &anthropic), usage, None)
            }
            Err(err) => (
                error_response(
                    StatusCode::BAD_GATEWAY,
                    &format!("invalid upstream JSON: {err}"),
                ),
                None,
                None,
            ),
        }
    }
}

/// Marks a response obtained only after dropping the `stream_options` this
/// gateway added, so the trace can say usage reporting was refused upstream.
#[derive(Clone)]
pub(crate) struct UsageOptionRejected;

/// OpenAI-compatible client 鈫?OpenAI-compatible provider: forward the request
/// shape directly, only rewriting model + auth through the active runtime.
pub(crate) async fn forward_openai_passthrough(
    state: &GatewayState,
    target: &RuntimeTarget,
    body: &Value,
    wants_stream: bool,
) -> (
    Response,
    Option<TokenUsage>,
    Option<tokio::sync::oneshot::Receiver<TokenUsage>>,
) {
    let url = join_url(&target.base_url, "/chat/completions");
    let mut out_body = body.clone();
    if let Some(ref model_name) = target.model_name {
        if let Some(obj) = out_body.as_object_mut() {
            obj.insert("model".into(), Value::String(model_name.clone()));
        }
    }

    // Respect explicit client options. Retry only an explicit validation rejection,
    // never a timeout or a response that could have generated billable content.
    let add_option =
        wants_stream && out_body.get("stream_options").is_none() && out_body.is_object();
    if add_option {
        out_body["stream_options"] = json!({"include_usage": true});
    }
    let mut retried = false;
    let upstream = loop {
        let req = apply_auth(state.client.post(&url).json(&out_body), target);
        match req.send().await {
            Ok(r) if add_option && !retried && matches!(r.status().as_u16(), 400 | 422) => {
                let status = r.status();
                let text = r.text().await.unwrap_or_default();
                if !text.contains("stream_options") && !text.contains("include_usage") {
                    return (error_response(status, &text), None, None);
                }
                out_body.as_object_mut().unwrap().remove("stream_options");
                retried = true;
            }
            Ok(r) => break r,
            Err(err) => {
                return (
                    error_response(StatusCode::BAD_GATEWAY, &format!("upstream error: {err}")),
                    None,
                    None,
                )
            }
        }
    };

    if !upstream.status().is_success() {
        let status =
            StatusCode::from_u16(upstream.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
        let text = upstream.text().await.unwrap_or_default();
        return (error_response(status, &text), None, None);
    }

    if wants_stream {
        let (mut resp, usage_rx) = stream_openai_passthrough(upstream).await;
        if retried {
            resp.extensions_mut().insert(UsageOptionRejected);
        }
        (resp, None, Some(usage_rx))
    } else {
        match upstream.json::<Value>().await {
            Ok(openai_resp) => {
                let usage = extract_openai_usage(&openai_resp);
                (json_response(StatusCode::OK, &openai_resp), usage, None)
            }
            Err(err) => (
                error_response(
                    StatusCode::BAD_GATEWAY,
                    &format!("invalid upstream JSON: {err}"),
                ),
                None,
                None,
            ),
        }
    }
}

/// Relay OpenAI SSE unchanged while capturing final usage chunks when present.
pub(crate) async fn stream_openai_passthrough(
    upstream: reqwest::Response,
) -> (Response, tokio::sync::oneshot::Receiver<TokenUsage>) {
    let mut byte_stream = upstream.bytes_stream();
    let (usage_tx, usage_rx) = tokio::sync::oneshot::channel();

    let out_stream = async_stream::stream! {
        let mut buf = String::new();
        let mut usage = TokenUsage::default();
        while let Some(item) = byte_stream.next().await {
            let bytes = match item {
                Ok(b) => b,
                Err(_) => return,
            };
            buf.push_str(&String::from_utf8_lossy(&bytes));
            while let Some(idx) = buf.find('\n') {
                let line = buf[..idx].trim().to_string();
                buf.drain(..=idx);
                if let Some(payload) = line.strip_prefix("data:") {
                    let trimmed = payload.trim();
                    if !trimmed.is_empty() && trimmed != "[DONE]" {
                        if let Ok(chunk) = serde_json::from_str::<Value>(trimmed) {
                            if let Some(chunk_usage) = extract_openai_usage(&chunk) {
                                usage = chunk_usage;
                            }
                        }
                    }
                }
            }
            yield Ok::<_, std::io::Error>(bytes);
        }
        let _ = usage_tx.send(usage);
    };

    let resp = Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/event-stream")
        .header("cache-control", "no-cache")
        .body(Body::from_stream(out_stream))
        .unwrap();
    (resp, usage_rx)
}

/// Responses API client → OpenAI-compatible provider: forward the request
/// shape directly, only rewriting model + auth through the active runtime.
/// The Responses API endpoint on the provider side is `/responses`.
pub(crate) async fn forward_responses_passthrough(
    state: &GatewayState,
    target: &RuntimeTarget,
    body: &Value,
    wants_stream: bool,
) -> (
    Response,
    Option<TokenUsage>,
    Option<tokio::sync::oneshot::Receiver<TokenUsage>>,
) {
    let url = join_url(&target.base_url, "/responses");
    let mut out_body = body.clone();
    if let Some(ref model_name) = target.model_name {
        if let Some(obj) = out_body.as_object_mut() {
            obj.insert("model".into(), Value::String(model_name.clone()));
        }
    }

    let mut req = state.client.post(&url).json(&out_body);
    req = apply_auth(req, target);

    let upstream = match req.send().await {
        Ok(r) => r,
        Err(err) => {
            let msg = format!("upstream error: {err}");
            return if wants_stream {
                (
                    streaming_error_response(StatusCode::BAD_GATEWAY, &msg),
                    None,
                    None,
                )
            } else {
                (error_response(StatusCode::BAD_GATEWAY, &msg), None, None)
            };
        }
    };

    if !upstream.status().is_success() {
        let status =
            StatusCode::from_u16(upstream.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
        let text = upstream.text().await.unwrap_or_default();
        // When the Codex CLI expects a stream, return errors as SSE events
        // instead of plain JSON, otherwise it reports "stream disconnected
        // before completion".
        return if wants_stream {
            (streaming_error_response(status, &text), None, None)
        } else {
            (error_response(status, &text), None, None)
        };
    }

    if wants_stream {
        let (resp, usage_rx) = stream_responses_passthrough(upstream).await;
        (resp, None, Some(usage_rx))
    } else {
        match upstream.json::<Value>().await {
            Ok(resp_body) => {
                let usage = extract_responses_usage(&resp_body);
                (json_response(StatusCode::OK, &resp_body), usage, None)
            }
            Err(err) => (
                error_response(
                    StatusCode::BAD_GATEWAY,
                    &format!("invalid upstream JSON: {err}"),
                ),
                None,
                None,
            ),
        }
    }
}

/// Relay Responses API SSE unchanged while capturing final usage when present.
/// If the upstream stream drops mid-flight, emit a `response.failed` event
/// so the Codex CLI sees a clean termination instead of a hang.
pub(crate) async fn stream_responses_passthrough(
    upstream: reqwest::Response,
) -> (Response, tokio::sync::oneshot::Receiver<TokenUsage>) {
    let mut byte_stream = upstream.bytes_stream();
    let (usage_tx, usage_rx) = tokio::sync::oneshot::channel();

    let out_stream = async_stream::stream! {
        let mut buf = String::new();
        let mut usage = TokenUsage::default();
        let mut saw_done = false;
        let mut stream_error: Option<String> = None;
        // Track whether any data arrived from upstream so we can distinguish
        // "stream completed but omitted [DONE]" from "stream never started".
        let mut got_data = false;
        while let Some(item) = byte_stream.next().await {
            let bytes = match item {
                Ok(b) => b,
                Err(e) => {
                    stream_error = Some(format!("upstream stream error: {e}"));
                    break;
                }
            };
            if !bytes.is_empty() {
                got_data = true;
            }
            buf.push_str(&String::from_utf8_lossy(&bytes));
            // Detect [DONE] marker
            if buf.contains("[DONE]") {
                saw_done = true;
            }
            while let Some(idx) = buf.find('\n') {
                let line = buf[..idx].trim().to_string();
                buf.drain(..=idx);
                if let Some(payload) = line.strip_prefix("data:") {
                    let trimmed = payload.trim();
                    if !trimmed.is_empty() && trimmed != "[DONE]" {
                        if let Ok(chunk) = serde_json::from_str::<Value>(trimmed) {
                            if let Some(chunk_usage) = extract_responses_usage(&chunk) {
                                usage = chunk_usage;
                            }
                        }
                    }
                }
            }
            yield Ok::<_, std::io::Error>(bytes);
        }

        // If the stream ended without [DONE] but we did receive data and
        // there was no transport error, the upstream provider simply omitted
        // the terminator (common with some non-OpenAI providers).  Treat it
        // as a soft completion: emit a final `data: [DONE]` so the Codex
        // CLI sees a clean end-of-stream rather than a failure.
        if !saw_done && stream_error.is_none() && got_data {
            yield Ok::<_, std::io::Error>(bytes::Bytes::from("data: [DONE]\n\n"));
        } else if !saw_done {
            let err_msg = stream_error
                .unwrap_or_else(|| "upstream stream ended unexpectedly".to_string());
            let response_id = format!(
                "resp_{:x}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0)
            );
            let error_event = serde_json::json!({
                "type": "response.failed",
                "response": {
                    "id": response_id,
                    "object": "response",
                    "created_at": chrono::Utc::now().timestamp(),
                    "status": "failed",
                    "error": {
                        "type": "server_error",
                        "message": err_msg
                    }
                }
            });
            let sse_payload = format!("event: response.failed\ndata: {error_event}\n\ndata: [DONE]\n\n");
            yield Ok(bytes::Bytes::from(sse_payload));
        }

        let _ = usage_tx.send(usage);
    };

    let resp = Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/event-stream")
        .header("cache-control", "no-cache")
        .body(Body::from_stream(out_stream))
        .unwrap();
    (resp, usage_rx)
}

/// Forward a Responses API request by translating it to Chat Completions,
/// then convert the response back to Responses API format. Used for providers
/// that don't natively support the OpenAI Responses API.
pub(crate) async fn forward_responses_via_chat(
    state: &GatewayState,
    target: &RuntimeTarget,
    body: &Value,
    wants_stream: bool,
) -> (
    Response,
    Option<TokenUsage>,
    Option<tokio::sync::oneshot::Receiver<TokenUsage>>,
) {
    let url = join_url(&target.base_url, "/chat/completions");
    let (chat_body, tools) = translate_responses_request(body, target.model_name.as_deref());

    let mut req = state.client.post(&url).json(&chat_body);
    req = apply_auth(req, target);

    let upstream = match req.send().await {
        Ok(r) => r,
        Err(err) => {
            let msg = format!("upstream error: {err}");
            return if wants_stream {
                (
                    streaming_error_response(StatusCode::BAD_GATEWAY, &msg),
                    None,
                    None,
                )
            } else {
                (error_response(StatusCode::BAD_GATEWAY, &msg), None, None)
            };
        }
    };

    if !upstream.status().is_success() {
        let status =
            StatusCode::from_u16(upstream.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
        let text = upstream.text().await.unwrap_or_default();
        // When the Codex CLI expects a stream, return errors as SSE events
        // instead of plain JSON, otherwise it reports "stream disconnected
        // before completion".
        return if wants_stream {
            (streaming_error_response(status, &text), None, None)
        } else {
            (error_response(status, &text), None, None)
        };
    }

    if wants_stream {
        let (resp, usage_rx) =
            stream_chat_to_responses(upstream, target.model_name.clone(), tools).await;
        (resp, None, Some(usage_rx))
    } else {
        match upstream.json::<Value>().await {
            Ok(chat_resp) => {
                let usage = extract_openai_usage(&chat_resp);
                let mut responses_resp = chat_completions_response_to_responses(
                    &chat_resp,
                    target.model_name.as_deref(),
                );
                for item in responses_resp["output"]
                    .as_array_mut()
                    .into_iter()
                    .flatten()
                {
                    if let Err(message) = tools.restore(item) {
                        return (error_response(StatusCode::BAD_GATEWAY, message), None, None);
                    }
                }
                (json_response(StatusCode::OK, &responses_resp), usage, None)
            }
            Err(err) => (
                error_response(
                    StatusCode::BAD_GATEWAY,
                    &format!("invalid upstream JSON: {err}"),
                ),
                None,
                None,
            ),
        }
    }
}

/// Stream an OpenAI Chat Completions SSE response, converting each chunk into
/// OpenAI Responses API SSE events for Codex CLI.
pub(crate) async fn stream_chat_to_responses(
    upstream: reqwest::Response,
    model_name: Option<String>,
    tools: protocols::ResponseTools,
) -> (Response, tokio::sync::oneshot::Receiver<TokenUsage>) {
    let mut converter = ResponsesStreamConverter::new(model_name).with_tools(tools);
    let mut byte_stream = upstream.bytes_stream();
    let (usage_tx, usage_rx) = tokio::sync::oneshot::channel();

    let out_stream = async_stream::stream! {
        // Decode only complete lines. A split UTF-8 character can change tool input.
        let mut buf = Vec::new();
        let mut saw_done = false;
        let mut stream_error: Option<String> = None;
        while let Some(item) = byte_stream.next().await {
            let bytes = match item {
                Ok(b) => b,
                Err(e) => {
                    stream_error = Some(format!("upstream stream error: {e}"));
                    break;
                }
            };
            buf.extend_from_slice(&bytes);
            while let Some(idx) = buf.iter().position(|&b| b == b'\n') {
                let line: Vec<_> = buf.drain(..=idx).collect();
                let Ok(line) = std::str::from_utf8(&line) else {
                    stream_error = Some("invalid UTF-8 in upstream stream".to_owned());
                    break;
                };
                if let Some(payload) = line.trim().strip_prefix("data:") {
                    saw_done |= payload.trim() == "[DONE]";
                    let events = converter.push_chunk(payload.trim());
                    if !events.is_empty() {
                        yield Ok::<_, std::io::Error>(bytes::Bytes::from(events));
                    }
                }
            }
            if stream_error.is_some() || saw_done {
                break;
            }
        }

        // `finish()` is idempotent — calling it more than once is a safe
        // no-op.  When the upstream sends `[DONE]`, `push_chunk("[DONE]")`
        // already invoked `finish()` and emitted the closing events, so a
        // second call here returns `""`.  When the upstream omits `[DONE]`
        // but sent a `finish_reason`, the converter is `finished()` and
        // this is the first (and only) `finish()` call.
        if saw_done || (stream_error.is_none() && converter.finished()) {
            let closing = converter.finish();
            if !closing.is_empty() {
                yield Ok(bytes::Bytes::from(closing));
            }
        } else {
            // Abnormal termination: emit response.failed
            let err_msg = stream_error
                .unwrap_or_else(|| "upstream stream ended unexpectedly".to_string());
            let response_id = format!(
                "resp_{:x}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0)
            );
            let error_event = serde_json::json!({
                "type": "response.failed",
                "response": {
                    "id": response_id,
                    "object": "response",
                    "created_at": chrono::Utc::now().timestamp(),
                    "status": "failed",
                    "error": {
                        "type": "server_error",
                        "message": err_msg
                    }
                }
            });
            let sse_payload = format!("event: response.failed\ndata: {error_event}\n\ndata: [DONE]\n\n");
            yield Ok(bytes::Bytes::from(sse_payload));
        }

        // Signal stream end (matches OpenAI's SSE convention)
        yield Ok(bytes::Bytes::from("data: [DONE]\n\n"));
        let _ = usage_tx.send(converter.into_usage());
    };

    let resp = Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/event-stream")
        .header("cache-control", "no-cache")
        .body(Body::from_stream(out_stream))
        .unwrap();
    (resp, usage_rx)
}

/// Extract token usage from an OpenAI Responses API response body.
/// The Responses API uses `input_tokens` / `output_tokens` instead of
/// `prompt_tokens` / `completion_tokens`.
///
/// For non-streaming responses, usage lives at the top level: `body.usage`.
/// For streaming SSE events (e.g. `response.completed`), usage is nested
/// under the response object: `body.response.usage`.
pub(crate) fn extract_responses_usage(body: &Value) -> Option<TokenUsage> {
    let usage = body
        .get("usage")
        .or_else(|| body.get("response").and_then(|r| r.get("usage")))?;
    let input = usage
        .get("input_tokens")
        .and_then(|v| v.as_i64())
        .or_else(|| usage.get("prompt_tokens").and_then(|v| v.as_i64()));
    let output = usage
        .get("output_tokens")
        .and_then(|v| v.as_i64())
        .or_else(|| usage.get("completion_tokens").and_then(|v| v.as_i64()));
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

/// Stream an OpenAI SSE response, converting each chunk into Anthropic SSE.
/// Returns the response and a oneshot receiver that delivers token usage
/// once the stream has been fully consumed.
pub(crate) async fn stream_openai_to_anthropic(
    upstream: reqwest::Response,
    model_name: Option<String>,
) -> (Response, tokio::sync::oneshot::Receiver<TokenUsage>) {
    let mut converter = StreamConverter::new(model_name);
    let mut byte_stream = upstream.bytes_stream();
    let (usage_tx, usage_rx) = tokio::sync::oneshot::channel();

    // Build the Anthropic SSE body as an async stream of Bytes.
    let out_stream = async_stream::stream! {
        let mut buf = String::new();
        while let Some(item) = byte_stream.next().await {
            let bytes = match item {
                Ok(b) => b,
                Err(_) => break,
            };
            buf.push_str(&String::from_utf8_lossy(&bytes));
            // Process complete SSE lines (split on newline).
            while let Some(idx) = buf.find('\n') {
                let line = buf[..idx].trim().to_string();
                buf.drain(..=idx);
                if let Some(payload) = line.strip_prefix("data:") {
                    let converted = converter.push_chunk(payload.trim());
                    if !converted.is_empty() {
                        yield Ok::<_, std::io::Error>(bytes::Bytes::from(converted));
                    }
                }
            }
        }
        // Flush any closing events.
        let tail = converter.finish();
        if !tail.is_empty() {
            yield Ok(bytes::Bytes::from(tail));
        }
        // Signal captured usage to the deferred log task.
        let _ = usage_tx.send(TokenUsage {
            input_tokens: converter.input_tokens,
            output_tokens: converter.output_tokens,
            cache_creation_input_tokens: converter.cache_creation_input_tokens,
            cache_read_input_tokens: converter.cache_read_input_tokens,
            cache_creation_count: None,
            cache_hit_count: None,
            cache_source: None,
            ..Default::default()
        });
    };

    let resp = Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/event-stream")
        .header("cache-control", "no-cache")
        .body(Body::from_stream(out_stream))
        .unwrap();
    (resp, usage_rx)
}

/// Forward an upstream Anthropic response as-is (streaming or buffered).
/// For non-streaming, extracts token usage immediately from the JSON body.
/// For streaming, attaches an SSE observer that captures usage from
/// `message_start` and `message_delta` events without modifying the bytes.
pub(crate) async fn relay_passthrough(
    upstream: reqwest::Response,
    wants_stream: bool,
) -> (
    Response,
    Option<TokenUsage>,
    Option<tokio::sync::oneshot::Receiver<TokenUsage>>,
) {
    let status =
        StatusCode::from_u16(upstream.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let content_type = upstream
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("application/json")
        .to_string();

    if wants_stream {
        let (usage_tx, usage_rx) = tokio::sync::oneshot::channel();
        // Shared state for the SSE observer — uses std::sync::Mutex because
        // the .map() closure is synchronous (not async).
        let observer = Arc::new(std::sync::Mutex::new(AnthropicSseObserver::new(usage_tx)));
        let stream = upstream.bytes_stream().map(move |item| {
            let mapped = item.map_err(|err| std::io::Error::new(std::io::ErrorKind::Other, err));
            if let Ok(ref bytes) = mapped {
                if let Ok(mut obs) = observer.lock() {
                    obs.feed(bytes);
                }
            }
            mapped
        });
        let resp = Response::builder()
            .status(status)
            .header("content-type", content_type)
            .header("cache-control", "no-cache")
            .body(Body::from_stream(stream))
            .unwrap();
        (resp, None, Some(usage_rx))
    } else {
        let bytes = upstream.bytes().await.unwrap_or_default();
        let usage = serde_json::from_slice::<Value>(&bytes)
            .ok()
            .and_then(|v| extract_anthropic_usage(&v));
        let resp = Response::builder()
            .status(status)
            .header("content-type", content_type)
            .body(Body::from(bytes))
            .unwrap();
        (resp, usage, None)
    }
}

pub(crate) fn apply_auth(
    req: reqwest::RequestBuilder,
    target: &RuntimeTarget,
) -> reqwest::RequestBuilder {
    let req = if let Some(key) = target.api_key.as_deref() {
        if target.auth_header.eq_ignore_ascii_case("authorization") {
            req.bearer_auth(key)
        } else {
            req.header(target.auth_header.as_str(), key)
        }
    } else {
        req
    };
    target.extra_headers.iter().fold(req, |req, (name, value)| {
        req.header(name.as_str(), value.as_str())
    })
}

pub(crate) fn anthropic_messages_url(base: &str) -> String {
    let base = base.trim_end_matches('/');
    join_url(base.strip_suffix("/v1").unwrap_or(base), "/v1/messages")
}

/// Join a base URL and a path, avoiding double slashes.
pub(crate) fn join_url(base: &str, path: &str) -> String {
    format!("{}{}", base.trim_end_matches('/'), path)
}
