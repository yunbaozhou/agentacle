//! The request pipeline shared by every model entry point:
//!
//! ```text
//! attribute → resolve runtime → check key/protocol → policy → forward
//!           → observe usage → log
//! ```
//!
//! Each entry point only declares what is specific to it ([`Endpoint`]) and
//! which upstream call to make ([`Dispatch`]); the stages live here once.

use super::*;

/// What differs between entry points.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Endpoint {
    /// Agent whose active runtime serves this endpoint.
    pub agent_id: &'static str,
    /// Path recorded in the request log.
    pub path: &'static str,
    /// The client aborts on a plain JSON error for a streaming request, so
    /// errors must still be delivered as an SSE stream.
    pub sse_errors: bool,
}

/// Which upstream call a request turns into.
pub(crate) enum Dispatch<'a> {
    Messages { client_headers: &'a HeaderMap },
    ChatCompletions,
    Responses,
    Gemini,
}

/// `(response, immediate_usage, deferred_usage)`. At most one usage carrier is
/// `Some`: non-streaming responses know their usage immediately, streaming
/// ones report it when the stream completes.
pub(crate) type Forwarded = (
    Response,
    Option<TokenUsage>,
    Option<tokio::sync::oneshot::Receiver<TokenUsage>>,
);

impl Dispatch<'_> {
    async fn send(
        &self,
        state: &GatewayState,
        target: &RuntimeTarget,
        body: &Value,
        wants_stream: bool,
    ) -> Forwarded {
        match self {
            Dispatch::Messages { client_headers } => match target.protocol {
                TargetProtocol::Anthropic => {
                    forward_anthropic(state, target, body, client_headers, wants_stream).await
                }
                TargetProtocol::OpenAiCompatible => {
                    forward_openai(state, target, body, wants_stream).await
                }
            },
            Dispatch::ChatCompletions => {
                forward_openai_passthrough(state, target, body, wants_stream).await
            }
            Dispatch::Responses => {
                if target.supports_responses_api {
                    // The provider speaks /responses natively: forward as is.
                    forward_responses_passthrough(state, target, body, wants_stream).await
                } else {
                    // Otherwise translate to Chat Completions and back.
                    forward_responses_via_chat(state, target, body, wants_stream).await
                }
            }
            Dispatch::Gemini => forward_gemini(state, target, body, wants_stream).await,
        }
    }
}

const MISSING_KEY: &str =
    "active runtime is missing its provider API Key; edit the provider and enter the API Key again";

/// One request's attribution and bookkeeping, carried through the stages.
pub(crate) struct RequestCtx {
    state: GatewayState,
    endpoint: Endpoint,
    started: std::time::Instant,
    incoming_model: Option<String>,
    wants_stream: bool,
    input_breakdown: InputBreakdownEstimate,
    conversation: ConversationHint,
    agent_session_id: Option<String>,
    activity_id: Option<String>,
    activity_name: Option<String>,
}

impl RequestCtx {
    /// Stage 1: work out which conversation, turn and project this request
    /// belongs to. Nothing here reads more than the request the agent sent.
    pub(crate) fn begin(
        state: &GatewayState,
        endpoint: Endpoint,
        headers: &HeaderMap,
        body: &Value,
        incoming_model: Option<String>,
        wants_stream: bool,
    ) -> Self {
        let started = std::time::Instant::now();
        let input_breakdown = estimate_input_breakdown(body);
        let hint = extract_activity_hint(body);
        let activity_id = explicit_activity_id(body);
        let project = project_context_for_request(state, endpoint.agent_id, headers, body);
        let mut conversation =
            observe_conversation(state, endpoint.agent_id, project, body, hint.as_deref());
        let mut activity_name = request_purpose_activity_name(body, hint.as_deref());
        if !state.record_prompt_text {
            conversation.name = DEFAULT_CONVERSATION_NAME.to_string();
            conversation.turn_name = DEFAULT_TURN_NAME.to_string();
            activity_name = activity_name.map(|name| redact_intent_target(&name));
        }
        Self {
            state: state.clone(),
            endpoint,
            started,
            incoming_model,
            wants_stream,
            input_breakdown,
            conversation,
            agent_session_id: agent_session_id(endpoint.agent_id, headers, body),
            activity_id,
            activity_name,
        }
    }

    /// Stages 2–4: resolve the runtime, check it can serve the request, and
    /// ask the host's policy. `Err` is the final response, already logged.
    pub(crate) async fn admit(
        &mut self,
        body: &Value,
        requires_openai: Option<&'static str>,
    ) -> Result<RuntimeTarget, Response> {
        let target = self
            .state
            .resolver
            .resolve_session(
                self.endpoint.agent_id,
                self.incoming_model.as_deref(),
                self.agent_session_id.as_deref(),
            )
            .await;
        self.admit_target(target, body, requires_openai).await
    }

    /// Stages 3–4 for an entry point that resolves its runtime itself.
    pub(crate) async fn admit_target(
        &mut self,
        target: Option<RuntimeTarget>,
        body: &Value,
        requires_openai: Option<&'static str>,
    ) -> Result<RuntimeTarget, Response> {
        let sse = self.endpoint.sse_errors;
        let Some(target) = target else {
            return Err(self
                .reject(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "no active runtime configured",
                    None,
                    sse,
                )
                .await);
        };
        self.conversation.route = Some(target.identity.clone());
        if target.api_key.is_none() {
            return Err(self
                .reject(
                    StatusCode::UNAUTHORIZED,
                    MISSING_KEY,
                    target.model_name,
                    sse,
                )
                .await);
        }
        if let Some(message) = requires_openai {
            if target.protocol != TargetProtocol::OpenAiCompatible {
                return Err(self
                    .reject(StatusCode::BAD_REQUEST, message, target.model_name, sse)
                    .await);
            }
        }
        if let Some(policy) = &self.state.policy {
            let decision = policy
                .admit(PolicyRequest {
                    agent_id: self.endpoint.agent_id,
                    project_id: self.conversation.project.id.as_deref(),
                    model: target
                        .model_name
                        .as_deref()
                        .or(self.incoming_model.as_deref()),
                    body,
                })
                .await;
            if let PolicyDecision::Deny { status, message } = decision {
                return Err(self.reject(status, &message, target.model_name, sse).await);
            }
        }
        Ok(target)
    }

    /// Answer locally without contacting the provider, and log why.
    pub(crate) async fn reject(
        &self,
        status: StatusCode,
        message: &str,
        model_name: Option<String>,
        sse: bool,
    ) -> Response {
        let response = if sse && self.wants_stream {
            streaming_error_response(status, message)
        } else {
            error_response(status, message)
        };
        if let Some(sink) = &self.state.log_sink {
            sink.record(self.outcome(
                status,
                model_name,
                Some(message.to_string()),
                Some(token_usage_with_input_breakdown(
                    self.input_breakdown.clone(),
                )),
                false,
            ))
            .await;
        }
        response
    }

    /// Stages 5–7: forward (falling back once if the model is rejected),
    /// attach usage, and log. Streaming responses are logged in two phases:
    /// the row is written now and its tokens when the stream completes.
    pub(crate) async fn forward(
        mut self,
        mut target: RuntimeTarget,
        body: &Value,
        dispatch: Dispatch<'_>,
    ) -> Response {
        target.select_task(body);
        self.conversation.trace.requested_model = self.incoming_model.clone();
        self.conversation.trace.initial_model = target
            .model_name
            .clone()
            .or_else(|| self.incoming_model.clone());
        let (response, immediate_usage, deferred_usage) = loop {
            let result = dispatch
                .send(&self.state, &target, body, self.wants_stream)
                .await;
            if result.0.extensions().get::<UsageOptionRejected>().is_some() {
                self.conversation.trace.option_retry = true;
            }
            if !target.retry_rejection(upstream_status(&result.0), self.incoming_model.as_deref()) {
                break result;
            }
            self.conversation.trace.fallback_status = Some(upstream_status(&result.0).as_u16());
        };
        let model_name = target
            .model_name
            .clone()
            .or_else(|| self.incoming_model.clone());
        let cache_scope = local_cache_scope(
            &self.conversation,
            model_name.as_deref().unwrap_or_default(),
        );
        let local_cache = estimate_local_cache(&self.state, &cache_scope, body);

        let status = upstream_status(&response);
        if status.is_success() {
            record_local_cache_snapshot(&self.state, &local_cache);
        }
        let error_message =
            (!status.is_success()).then(|| format!("upstream status {}", status.as_u16()));
        let Some(sink) = self.state.log_sink.clone() else {
            return response;
        };

        let (response, first_chunk) =
            observe_stream(response, deferred_usage.is_some(), self.started);
        if let Some(usage_rx) = deferred_usage {
            let phase_one = self.outcome(
                status,
                model_name,
                error_message,
                Some(token_usage_with_input_breakdown(
                    self.input_breakdown.clone(),
                )),
                true,
            );
            if let Some(log_id) = sink.record_with_id(phase_one).await {
                finish_stream(
                    sink,
                    log_id,
                    usage_rx,
                    self.started,
                    first_chunk,
                    self.conversation.trace,
                    local_cache.estimate,
                    self.input_breakdown,
                );
            }
        } else {
            let usage = attach_local_cache_to_optional_usage(
                immediate_usage.map(normalize_provider_usage),
                local_cache.estimate,
            )
            .map(|usage| attach_input_breakdown_estimate(usage, self.input_breakdown.clone()));
            sink.record(self.outcome(status, model_name, error_message, usage, false))
                .await;
        }
        response
    }

    fn outcome(
        &self,
        status: StatusCode,
        model_name: Option<String>,
        error_message: Option<String>,
        usage: Option<TokenUsage>,
        pending: bool,
    ) -> RequestOutcome {
        let conversation = &self.conversation;
        // The trace rides on the usage record. A streaming row is written
        // before its outcome is known and completed by `finish_stream`.
        let mut usage = usage.unwrap_or_default();
        let mut trace = conversation.trace.clone();
        if pending {
            trace.reason = Some("pending".into());
        } else {
            trace.reason = usage_reason(&usage, false, !status.is_success());
            trace.completed_ms = Some(self.started.elapsed().as_millis() as i64);
        }
        usage.trace = Some(trace);
        RequestOutcome {
            route: conversation.route.clone(),
            agent_id: Some(self.endpoint.agent_id.to_string()),
            agent_session_id: self.agent_session_id.clone(),
            session_id: conversation.project.session_id.clone(),
            project_id: conversation.project.id.clone(),
            project_name: conversation.project.name.clone(),
            project_path: conversation.project.path.clone(),
            request_path: self.endpoint.path.into(),
            status_code: status.as_u16(),
            duration_ms: self.started.elapsed().as_millis() as i64,
            model_name,
            conversation_id: Some(conversation.id.clone()),
            conversation_name: Some(conversation.name.clone()),
            turn_id: Some(conversation.turn_id.clone()),
            turn_index: Some(conversation.turn_index),
            turn_name: Some(conversation.turn_name.clone()),
            activity_id: self
                .activity_id
                .clone()
                .or_else(|| Some(conversation.id.clone())),
            activity_type: Some("conversation".to_string()),
            activity_name: self.activity_name.clone(),
            error_message,
            usage: Some(usage),
        }
    }
}

/// Phase 2 of a streaming log: fill in usage and timing when the stream ends.
#[allow(clippy::too_many_arguments)]
fn finish_stream(
    sink: Arc<dyn RequestLogSink>,
    log_id: String,
    usage_rx: tokio::sync::oneshot::Receiver<TokenUsage>,
    started: std::time::Instant,
    first_chunk: Arc<std::sync::OnceLock<i64>>,
    mut trace: agentacle_core::RequestTrace,
    cache: LocalCacheEstimate,
    input_breakdown: InputBreakdownEstimate,
) {
    tokio::spawn(async move {
        let result = usage_rx.await;
        let interrupted = result.is_err();
        let usage = attach_local_cache_estimate(
            normalize_provider_usage(result.unwrap_or_default()),
            cache,
        );
        let mut usage = attach_input_breakdown_estimate(usage, input_breakdown);
        trace.first_chunk_ms = first_chunk.get().copied();
        if !interrupted {
            trace.completed_ms = Some(started.elapsed().as_millis() as i64);
        }
        trace.reason = usage_reason(&usage, interrupted, false);
        usage.trace = Some(trace);
        sink.update_tokens(&log_id, usage).await;
    });
}

// Measure the first bytes delivered to the client. This includes protocol frames,
// so it must not be presented as time to first generated token.
fn observe_stream(
    response: Response,
    streaming: bool,
    started: std::time::Instant,
) -> (Response, Arc<std::sync::OnceLock<i64>>) {
    let first = Arc::new(std::sync::OnceLock::new());
    if !streaming {
        return (response, first);
    }
    let clock = first.clone();
    let (parts, body) = response.into_parts();
    let stream = body.into_data_stream().inspect(move |chunk| {
        if chunk.as_ref().is_ok_and(|bytes| !bytes.is_empty()) {
            clock.get_or_init(|| started.elapsed().as_millis() as i64);
        }
    });
    (
        Response::from_parts(parts, axum::body::Body::from_stream(stream)),
        first,
    )
}

fn usage_reason(usage: &TokenUsage, interrupted: bool, failed: bool) -> Option<String> {
    if failed {
        Some("http".into())
    } else if interrupted {
        Some("interrupted".into())
    } else if usage.usage_source.as_deref() == Some("reported") {
        None
    } else if usage.input_tokens.is_some() || usage.output_tokens.is_some() {
        Some("partial".into())
    } else {
        Some("unavailable".into())
    }
}
