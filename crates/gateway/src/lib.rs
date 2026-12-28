//! Local Gateway: a `127.0.0.1`-only proxy that lets Claude Code reach any
//! configured provider. For Anthropic providers it forwards `/v1/messages`
//! unchanged; for OpenAI-compatible providers it converts to/from
//! `/v1/chat/completions` (including SSE streaming).
//!
//! Security (see spec §15): binds loopback only, never `0.0.0.0`; no HTTPS MITM,
//! no Root CA. It is a plain reverse proxy with protocol translation.

mod attribution;
pub mod auth;
mod forward;
pub mod guardrails;
mod hooks;
mod pipeline;
pub mod policy;
pub mod protocols;
mod routing;
pub mod session;
mod usage;
use attribution::*;
pub use auth::{generate_token, AuthConfig, TOKEN_HEADER};
use forward::*;
pub use guardrails::{GuardrailPolicy, UsageSource};
use hooks::*;
use pipeline::{Dispatch, Endpoint, RequestCtx};
pub use policy::{PolicyDecision, PolicyRequest, RequestPolicy};
use routing::upstream_status;
pub use routing::{is_route, ModelRoutes};
pub use session::SessionControl;
use usage::*;
pub mod stream;

use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

use axum::{
    body::Body,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use futures_util::StreamExt;
use serde_json::{json, Value};

// Re-export for downstream consumers (desktop, cli sinks).
pub use agentacle_core::TokenUsage;

use agentacle_core::RoleModelMap;

use crate::protocols::{
    anthropic_request_to_openai, chat_completions_response_to_responses, gemini_request_to_openai,
    openai_response_to_anthropic, openai_response_to_gemini, parse_gemini_path,
    translate_responses_request,
};
use crate::stream::{GeminiStreamConverter, ResponsesStreamConverter, StreamConverter};

/// Wire protocol of the resolved target provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetProtocol {
    Anthropic,
    OpenAiCompatible,
}

/// Non-secret route snapshot taken before the request leaves the gateway.
#[derive(Debug, Clone, Default)]
pub struct RouteIdentity {
    pub runtime_id: String,
    pub runtime_name: String,
    pub provider_instance_id: String,
    pub provider_name: String,
}

#[derive(Debug, Clone)]
pub struct RuntimeTarget {
    pub identity: RouteIdentity,
    pub base_url: String,
    pub protocol: TargetProtocol,
    pub auth_header: String,
    pub api_key: Option<String>,
    /// The model id to send upstream. `Some(model)` overrides the client's
    /// value; `None` passes the client's model through unchanged.
    pub model_name: Option<String>,
    pub routes: ModelRoutes,
    /// Extra request headers to attach upstream (e.g. `OpenAI-Organization`).
    /// Values are already resolved from the secret store by the resolver.
    pub extra_headers: Vec<(String, String)>,
    /// Whether the upstream provider natively supports the OpenAI Responses API
    /// (`/v1/responses`). When `true`, Responses API requests are forwarded
    /// unchanged; when `false`, the gateway translates to/from Chat Completions.
    pub supports_responses_api: bool,
}

/// Resolves the currently-active runtime target for an agent. Implemented by the
/// desktop app against the V2 store; injected so the gateway stays storage-agnostic.
#[async_trait::async_trait]
pub trait RuntimeResolver: Send + Sync {
    /// Resolve the active target. `None` means no runtime is configured.
    ///
    /// `agent_id` identifies which agent's active runtime to look up (e.g.
    /// `"claude"`, `"codex"`). Different gateway endpoints route to different
    /// agents.
    ///
    /// `incoming_model` is the `model` field the client sent in the request
    /// body, used to route by role (see [`resolve_role`]). `None` means the
    /// request had no model field; resolvers fall back to the primary role.
    async fn resolve(&self, agent_id: &str, incoming_model: Option<&str>) -> Option<RuntimeTarget>;

    /// Hosts with per-conversation choices can use the agent's validated transcript ID.
    async fn resolve_session(
        &self,
        agent_id: &str,
        incoming_model: Option<&str>,
        _session_id: Option<&str>,
    ) -> Option<RuntimeTarget> {
        self.resolve(agent_id, incoming_model).await
    }

    /// Only the desktop gateway can authenticate a WorkBuddy provider binding.
    async fn resolve_workbuddy(&self, _token: &str, _model: &str) -> Option<RuntimeTarget> {
        None
    }
}

/// Decide which role an incoming request targets, given a runtime's per-role
/// model map. Lets a [`RuntimeResolver`] route by the client's requested model
/// instead of always forcing the primary role.
///
/// Matching is first-wins; `primary_role` is the final fallback and does NOT
/// participate in the earlier tiers, so a model value shared across roles
/// resolves to the more specific (non-primary) one:
///
/// 1. **Exact value** — `incoming_model` equals a non-primary role's model
///    value. Covers the wrapper path (`agt claude`), which injects the
///    runtime's own `ANTHROPIC_DEFAULT_*_MODEL` values, so the client echoes
///    them back verbatim.
/// 2. **Keyword** — `incoming_model` (case-insensitive) contains a
///    non-primary role's name (e.g. `claude-haiku-4-5` contains `haiku`).
///    Covers the case where the client sends a canonical model id rather than
///    an Agentacle-injected value.
/// 3. **Fallback** — `primary_role`.
///
/// Agent-agnostic: the role set is whatever keys `role_models` carries
/// (Claude: sonnet/opus/haiku/fable).
pub fn resolve_role(
    incoming_model: Option<&str>,
    role_models: &RoleModelMap,
    primary_role: &str,
) -> String {
    let incoming = incoming_model.unwrap_or("").trim();
    let lower = incoming.to_lowercase();

    // 1. Exact value match — non-primary roles first.
    for (role, value) in role_models {
        if is_route(role) || role.as_str() == primary_role {
            continue;
        }
        let v = value.trim();
        if !v.is_empty() && v == incoming {
            return role.clone();
        }
    }
    // 2. Keyword match — non-primary roles first.
    for role in role_models.keys() {
        let role_lower = role.to_lowercase();
        if is_route(role) || role.as_str() == primary_role || role_lower.is_empty() {
            continue;
        }
        if lower.contains(&role_lower) {
            return role.clone();
        }
    }
    // 3. Fallback.
    primary_role.to_string()
}

/// Primary model role used when an agent does not request a more specific role.
///
/// Claude exposes named tiers, while Codex has a single default model. Keeping
/// this mapping in the gateway crate lets desktop and CLI resolvers agree on
/// which runtime model should override the client's request body.
pub fn primary_role_for_agent(agent_id: &str) -> &'static str {
    match agent_id {
        "codex" | "gemini" | "workbuddy" => "default",
        _ => "sonnet",
    }
}

/// One proxied request's outcome, handed to the [`RequestLogSink`].
#[derive(Debug, Clone)]
pub struct RequestOutcome {
    pub route: Option<RouteIdentity>,
    pub agent_id: Option<String>,
    /// The agent's own id for the conversation this request belongs to (the
    /// id its transcript is stored under), when the agent stated one.
    pub agent_session_id: Option<String>,
    pub session_id: Option<String>,
    pub project_id: Option<String>,
    pub project_name: Option<String>,
    pub project_path: Option<String>,
    pub request_path: String,
    pub status_code: u16,
    pub duration_ms: i64,
    pub model_name: Option<String>,
    pub conversation_id: Option<String>,
    pub conversation_name: Option<String>,
    pub turn_id: Option<String>,
    pub turn_index: Option<i64>,
    pub turn_name: Option<String>,
    pub activity_id: Option<String>,
    pub activity_type: Option<String>,
    pub activity_name: Option<String>,
    pub error_message: Option<String>,
    pub usage: Option<TokenUsage>,
}

/// Handle for two-phase streaming log: the log row is already inserted
/// (phase 1), and the usage data will arrive via the channel when the
/// stream completes (phase 2).
pub struct DeferredLog {
    pub log_id: String,
    pub usage_rx: tokio::sync::oneshot::Receiver<TokenUsage>,
}

/// Persists request outcomes (observability). Optional — injected by the host.
#[async_trait::async_trait]
pub trait RequestLogSink: Send + Sync {
    /// Record a request outcome. For streaming responses, `usage` will be
    /// `None` — use [`record_with_id`] + [`update_tokens`] instead.
    async fn record(&self, outcome: RequestOutcome);

    /// Like [`record`] but returns the generated log id. Used for two-phase
    /// streaming logs where tokens are filled in later via [`update_tokens`].
    async fn record_with_id(&self, outcome: RequestOutcome) -> Option<String> {
        self.record(outcome).await;
        None
    }

    /// Phase 2: fill in token counts for an existing log row.
    async fn update_tokens(&self, _log_id: &str, _usage: TokenUsage) {}
}

/// Content-free Claude Code lifecycle event emitted by an Agentacle-managed
/// hook. Tool inputs are deliberately excluded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeHookEvent {
    pub event_name: String,
    pub session_id: String,
    pub cwd: String,
    pub tool_name: Option<String>,
    pub notification_type: Option<String>,
}

#[async_trait::async_trait]
pub trait ClaudeHookSink: Send + Sync {
    async fn record(&self, event: ClaudeHookEvent);
}

/// Content-free Codex CLI lifecycle event emitted by an Agentacle-managed
/// hook. Tool inputs are deliberately excluded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexHookEvent {
    pub event_name: String,
    pub session_id: String,
    pub cwd: String,
    pub tool_name: Option<String>,
}

#[async_trait::async_trait]
pub trait CodexHookSink: Send + Sync {
    async fn record(&self, event: CodexHookEvent);
}

/// Receives Monitor Status Endpoint Protocol (MSEP) push payloads from agents.
/// Agents POST their status to `/_monitor/ingest` and the gateway forwards it
/// to this sink for caching by the monitor widget.
#[async_trait::async_trait]
pub trait MonitorStatusSink: Send + Sync {
    async fn record(&self, payload: agentacle_core::monitor_protocol::MonitorStatusPayload);
}

#[derive(Clone)]
pub struct GatewayState {
    resolver: Arc<dyn RuntimeResolver>,
    log_sink: Option<Arc<dyn RequestLogSink>>,
    claude_hook_sink: Option<Arc<dyn ClaudeHookSink>>,
    codex_hook_sink: Option<Arc<dyn CodexHookSink>>,
    monitor_status_sink: Option<Arc<dyn MonitorStatusSink>>,
    policy: Option<Arc<dyn RequestPolicy>>,
    record_prompt_text: bool,
    client: reqwest::Client,
    local_cache: Arc<std::sync::Mutex<LocalCacheEstimator>>,
    conversation: Arc<std::sync::Mutex<HashMap<String, ConversationTracker>>>,
    claude_projects: Arc<std::sync::Mutex<ClaudeProjectTracker>>,
}

/// Everything a host can plug into one gateway instance. Only the resolver is
/// required; each optional part switches a capability on.
#[derive(Clone)]
pub struct Gateway {
    resolver: Arc<dyn RuntimeResolver>,
    log_sink: Option<Arc<dyn RequestLogSink>>,
    claude_hook_sink: Option<Arc<dyn ClaudeHookSink>>,
    codex_hook_sink: Option<Arc<dyn CodexHookSink>>,
    monitor_status_sink: Option<Arc<dyn MonitorStatusSink>>,
    policy: Option<Arc<dyn RequestPolicy>>,
    session: Option<Arc<dyn SessionControl>>,
    auth: AuthConfig,
    record_prompt_text: bool,
}

impl Gateway {
    pub fn new(resolver: Arc<dyn RuntimeResolver>) -> Self {
        Self {
            resolver,
            log_sink: None,
            claude_hook_sink: None,
            codex_hook_sink: None,
            monitor_status_sink: None,
            policy: None,
            session: None,
            auth: AuthConfig::default(),
            record_prompt_text: true,
        }
    }

    pub fn log_sink(mut self, sink: Arc<dyn RequestLogSink>) -> Self {
        self.log_sink = Some(sink);
        self
    }

    pub fn claude_hook_sink(mut self, sink: Arc<dyn ClaudeHookSink>) -> Self {
        self.claude_hook_sink = Some(sink);
        self
    }

    pub fn codex_hook_sink(mut self, sink: Arc<dyn CodexHookSink>) -> Self {
        self.codex_hook_sink = Some(sink);
        self
    }

    pub fn monitor_status_sink(mut self, sink: Arc<dyn MonitorStatusSink>) -> Self {
        self.monitor_status_sink = Some(sink);
        self
    }

    /// Require this token on every request (see [`auth`]).
    pub fn auth_token(mut self, token: impl Into<String>) -> Self {
        self.auth.token = Some(token.into());
        self
    }

    /// Consult `policy` before each model request is forwarded.
    pub fn policy(mut self, policy: Arc<dyn RequestPolicy>) -> Self {
        self.policy = Some(policy);
        self
    }

    /// Whether request logs may be labelled with words taken from the prompt
    /// (the first line of the user's message, the file a tool touched). On by
    /// default because those labels are what make the log readable; off keeps
    /// only structural labels, so nothing the user typed reaches the log.
    pub fn record_prompt_text(mut self, enabled: bool) -> Self {
        self.record_prompt_text = enabled;
        self
    }

    /// Expose the session control routes for the session this gateway fronts.
    pub fn session_control(mut self, session: Arc<dyn SessionControl>) -> Self {
        self.session = Some(session);
        self
    }

    pub fn router(self) -> Router {
        let state = GatewayState {
            resolver: self.resolver,
            log_sink: self.log_sink,
            claude_hook_sink: self.claude_hook_sink,
            codex_hook_sink: self.codex_hook_sink,
            monitor_status_sink: self.monitor_status_sink,
            policy: self.policy,
            record_prompt_text: self.record_prompt_text,
            // Connect timeout guards against unreachable providers; no overall
            // request timeout, so long-lived streaming responses aren't cut off.
            client: reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(15))
                .build()
                .unwrap_or_default(),
            local_cache: Arc::new(std::sync::Mutex::new(LocalCacheEstimator::default())),
            conversation: Arc::new(std::sync::Mutex::new(HashMap::new())),
            claude_projects: Arc::new(std::sync::Mutex::new(ClaudeProjectTracker::default())),
        };
        let mut app = Router::new()
            .route("/v1/messages", post(handle_messages))
            .route("/v1/models", get(handle_models))
            .route("/v1/chat/completions", post(handle_chat_completions))
            .route(WORKBUDDY_PATH, post(handle_workbuddy))
            .route("/v1/responses", post(handle_responses))
            .route("/v1beta/*path", post(handle_gemini))
            .route("/_agentacle/claude-hook", post(handle_claude_hook))
            .route("/_agentacle/codex-hook", post(handle_codex_hook))
            // Hooks written into an agent's config before the rename keep
            // posting to the old path until the integration is re-applied.
            .route("/_runtimedeck/claude-hook", post(handle_claude_hook))
            .route("/_runtimedeck/codex-hook", post(handle_codex_hook))
            .route("/_monitor/ingest", post(handle_monitor_ingest))
            .with_state(state);
        if let Some(session) = self.session {
            app = app.merge(
                Router::new()
                    .route(
                        agentacle_core::session_link::SESSION_INPUT_PATH,
                        post(session::handle_input),
                    )
                    .route(
                        agentacle_core::session_link::SESSION_SCREEN_PATH,
                        get(session::handle_screen),
                    )
                    .with_state(session),
            );
        }
        app.layer(axum::middleware::from_fn_with_state(
            Arc::new(self.auth),
            auth::guard,
        ))
    }

    /// Bind a loopback listener and serve. Returns the bound address.
    ///
    /// `port = 0` asks the OS for a free port. Only `127.0.0.1` is ever bound.
    pub async fn serve(
        self,
        port: u16,
    ) -> anyhow::Result<(SocketAddr, tokio::task::JoinHandle<()>)> {
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let listener = tokio::net::TcpListener::bind(addr).await?;
        let local_addr = listener.local_addr()?;
        let app = self.router();
        let handle = tokio::spawn(async move {
            if let Err(err) = axum::serve(listener, app).await {
                tracing::error!("gateway server error: {err}");
            }
        });
        Ok((local_addr, handle))
    }
}

/// Build the gateway router with the given resolver and no log sink.
pub fn router(resolver: Arc<dyn RuntimeResolver>) -> Router {
    Gateway::new(resolver).router()
}

/// Bind a loopback listener and serve the gateway with no sinks.
pub async fn serve(
    resolver: Arc<dyn RuntimeResolver>,
    port: u16,
) -> anyhow::Result<(SocketAddr, tokio::task::JoinHandle<()>)> {
    Gateway::new(resolver).serve(port).await
}

const MESSAGES: Endpoint = Endpoint {
    agent_id: "claude",
    path: "/v1/messages",
    sse_errors: false,
};
const CHAT_COMPLETIONS: Endpoint = Endpoint {
    agent_id: "claude",
    path: "/v1/chat/completions",
    sse_errors: false,
};
const RESPONSES: Endpoint = Endpoint {
    agent_id: "codex",
    path: "/v1/responses",
    sse_errors: true,
};
const GEMINI: Endpoint = Endpoint {
    agent_id: "gemini",
    path: "/v1beta",
    sse_errors: true,
};
const WORKBUDDY: Endpoint = Endpoint {
    agent_id: "workbuddy",
    path: WORKBUDDY_PATH,
    sse_errors: false,
};
/// WorkBuddy cannot be given the gateway token: its model list stores one
/// credential per provider, which this route checks itself.
pub(crate) const WORKBUDDY_PATH: &str = "/workbuddy/v1/chat/completions";

fn body_model(body: &Value) -> Option<String> {
    body.get("model")
        .and_then(|value| value.as_str())
        .map(str::to_owned)
}

fn body_wants_stream(body: &Value) -> bool {
    body.get("stream")
        .and_then(|value| value.as_bool())
        .unwrap_or(false)
}

/// Expose the active Claude runtime as an Anthropic-compatible model catalog.
/// Claude Desktop uses this endpoint when model discovery is enabled. The
/// catalog intentionally contains only the model selected by Agentacle, so it
/// cannot reveal provider credentials or models from another runtime.
async fn handle_models(State(state): State<GatewayState>) -> Response {
    let Some(target) = state.resolver.resolve("claude", None).await else {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "Claude runtime is not configured",
        );
    };
    let Some(model) = target.model_name.filter(|model| !model.trim().is_empty()) else {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "Claude runtime has no model configured",
        );
    };
    json_response(
        StatusCode::OK,
        &json!({
            "data": [{
                "type": "model",
                "id": model,
                "display_name": model,
                "created_at": chrono::Utc::now().to_rfc3339(),
            }],
            "has_more": false,
        }),
    )
}

/// Handle `POST /v1/messages` (Anthropic Messages API).
async fn handle_messages(
    State(state): State<GatewayState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let mut ctx = RequestCtx::begin(
        &state,
        MESSAGES,
        &headers,
        &body,
        body_model(&body),
        body_wants_stream(&body),
    );
    let target = match ctx.admit(&body, None).await {
        Ok(target) => target,
        Err(response) => return response,
    };
    let dispatch = Dispatch::Messages {
        client_headers: &headers,
    };
    ctx.forward(target, &body, dispatch).await
}

/// Handle `POST /v1/chat/completions` (OpenAI-compatible Chat Completions API).
async fn handle_chat_completions(
    State(state): State<GatewayState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let mut ctx = RequestCtx::begin(
        &state,
        CHAT_COMPLETIONS,
        &headers,
        &body,
        body_model(&body),
        body_wants_stream(&body),
    );
    let requires_openai =
        "OpenAI-compatible client requests require an OpenAI-compatible provider runtime";
    let target = match ctx.admit(&body, Some(requires_openai)).await {
        Ok(target) => target,
        Err(response) => return response,
    };
    ctx.forward(target, &body, Dispatch::ChatCompletions).await
}

/// Handle `POST /workbuddy/v1/chat/completions`: Chat Completions for
/// WorkBuddy, routed by the provider binding its bearer token names.
async fn handle_workbuddy(
    State(state): State<GatewayState>,
    mut headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let incoming_model = body_model(&body);
    // The local credential must never travel upstream.
    let auth = headers.remove("authorization");
    let token = auth
        .as_ref()
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .filter(|token| !token.is_empty());
    let (Some(token), Some(model)) = (token, incoming_model.as_deref()) else {
        return error_response(StatusCode::UNAUTHORIZED, "WorkBuddy authorization required");
    };
    let Some(target) = state.resolver.resolve_workbuddy(token, model).await else {
        return error_response(StatusCode::UNAUTHORIZED, "WorkBuddy binding unavailable");
    };
    let mut ctx = RequestCtx::begin(
        &state,
        WORKBUDDY,
        &headers,
        &body,
        incoming_model,
        body_wants_stream(&body),
    );
    let requires_openai =
        "OpenAI-compatible client requests require an OpenAI-compatible provider runtime";
    let target = match ctx
        .admit_target(Some(target), &body, Some(requires_openai))
        .await
    {
        Ok(target) => target,
        Err(response) => return response,
    };
    ctx.forward(target, &body, Dispatch::ChatCompletions).await
}

/// Handle `POST /v1/responses` (OpenAI Responses API — used by Codex CLI).
async fn handle_responses(
    State(state): State<GatewayState>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let mut ctx = RequestCtx::begin(
        &state,
        RESPONSES,
        &headers,
        &body,
        body_model(&body),
        body_wants_stream(&body),
    );
    let requires_openai =
        "OpenAI Responses API client requests require an OpenAI-compatible provider runtime";
    let target = match ctx.admit(&body, Some(requires_openai)).await {
        Ok(target) => target,
        Err(response) => return response,
    };
    let has_model = target
        .model_name
        .as_deref()
        .is_some_and(|model| !model.trim().is_empty());
    if !has_model {
        let message =
            "active Codex runtime is missing a model; edit the runtime and choose a model";
        return ctx
            .reject(StatusCode::BAD_REQUEST, message, target.model_name, false)
            .await;
    }
    ctx.forward(target, &body, Dispatch::Responses).await
}

/// Handle `POST /v1beta/*path` (Gemini GenerateContent API — used by Gemini CLI).
///
/// The path encodes the model and action:
/// - `models/{model}:generateContent` → non-streaming
/// - `models/{model}:streamGenerateContent` → streaming (with `?alt=sse`)
///
/// We translate Gemini's native format to OpenAI Chat Completions for
/// OpenAI-compatible providers, then translate the response back.
async fn handle_gemini(
    State(state): State<GatewayState>,
    axum::extract::Path(path): axum::extract::Path<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let Some((path_model, action)) = parse_gemini_path(&path) else {
        return error_response(
            StatusCode::BAD_REQUEST,
            &format!("invalid Gemini API path: {path}"),
        );
    };
    // The model travels in the path, not the body.
    let mut ctx = RequestCtx::begin(
        &state,
        GEMINI,
        &headers,
        &body,
        Some(path_model),
        action == "streamGenerateContent",
    );
    let target = match ctx.admit(&body, None).await {
        Ok(target) => target,
        Err(response) => return response,
    };
    ctx.forward(target, &body, Dispatch::Gemini).await
}

fn json_response(status: StatusCode, body: &Value) -> Response {
    (status, axum::Json(body.clone())).into_response()
}

fn error_response(status: StatusCode, message: &str) -> Response {
    let body = serde_json::json!({
        "type": "error",
        "error": { "type": "gateway_error", "message": message }
    });
    (status, axum::Json(body)).into_response()
}

/// When the Codex CLI sends a streaming request (`stream: true`) and the
/// upstream returns a non-200 error (or fails mid-stream), we MUST still
/// return a valid SSE stream containing `response.error` followed by
/// `data: [DONE]`. Returning a plain JSON error body causes the Codex CLI
/// to report "stream disconnected before completion".
fn streaming_error_response(status: StatusCode, message: &str) -> Response {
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
                "message": message,
                "code": status.as_u16().to_string()
            }
        }
    });
    let sse_payload = format!("event: response.failed\ndata: {error_event}\n\ndata: [DONE]\n\n");
    let stream = futures_util::stream::once(async move {
        Ok::<_, std::io::Error>(bytes::Bytes::from(sse_payload))
    });
    Response::builder()
        .extension(status)
        .status(StatusCode::OK) // Must be 200 so the client reads the SSE stream
        .header("content-type", "text/event-stream")
        .header("cache-control", "no-cache")
        .body(Body::from_stream(stream))
        .unwrap()
}

#[cfg(test)]
#[tokio::test]
async fn only_authenticated_clients_can_resolve_their_own_transcript_id() {
    #[derive(Default)]
    struct Capture(std::sync::Mutex<Vec<(String, Option<String>)>>);
    #[async_trait::async_trait]
    impl RuntimeResolver for Capture {
        async fn resolve(&self, _: &str, _: Option<&str>) -> Option<RuntimeTarget> {
            panic!("missing session context")
        }
        async fn resolve_session(
            &self,
            agent: &str,
            _: Option<&str>,
            id: Option<&str>,
        ) -> Option<RuntimeTarget> {
            self.0
                .lock()
                .unwrap()
                .push((agent.into(), id.map(str::to_owned)));
            None
        }
    }
    let capture = Arc::new(Capture::default());
    let key = generate_token();
    let (addr, server) = Gateway::new(capture.clone())
        .auth_token(key.clone())
        .serve(0)
        .await
        .unwrap();
    let client = reqwest::Client::new();
    let id = uuid::Uuid::new_v4().to_string();
    for (endpoint, header, value) in [
        ("responses", "thread-id", id.as_str()),
        ("messages", "x-claude-code-session-id", id.as_str()),
        ("responses", "thread-id", "../untrusted"),
    ] {
        let request = || {
            client
                .post(format!("http://{addr}/v1/{endpoint}"))
                .header(header, value)
                .json(&json!({"model":"demo","input":[],"messages":[]}))
        };
        assert_eq!(
            request().send().await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            request().bearer_auth(&key).send().await.unwrap().status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
    }
    server.abort();
    assert_eq!(
        *capture.0.lock().unwrap(),
        vec![
            ("codex".into(), Some(id.clone())),
            ("claude".into(), Some(id)),
            ("codex".into(), None),
        ]
    );
}

#[cfg(test)]
#[tokio::test]
async fn workbuddy_routes_and_logs_without_using_claude_or_forwarding_local_auth() {
    struct TestResolver(String);
    #[async_trait::async_trait]
    impl RuntimeResolver for TestResolver {
        async fn resolve(&self, _: &str, _: Option<&str>) -> Option<RuntimeTarget> {
            panic!("unexpected default route");
        }
        async fn resolve_workbuddy(&self, token: &str, model: &str) -> Option<RuntimeTarget> {
            if token != "local" || model != "chat" {
                return None;
            }
            Some(RuntimeTarget {
                identity: RouteIdentity {
                    provider_instance_id: "demo".into(),
                    ..Default::default()
                },
                base_url: self.0.clone(),
                protocol: TargetProtocol::OpenAiCompatible,
                auth_header: "Authorization".into(),
                api_key: Some("upstream".into()),
                model_name: Some(model.into()),
                routes: ModelRoutes::from_roles(
                    &RoleModelMap::from([("@tools".into(), "coder".into())]),
                    &["coder".into()],
                ),
                extra_headers: vec![],
                supports_responses_api: false,
            })
        }
    }
    #[derive(Default)]
    struct Sink(std::sync::Mutex<Vec<RequestOutcome>>, tokio::sync::Notify);
    #[async_trait::async_trait]
    impl RequestLogSink for Sink {
        async fn record(&self, outcome: RequestOutcome) {
            self.0.lock().unwrap().push(outcome);
        }
        async fn record_with_id(&self, outcome: RequestOutcome) -> Option<String> {
            self.record(outcome).await;
            Some("stream".into())
        }
        async fn update_tokens(&self, _: &str, usage: TokenUsage) {
            self.0.lock().unwrap().last_mut().unwrap().usage = Some(usage);
            self.1.notify_one();
        }
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let resolver = TestResolver(format!("http://{}/v1", listener.local_addr().unwrap()));
    let upstream = Router::new().route("/v1/chat/completions", post(
        |headers: HeaderMap, Json(body): Json<Value>| async move {
            assert!(headers["authorization"] == "Bearer upstream");
            assert_eq!(body["model"], "coder");
            if body["stream"] == true {
                if body["stream_options"]["include_usage"] == true {
                    return error_response(StatusCode::BAD_REQUEST, "unsupported stream_options");
                }
                return Response::builder().header("content-type","text/event-stream")
                    .body(axum::body::Body::from("data: {\"usage\":{\"prompt_tokens\":9,\"completion_tokens\":3}}\n\ndata: [DONE]\n\n")).unwrap();
            }
            Json(json!({"choices":[],"usage":{"prompt_tokens":5,"completion_tokens":2}})).into_response()
        }
    ));
    let server = tokio::spawn(async move { axum::serve(listener, upstream).await.unwrap() });
    let logs = Arc::new(Sink::default());
    let (addr, gateway) = Gateway::new(Arc::new(resolver))
        .log_sink(logs.clone())
        .serve(0)
        .await
        .unwrap();
    for (token, status) in [("invalid", 401), ("local", 200)] {
        let response = reqwest::Client::new()
            .post(format!("http://{addr}/workbuddy/v1/chat/completions"))
            .bearer_auth(token)
            .json(&json!({"model":"chat","tools":[{}],"messages":[]}))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), status);
    }
    let response = reqwest::Client::new()
        .post(format!("http://{addr}/workbuddy/v1/chat/completions"))
        .bearer_auth("local")
        .json(
            &json!({"model":"chat","tools":[{}],"messages":[],"stream":true,
            "metadata":{"sessionId":"client-session"}}),
        )
        .send()
        .await
        .unwrap();
    assert!(response.text().await.unwrap().contains("[DONE]"));
    tokio::time::timeout(std::time::Duration::from_secs(3), logs.1.notified())
        .await
        .unwrap();
    server.abort();
    gateway.abort();
    let outcomes = logs.0.lock().unwrap();
    assert_eq!(outcomes.len(), 2);
    let stream = outcomes[1].usage.as_ref().unwrap();
    assert_eq!(stream.input_tokens, Some(9));
    let streamed = stream.trace.as_ref().unwrap();
    assert_eq!(streamed.identity, "session");
    assert!(streamed.first_chunk_ms.is_some());
    assert!(streamed.completed_ms >= streamed.first_chunk_ms);
    assert!(streamed.option_retry);
    assert_eq!(outcomes[0].agent_id.as_deref(), Some("workbuddy"));
    let trace = outcomes[0].usage.as_ref().unwrap().trace.as_ref().unwrap();
    assert_eq!(trace.identity, "independent");
    assert_eq!(trace.requested_model.as_deref(), Some("chat"));
    assert_eq!(trace.initial_model.as_deref(), Some("coder"));
    assert!(trace.completed_ms.is_some());
    assert_eq!(outcomes[0].model_name.as_deref(), Some("coder"));
    assert_eq!(
        outcomes[0].route.as_ref().unwrap().provider_instance_id,
        "demo"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn claude_hook(event_name: &str, session_id: &str, cwd: &std::path::Path) -> ClaudeHookEvent {
        ClaudeHookEvent {
            event_name: event_name.into(),
            session_id: session_id.into(),
            cwd: cwd.to_string_lossy().to_string(),
            tool_name: None,
            notification_type: None,
        }
    }

    #[test]
    fn claude_project_tracker_correlates_interleaved_sessions_in_request_order() {
        let temp = tempfile::tempdir().unwrap();
        let alpha = temp.path().join("alpha");
        let beta = temp.path().join("beta");
        std::fs::create_dir_all(alpha.join(".git")).unwrap();
        std::fs::create_dir_all(beta.join(".git")).unwrap();
        let mut tracker = ClaudeProjectTracker::default();

        tracker.observe(&claude_hook("PermissionRequest", "alpha-session", &alpha));
        assert!(tracker.take().is_none());

        tracker.observe(&claude_hook("UserPromptSubmit", "alpha-session", &alpha));
        tracker.observe(&claude_hook("UserPromptSubmit", "beta-session", &beta));

        let beta_context = tracker.take().unwrap();
        assert_eq!(beta_context.name.as_deref(), Some("beta"));
        assert_eq!(beta_context.session_id.as_deref(), Some("beta-session"));
        let alpha_context = tracker.take().unwrap();
        assert_eq!(alpha_context.name.as_deref(), Some("alpha"));
        assert_eq!(alpha_context.session_id.as_deref(), Some("alpha-session"));
    }

    #[test]
    fn claude_project_tracker_deduplicates_parallel_tool_hooks() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("agentacle");
        std::fs::create_dir_all(project.join(".git")).unwrap();
        let mut tracker = ClaudeProjectTracker::default();

        tracker.observe(&claude_hook("PostToolUse", "session-1", &project));
        tracker.observe(&claude_hook("PostToolUse", "session-1", &project));

        assert_eq!(tracker.pending.len(), 1);
        assert_eq!(tracker.take().unwrap().name.as_deref(), Some("agentacle"));
    }

    #[test]
    fn explicit_project_context_wins_while_hook_supplies_real_session() {
        let explicit = ProjectContext {
            id: Some("explicit-id".into()),
            name: Some("explicit-name".into()),
            path: Some("explicit-path".into()),
            session_id: None,
        };
        let hook = ProjectContext {
            id: Some("hook-id".into()),
            name: Some("hook-name".into()),
            path: Some("hook-path".into()),
            session_id: Some("claude-session".into()),
        };

        let merged = merge_project_context(explicit, hook);

        assert_eq!(merged.id.as_deref(), Some("explicit-id"));
        assert_eq!(merged.name.as_deref(), Some("explicit-name"));
        assert_eq!(merged.path.as_deref(), Some("explicit-path"));
        assert_eq!(merged.session_id.as_deref(), Some("claude-session"));
    }

    #[test]
    fn claude_hook_input_ignores_command_content() {
        let input: ClaudeHookInput = serde_json::from_value(serde_json::json!({
            "hook_event_name": "PermissionRequest",
            "session_id": "session-1",
            "cwd": "C:/work/repo",
            "tool_name": "Bash",
            "tool_input": {
                "command": "secret command that must not be retained"
            }
        }))
        .unwrap();

        assert_eq!(input.hook_event_name, "PermissionRequest");
        assert_eq!(input.tool_name.as_deref(), Some("Bash"));
    }

    #[test]
    fn anthropic_messages_uses_one_version_segment() {
        for base in ["https://proxy", "https://proxy/v1", "https://proxy/v1/"] {
            assert_eq!(
                super::forward::anthropic_messages_url(base),
                "https://proxy/v1/messages"
            );
        }
        assert_eq!(
            super::forward::anthropic_messages_url("https://proxy/anthropic/v1/"),
            "https://proxy/anthropic/v1/messages"
        );
    }

    #[test]
    fn join_url_avoids_double_slash() {
        assert_eq!(
            join_url("https://api.deepseek.com/v1/", "/chat/completions"),
            "https://api.deepseek.com/v1/chat/completions"
        );
        assert_eq!(
            join_url("https://api.deepseek.com/v1", "/chat/completions"),
            "https://api.deepseek.com/v1/chat/completions"
        );
    }

    #[test]
    fn extracts_openai_compatible_cached_tokens() {
        let body = serde_json::json!({
            "usage": {
                "prompt_tokens": 100,
                "completion_tokens": 20,
                "prompt_tokens_details": {
                    "cached_tokens": 64,
                    "cache_creation_tokens": 12
                }
            }
        });

        let usage = extract_openai_usage(&body).unwrap();

        assert_eq!(usage.input_tokens, Some(100));
        assert_eq!(usage.output_tokens, Some(20));
        assert_eq!(usage.cache_creation_input_tokens, Some(12));
        assert_eq!(usage.cache_read_input_tokens, Some(64));
    }

    #[test]
    fn does_not_infer_cache_writes_from_uncached_prompt_tokens() {
        let body = serde_json::json!({
            "usage": {
                "prompt_tokens": 100,
                "completion_tokens": 20,
                "prompt_tokens_details": {
                    "cached_tokens": 64
                }
            }
        });

        let usage = extract_openai_usage(&body).unwrap();

        assert_eq!(usage.input_tokens, Some(100));
        assert_eq!(usage.output_tokens, Some(20));
        assert_eq!(usage.cache_creation_input_tokens, None);
        assert_eq!(usage.cache_read_input_tokens, Some(64));
    }

    #[test]
    fn extracts_deepseek_prompt_cache_hit_and_miss_tokens() {
        let body = serde_json::json!({
            "usage": {
                "prompt_tokens": 100,
                "completion_tokens": 20,
                "prompt_cache_hit_tokens": 70,
                "prompt_cache_miss_tokens": 30
            }
        });

        let usage = extract_openai_usage(&body).unwrap();

        assert_eq!(usage.input_tokens, Some(100));
        assert_eq!(usage.output_tokens, Some(20));
        assert_eq!(usage.cache_creation_input_tokens, None);
        assert_eq!(usage.cache_read_input_tokens, Some(70));
    }

    #[test]
    fn leaves_cache_metrics_empty_when_provider_has_no_cache_fields() {
        let usage = normalize_provider_usage(TokenUsage {
            input_tokens: Some(120),
            output_tokens: Some(10),
            ..Default::default()
        });

        assert_eq!(usage.input_tokens, Some(120));
        assert_eq!(usage.output_tokens, Some(10));
        assert_eq!(usage.cache_creation_input_tokens, None);
        assert_eq!(usage.cache_read_input_tokens, None);
        assert_eq!(usage.cache_creation_count, None);
        assert_eq!(usage.cache_hit_count, None);
        assert_eq!(usage.cache_source, None);
    }

    #[test]
    fn adds_provider_cache_counts_when_provider_reports_cache_fields() {
        let usage = normalize_provider_usage(TokenUsage {
            input_tokens: Some(120),
            output_tokens: Some(10),
            cache_creation_input_tokens: Some(0),
            cache_read_input_tokens: Some(96),
            ..Default::default()
        });

        assert_eq!(usage.cache_creation_count, Some(0));
        assert_eq!(usage.cache_hit_count, Some(1));
        assert_eq!(usage.cache_source.as_deref(), Some("provider"));
    }

    #[test]
    fn local_cache_estimate_matches_stable_prefix_without_raw_persistence() {
        let mut estimator = LocalCacheEstimator::default();
        let first = LocalCacheSnapshot {
            segments: cacheable_prefix_segments(&serde_json::json!({
                "system": "You are a coding assistant.",
                "messages": [
                    { "role": "user", "content": "Analyze this large stable file." },
                    { "role": "assistant", "content": "Initial analysis." }
                ]
            })),
        };
        estimator.record("qwen", first);

        let second = LocalCacheSnapshot {
            segments: cacheable_prefix_segments(&serde_json::json!({
                "system": "You are a coding assistant.",
                "messages": [
                    { "role": "user", "content": "Analyze this large stable file." },
                    { "role": "assistant", "content": "Initial analysis." },
                    { "role": "user", "content": "Now summarize the important parts." }
                ]
            })),
        };
        let estimate = estimator.estimate("qwen", &second);

        assert!(estimate.eligible_tokens > 0);
        assert!(estimate.reused_tokens > 0);
        assert!(estimate.new_tokens > 0);
        assert_eq!(
            estimate.eligible_tokens,
            estimate.reused_tokens + estimate.new_tokens
        );
    }

    #[test]
    fn local_cache_estimator_bounds_project_and_provider_scopes() {
        let mut estimator = LocalCacheEstimator::default();
        let snapshot = LocalCacheSnapshot {
            segments: vec![local_segment("stable")],
        };
        for scope in 0..=LocalCacheEstimator::MAX_SCOPES {
            estimator.record(&format!("scope-{scope}"), snapshot.clone());
        }
        assert_eq!(estimator.by_scope.len(), LocalCacheEstimator::MAX_SCOPES);
        for _ in 0..LocalCacheEstimator::MAX_HISTORY_PER_SCOPE {
            estimator.record("bounded", snapshot.clone());
        }
        assert_eq!(
            estimator.by_scope["bounded"].len(),
            LocalCacheEstimator::MAX_HISTORY_PER_SCOPE
        );
    }

    #[test]
    fn estimates_input_breakdown_without_persisting_raw_content() {
        let body = serde_json::json!({
            "system": "You are a coding assistant.",
            "tools": [
                {
                    "name": "read_file",
                    "description": "Read a file",
                    "input_schema": { "type": "object", "properties": { "path": { "type": "string" } } }
                }
            ],
            "messages": [
                { "role": "user", "content": "Please inspect the project." },
                {
                    "role": "user",
                    "content": [
                        {
                            "type": "tool_result",
                            "tool_use_id": "1",
                            "content": "large command output from a tool"
                        },
                        { "type": "text", "text": "Now summarize it." }
                    ]
                }
            ],
            "max_tokens": 1024
        });

        let breakdown = estimate_input_breakdown(&body);

        assert!(breakdown.message_tokens > 0);
        assert!(breakdown.tool_definition_tokens > 0);
        assert!(breakdown.tool_result_tokens > 0);
        assert!(breakdown.other_tokens > 0);
    }

    // ── resolve_role ──

    #[test]
    fn estimates_responses_input_breakdown_for_codex_requests() {
        let body = serde_json::json!({
            "model": "gpt-5",
            "instructions": "You are a coding assistant.",
            "tools": [
                {
                    "type": "function",
                    "name": "shell",
                    "description": "Run a command",
                    "parameters": { "type": "object" }
                }
            ],
            "input": [
                {
                    "role": "user",
                    "content": [
                        { "type": "input_text", "text": "Inspect the code and fix token analytics." }
                    ]
                },
                {
                    "type": "function_call_output",
                    "call_id": "call_1",
                    "output": "large command output from rg and tests"
                }
            ],
            "stream": true
        });

        let breakdown = estimate_input_breakdown(&body);
        let usage = attach_input_breakdown_estimate(TokenUsage::default(), breakdown.clone());

        assert!(breakdown.message_tokens > 0);
        assert!(breakdown.tool_definition_tokens > 0);
        assert!(breakdown.tool_result_tokens > 0);
        assert_eq!(
            usage.input_breakdown_source.as_deref(),
            Some("request-structure:v1")
        );
        assert_eq!(usage.input_tokens, None);
        assert_eq!(usage.usage_source.as_deref(), Some("estimated"));
    }

    #[test]
    fn extracts_explicit_project_context_without_inspecting_prompt_text() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-agentacle-project-path",
            axum::http::HeaderValue::from_static("C:\\work\\agentacle"),
        );
        let body = serde_json::json!({
            "metadata": {
                "agentacle": { "projectId": "repo-1" }
            },
            "input": "mentions another-project but must not affect attribution"
        });

        let project = extract_project_context(&headers, &body);
        assert_eq!(project.id.as_deref(), Some("repo-1"));
        assert_eq!(project.name.as_deref(), Some("agentacle"));
        assert_eq!(project.path.as_deref(), Some("C:\\work\\agentacle"));
    }

    #[test]
    fn project_context_still_reads_the_pre_rename_names() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-runtimedeck-project-path",
            axum::http::HeaderValue::from_static("/work/site"),
        );
        let body = serde_json::json!({
            "metadata": { "runtimedeck": { "projectId": "repo-2" } }
        });

        let project = extract_project_context(&headers, &body);
        assert_eq!(project.id.as_deref(), Some("repo-2"));
        assert_eq!(project.path.as_deref(), Some("/work/site"));
    }

    #[test]
    fn local_cache_estimate_tracks_responses_input_prefix() {
        let mut estimator = LocalCacheEstimator::default();
        let first = LocalCacheSnapshot {
            segments: cacheable_prefix_segments(&serde_json::json!({
                "instructions": "You are a coding assistant.",
                "input": [
                    {
                        "role": "user",
                        "content": [
                            { "type": "input_text", "text": "Read the stable project context first." }
                        ]
                    }
                ]
            })),
        };
        estimator.record("gpt-5", first);

        let second = LocalCacheSnapshot {
            segments: cacheable_prefix_segments(&serde_json::json!({
                "instructions": "You are a coding assistant.",
                "input": [
                    {
                        "role": "user",
                        "content": [
                            { "type": "input_text", "text": "Read the stable project context first." }
                        ]
                    },
                    {
                        "role": "user",
                        "content": [
                            { "type": "input_text", "text": "Now fix the missing Codex token analytics." }
                        ]
                    }
                ]
            })),
        };
        let estimate = estimator.estimate("gpt-5", &second);

        assert!(estimate.eligible_tokens > 0);
        assert!(estimate.reused_tokens > 0);
        assert!(estimate.new_tokens > 0);
    }

    #[test]
    fn extracts_activity_hint_from_metadata_summary() {
        let body = serde_json::json!({
            "metadata": {
                "summary": "Optimize the logs page styling"
            },
            "messages": [
                { "role": "user", "content": "Fallback text" }
            ]
        });

        assert_eq!(
            extract_activity_hint(&body).as_deref(),
            Some("Optimize the logs page styling")
        );
    }

    #[test]
    fn extracts_explicit_activity_id_from_metadata_aliases() {
        let body = serde_json::json!({
            "metadata": {
                "windowId": "window-123"
            },
            "messages": [
                { "role": "user", "content": "Start" }
            ]
        });

        assert_eq!(explicit_activity_id(&body).as_deref(), Some("window-123"));
    }

    #[test]
    fn extracts_activity_hint_from_latest_user_text_block() {
        let body = serde_json::json!({
            "messages": [
                { "role": "user", "content": "Old task" },
                {
                    "role": "user",
                    "content": [
                        {
                            "type": "tool_result",
                            "content": "large command output"
                        },
                        {
                            "type": "text",
                            "text": "Fix the activity usage grouping"
                        }
                    ]
                }
            ]
        });

        assert_eq!(
            extract_activity_hint(&body).as_deref(),
            Some("Fix the activity usage grouping")
        );
    }

    #[test]
    fn conversation_tracker_keeps_context_when_message_count_shrinks() {
        let mut tracker = ConversationTracker::new();
        let first = serde_json::json!({
            "messages": [
                { "role": "user", "content": "事项消耗和请求日志 的默认时间查询条件为查询今天数据" },
                { "role": "assistant", "content": "Ok" },
                { "role": "user", "content": "Continue" },
                { "role": "assistant", "content": "Ok" },
                { "role": "user", "content": "More" }
            ]
        });
        let first_hint = tracker.observe(&first, Some("Implement logs"));

        let second = serde_json::json!({
            "messages": [
                { "role": "user", "content": "<session> 优化：1、事项消耗和请求日志 的默认时间查询条件为查询今天数据" },
                { "role": "assistant", "content": "Ok" },
                { "role": "user", "content": "继续优化" }
            ]
        });
        let second_hint = tracker.observe(&second, Some("Validate logs"));
        assert_eq!(first_hint.id, second_hint.id);
        assert_eq!(
            first_hint.name,
            "事项消耗和请求日志 的默认时间查询条件为查询今天数据"
        );
        assert_eq!(
            second_hint.name,
            "事项消耗和请求日志 的默认时间查询条件为查询今天数据"
        );
    }

    #[test]
    fn reads_the_conversation_id_each_agent_states_for_itself() {
        let id = "b29c7052-874c-4f86-8e11-f93abbc7ad81";
        let mut headers = HeaderMap::new();
        let none = json!({});

        // Claude Code: a header, or `metadata.user_id` in either format.
        headers.insert("x-claude-code-session-id", id.parse().unwrap());
        assert_eq!(
            agent_session_id("claude", &headers, &none).as_deref(),
            Some(id)
        );
        let empty = HeaderMap::new();
        let current = json!({"metadata": {"user_id":
            format!(r#"{{"device_id":"d","account_uuid":"a","session_id":"{id}"}}"#)}});
        assert_eq!(
            agent_session_id("claude", &empty, &current).as_deref(),
            Some(id)
        );
        let legacy = json!({"metadata": {"user_id": format!("user_abc_account_def_session_{id}")}});
        assert_eq!(
            agent_session_id("claude", &empty, &legacy).as_deref(),
            Some(id)
        );

        // Codex: the thread header (current or older spelling), or the
        // prompt cache key.
        for name in ["thread-id", "session-id", "session_id"] {
            let mut codex = HeaderMap::new();
            codex.insert(name, id.parse().unwrap());
            assert_eq!(
                agent_session_id("codex", &codex, &none).as_deref(),
                Some(id)
            );
        }
        let keyed = json!({"prompt_cache_key": id});
        assert_eq!(
            agent_session_id("codex", &empty, &keyed).as_deref(),
            Some(id)
        );

        // Anything that is not a transcript id is ignored, as are agents
        // that do not state one.
        let odd = json!({"prompt_cache_key": "not-a-session"});
        assert_eq!(agent_session_id("codex", &empty, &odd), None);
        assert_eq!(agent_session_id("gemini", &headers, &current), None);
        assert_eq!(agent_session_id("claude", &empty, &none), None);
    }

    #[test]
    fn context_estimates_are_isolated_by_provider_and_project() {
        let make = |provider: &str, project: &str| ConversationHint {
            trace: Default::default(),
            route: Some(RouteIdentity {
                provider_instance_id: provider.into(),
                ..Default::default()
            }),
            id: "window".into(),
            name: "window".into(),
            turn_id: "turn".into(),
            turn_index: 1,
            turn_name: "task".into(),
            project: ProjectContext {
                id: Some(project.into()),
                ..Default::default()
            },
        };
        let first = local_cache_scope(&make("provider-a", "repo-a"), "model");
        assert_eq!(
            first,
            local_cache_scope(&make("provider-a", "repo-a"), "model")
        );
        assert_ne!(
            first,
            local_cache_scope(&make("provider-a", "repo-b"), "model")
        );
        assert_ne!(
            first,
            local_cache_scope(&make("provider-b", "repo-a"), "model")
        );
        assert_ne!(
            first,
            local_cache_scope(&make("provider-a", "repo-a"), "other")
        );
    }

    #[test]
    fn conversation_tracker_honors_explicit_metadata_reset() {
        let mut tracker = ConversationTracker::new();
        let first = serde_json::json!({
            "messages": [
                { "role": "user", "content": "Start" }
            ]
        });
        let first_hint = tracker.observe(&first, Some("Start task"));

        let reset = serde_json::json!({
            "metadata": {
                "conversationReset": true
            },
            "messages": [
                { "role": "user", "content": "Reset task" }
            ]
        });
        let reset_hint = tracker.observe(&reset, Some("Reset task"));
        assert_ne!(first_hint.id, reset_hint.id);
        assert_eq!(reset_hint.name, "Reset task");
    }

    #[test]
    fn conversation_tracker_uses_initial_activity_as_conversation_name() {
        let mut tracker = ConversationTracker::new();
        let body = serde_json::json!({
            "messages": [
                { "role": "user", "content": "Implement one thing" }
            ]
        });

        let first_hint = tracker.observe(&body, Some("Implement one thing"));
        let second_hint = tracker.observe(&body, Some("Implement a more detailed thing"));

        assert_eq!(first_hint.id, second_hint.id);
        assert_eq!(first_hint.name, "Implement one thing");
        assert_eq!(second_hint.name, "Implement one thing");
    }

    #[test]
    fn conversation_tracker_splits_a_new_claude_ide_window_without_metadata() {
        let mut tracker = ConversationTracker::new();
        let first_window = serde_json::json!({
            "messages": [{ "role": "user", "content": "Refactor the account module" }]
        });
        let first_hint = tracker.observe(&first_window, None);

        let second_window = serde_json::json!({
            "messages": [{ "role": "user", "content": "Design the log export feature" }]
        });
        let second_hint = tracker.observe(&second_window, None);

        assert_ne!(first_hint.id, second_hint.id);
        assert_eq!(second_hint.name, "Design the log export feature");
        assert_eq!(second_hint.turn_index, 1);
        assert_eq!(second_hint.turn_name, "Design the log export feature");
    }

    #[test]
    fn conversation_tracker_starts_a_new_turn_for_each_new_user_message() {
        let mut tracker = ConversationTracker::new();
        let first = serde_json::json!({
            "messages": [{ "role": "user", "content": "Implement matter usage" }]
        });
        let first_hint = tracker.observe(&first, None);
        let second = serde_json::json!({
            "messages": [
                { "role": "user", "content": "Implement matter usage" },
                { "role": "assistant", "content": "Done" },
                { "role": "user", "content": "Add conversation turns" }
            ]
        });
        let second_hint = tracker.observe(&second, None);

        assert_eq!(first_hint.id, second_hint.id);
        assert_eq!(first_hint.turn_index, 1);
        assert_eq!(first_hint.turn_name, "Implement matter usage");
        assert_eq!(second_hint.turn_index, 2);
        assert_eq!(second_hint.turn_name, "Add conversation turns");
        assert_ne!(first_hint.turn_id, second_hint.turn_id);
    }

    #[test]
    fn conversation_tracker_keeps_tool_result_requests_in_the_current_turn() {
        let mut tracker = ConversationTracker::new();
        let initial = serde_json::json!({
            "messages": [{ "role": "user", "content": "Run the tests" }]
        });
        let initial_hint = tracker.observe(&initial, None);
        let tool_result = serde_json::json!({
            "messages": [
                { "role": "user", "content": "Run the tests" },
                { "role": "assistant", "content": [{ "type": "tool_use", "name": "shell" }] },
                { "role": "user", "content": [{ "type": "tool_result", "content": "all tests passed" }] }
            ]
        });
        let result_hint = tracker.observe(&tool_result, None);

        assert_eq!(initial_hint.turn_id, result_hint.turn_id);
        assert_eq!(result_hint.turn_index, 1);
        assert_eq!(result_hint.turn_name, "Run the tests");
    }

    #[test]
    fn conversation_tracker_does_not_create_a_turn_when_context_is_compacted() {
        let mut tracker = ConversationTracker::new();
        let full = serde_json::json!({
            "messages": [
                { "role": "user", "content": "Earlier request" },
                { "role": "assistant", "content": "Done" },
                { "role": "user", "content": "Current request" }
            ]
        });
        let full_hint = tracker.observe(&full, None);
        let compacted = serde_json::json!({
            "messages": [{ "role": "user", "content": "Current request" }]
        });
        let compacted_hint = tracker.observe(&compacted, None);

        assert_eq!(full_hint.turn_id, compacted_hint.turn_id);
        assert_eq!(compacted_hint.turn_name, "Current request");
    }

    #[test]
    fn conversation_title_strips_session_prefixes() {
        assert_eq!(
            clean_conversation_title(
                "<session> 优化：1、事项消耗和请求日志 的默认时间查询条件为查询今天数据"
            ),
            "事项消耗和请求日志 的默认时间查询条件为查询今天数据"
        );
    }

    #[test]
    fn conversation_tracker_keeps_explicit_conversation_name_only() {
        let mut tracker = ConversationTracker::new();
        let body = serde_json::json!({
            "metadata": {
                "conversation_id": "window-1",
                "conversation_name": "Runtime settings window"
            },
            "messages": [
                { "role": "user", "content": "Start" }
            ]
        });
        let first_hint = tracker.observe(&body, Some("Start task"));

        let follow_up = serde_json::json!({
            "metadata": {
                "conversation_id": "window-1"
            },
            "messages": [
                { "role": "user", "content": "Follow up" }
            ]
        });
        let second_hint = tracker.observe(&follow_up, Some("Different task"));

        assert_eq!(first_hint.id, "window-1");
        assert_eq!(second_hint.id, "window-1");
        assert_eq!(first_hint.name, "Runtime settings window");
        assert_eq!(second_hint.name, "Runtime settings window");
    }

    #[test]
    fn conversation_tracker_splits_when_a_long_transcript_is_replaced_by_a_new_root() {
        let mut tracker = ConversationTracker::new();
        let long = serde_json::json!({
            "messages": [
                { "role": "user", "content": "Task 1" },
                { "role": "assistant", "content": "Ok" },
                { "role": "user", "content": "Task 2" },
                { "role": "assistant", "content": "Ok" },
                { "role": "user", "content": "Task 3" },
                { "role": "assistant", "content": "Ok" },
                { "role": "user", "content": "Task 4" },
                { "role": "assistant", "content": "Ok" },
                { "role": "user", "content": "Task 5" },
            ]
        });
        let first_hint = tracker.observe(&long, Some("Long conversation"));

        // Claude IDE opens a new window as a fresh one-message transcript and
        // does not provide explicit conversation metadata.
        let new_window = serde_json::json!({
            "messages": [
                { "role": "user", "content": "New task" },
            ]
        });
        let new_window_hint = tracker.observe(&new_window, Some("New task"));

        assert_ne!(first_hint.id, new_window_hint.id);
        assert_eq!(new_window_hint.name, "New task");
    }

    #[test]
    fn conversation_tracker_splits_new_root_even_when_system_prompt_changes() {
        let mut tracker = ConversationTracker::new();
        let first = serde_json::json!({
            "system": "You are a coding assistant with CLAUDE.md v1. Session: abc123",
            "messages": [
                { "role": "user", "content": "Implement feature X" },
            ]
        });
        let first_hint = tracker.observe(&first, Some("Implement feature X"));

        let second = serde_json::json!({
            "system": "You are a coding assistant with CLAUDE.md v1. Session: xyz789",
            "messages": [
                { "role": "user", "content": "Implement feature Y" },
            ]
        });
        let second_hint = tracker.observe(&second, Some("Implement feature Y"));

        assert_ne!(first_hint.id, second_hint.id);
        assert_eq!(second_hint.name, "Implement feature Y");
    }

    #[test]
    fn conversation_tracker_keeps_same_conversation_when_system_prompt_is_identical() {
        let mut tracker = ConversationTracker::new();
        let first = serde_json::json!({
            "system": "You are a coding assistant. Session: stable-123",
            "messages": [
                { "role": "user", "content": "First task" },
            ]
        });
        let first_hint = tracker.observe(&first, Some("First task"));

        let second = serde_json::json!({
            "system": "You are a coding assistant. Session: stable-123",
            "messages": [
                { "role": "user", "content": "First task" },
                { "role": "assistant", "content": "Ok" },
                { "role": "user", "content": "Follow up" },
            ]
        });
        let second_hint = tracker.observe(&second, Some("Follow up"));

        assert_eq!(first_hint.id, second_hint.id);
    }

    #[test]
    fn request_purpose_marks_initial_user_request_as_analysis() {
        let body = serde_json::json!({
            "messages": [{ "role": "user", "content": "Optimize activity usage details" }]
        });

        assert_eq!(
            classify_request_purpose(&body),
            RequestIntent {
                kind: "analyze",
                target: None,
            }
        );
        assert_eq!(
            request_purpose_activity_name(&body, Some("Optimize activity usage details")),
            Some("__agt_request_intent_v2__:analyze|".into())
        );
    }

    #[test]
    fn request_purpose_identifies_test_result_processing() {
        let body = serde_json::json!({
            "messages": [
                { "role": "user", "content": "Optimize activity usage details" },
                {
                    "role": "assistant",
                    "content": [{
                        "type": "tool_use",
                        "id": "tool-1",
                        "name": "shell_command",
                        "input": { "command": "cargo test -p agentacle-store activity_usage" }
                    }]
                },
                {
                    "role": "user",
                    "content": [{
                        "type": "tool_result",
                        "tool_use_id": "tool-1",
                        "content": "test result: ok"
                    }]
                }
            ]
        });

        assert_eq!(
            classify_request_purpose(&body),
            RequestIntent {
                kind: "test_result",
                target: Some("cargo test".into()),
            }
        );
    }

    #[test]
    fn request_purpose_identifies_file_read_result_processing() {
        let body = serde_json::json!({
            "input": [
                { "role": "user", "content": "Inspect the logs page" },
                {
                    "type": "function_call",
                    "name": "read_file",
                    "arguments": { "path": "logs-page.tsx" }
                },
                {
                    "type": "function_call_output",
                    "call_id": "call-1",
                    "output": "file contents"
                }
            ]
        });

        assert_eq!(
            classify_request_purpose(&body),
            RequestIntent {
                kind: "file_result",
                target: Some("logs-page.tsx".into()),
            }
        );
    }

    #[test]
    fn request_purpose_extracts_target_from_wrapped_search() {
        let body = serde_json::json!({
            "input": [
                { "role": "user", "content": "Inspect activity usage" },
                {
                    "type": "function_call",
                    "name": "functions.exec",
                    "arguments": "rg -n requestPurposeDescription apps/desktop/src/components/logs/logs-page.tsx"
                },
                {
                    "type": "function_call_output",
                    "call_id": "call-1",
                    "output": "search results"
                }
            ]
        });

        assert_eq!(
            classify_request_purpose(&body),
            RequestIntent {
                kind: "search_result",
                target: Some("requestPurposeDescription".into()),
            }
        );
    }

    #[test]
    fn request_purpose_extracts_file_from_wrapped_patch() {
        let body = serde_json::json!({
            "input": [
                { "role": "user", "content": "Improve detail intents" },
                {
                    "type": "function_call",
                    "name": "functions.exec",
                    "arguments": "apply_patch *** Begin Patch\n*** Update File: apps/desktop/src/components/logs/logs-page.tsx\n"
                },
                {
                    "type": "function_call_output",
                    "call_id": "call-1",
                    "output": "patch applied"
                }
            ]
        });

        assert_eq!(
            classify_request_purpose(&body),
            RequestIntent {
                kind: "change_result",
                target: Some("apps/desktop/src/components/logs/logs-page.tsx".into()),
            }
        );
    }

    #[test]
    fn request_purpose_ignores_tool_results_from_earlier_turns() {
        let body = serde_json::json!({
            "messages": [
                { "role": "user", "content": "Inspect the logs page" },
                {
                    "role": "assistant",
                    "content": [{
                        "type": "tool_use",
                        "id": "tool-1",
                        "name": "read_file",
                        "input": { "path": "logs-page.tsx" }
                    }]
                },
                {
                    "role": "user",
                    "content": [{
                        "type": "tool_result",
                        "tool_use_id": "tool-1",
                        "content": "file contents"
                    }]
                },
                { "role": "assistant", "content": "The page has been inspected." },
                { "role": "user", "content": "Now optimize the detail descriptions" }
            ]
        });

        assert_eq!(
            classify_request_purpose(&body),
            RequestIntent {
                kind: "analyze",
                target: None,
            }
        );
    }

    #[test]
    fn activity_hint_skips_system_reminder_blocks() {
        let body = serde_json::json!({
            "messages": [
                {
                    "role": "user",
                    "content": [
                        {
                            "type": "text",
                            "text": "<system-reminder>\nContext window protection: ...\n</system-reminder>"
                        },
                        {
                            "type": "text",
                            "text": "Optimize the settings page layout"
                        }
                    ]
                }
            ]
        });

        assert_eq!(
            extract_activity_hint(&body).as_deref(),
            Some("Optimize the settings page layout")
        );
    }

    #[test]
    fn activity_hint_skips_ide_opened_file_blocks() {
        let body = serde_json::json!({
            "messages": [
                {
                    "role": "user",
                    "content": [
                        {
                            "type": "text",
                            "text": "<ide_opened_file>\nFiles that are currently open: CLAUDE.md\n</ide_opened_file>"
                        },
                        {
                            "type": "text",
                            "text": "Fix the activity usage grouping"
                        }
                    ]
                }
            ]
        });

        assert_eq!(
            extract_activity_hint(&body).as_deref(),
            Some("Fix the activity usage grouping")
        );
    }

    #[test]
    fn clean_activity_hint_uses_char_count_not_byte_count() {
        // "好" is 3 bytes but 1 char — should be filtered out (< 4 chars)
        assert_eq!(clean_activity_hint("好"), None);
        // "优化设置" is 12 bytes, 4 chars — should pass
        assert!(clean_activity_hint("优化设置").is_some());
        // "abc" is 3 bytes, 3 chars — should be filtered out
        assert_eq!(clean_activity_hint("abc"), None);
        // "abcd" is 4 bytes, 4 chars — should pass
        assert!(clean_activity_hint("abcd").is_some());
    }

    #[test]
    fn resolve_role_falls_back_to_primary_for_unknown_model() {
        let role_models: RoleModelMap = [
            ("sonnet".into(), "sonnet-model".into()),
            ("haiku".into(), "haiku-model".into()),
        ]
        .into();
        assert_eq!(
            resolve_role(Some("gpt-5"), &role_models, "sonnet"),
            "sonnet"
        );
    }

    #[test]
    fn primary_role_for_codex_is_default() {
        assert_eq!(primary_role_for_agent("codex"), "default");
        assert_eq!(primary_role_for_agent("claude"), "sonnet");
    }

    #[test]
    fn resolve_role_falls_back_to_codex_default_for_unknown_model() {
        let role_models: RoleModelMap = [("default".into(), "qwen3-coder-plus".into())].into();
        assert_eq!(
            resolve_role(
                Some("gpt-5.5"),
                &role_models,
                primary_role_for_agent("codex")
            ),
            "default"
        );
    }

    #[test]
    fn resolve_role_exact_value_match_non_primary() {
        let role_models: RoleModelMap = [
            ("sonnet".into(), "sonnet-model".into()),
            ("haiku".into(), "haiku-model".into()),
            ("opus".into(), "opus-model".into()),
        ]
        .into();
        assert_eq!(
            resolve_role(Some("haiku-model"), &role_models, "sonnet"),
            "haiku"
        );
        assert_eq!(
            resolve_role(Some("opus-model"), &role_models, "sonnet"),
            "opus"
        );
    }

    #[test]
    fn resolve_role_exact_value_shared_prefers_non_primary() {
        let role_models: RoleModelMap = [
            ("sonnet".into(), "shared".into()),
            ("haiku".into(), "shared".into()),
        ]
        .into();
        assert_eq!(
            resolve_role(Some("shared"), &role_models, "sonnet"),
            "haiku"
        );
    }

    #[test]
    fn resolve_role_keyword_match_canonical_id() {
        let role_models: RoleModelMap = [
            ("sonnet".into(), "sonnet-prod".into()),
            ("haiku".into(), "haiku-prod".into()),
            ("opus".into(), "opus-prod".into()),
        ]
        .into();
        assert_eq!(
            resolve_role(Some("claude-haiku-4-5-20250929"), &role_models, "sonnet"),
            "haiku"
        );
        assert_eq!(
            resolve_role(Some("claude-opus-4-8"), &role_models, "sonnet"),
            "opus"
        );
    }

    #[test]
    fn resolve_role_keyword_case_insensitive() {
        let role_models: RoleModelMap = [
            ("sonnet".into(), "sonnet-prod".into()),
            ("haiku".into(), "haiku-prod".into()),
        ]
        .into();
        assert_eq!(
            resolve_role(Some("CLAUDE-HAIKU-4-5"), &role_models, "sonnet"),
            "haiku"
        );
    }

    #[test]
    fn resolve_role_primary_keyword_not_matched() {
        let role_models: RoleModelMap = [
            ("sonnet".into(), "sonnet-prod".into()),
            ("haiku".into(), "haiku-prod".into()),
        ]
        .into();
        assert_eq!(
            resolve_role(Some("claude-sonnet-4-6"), &role_models, "sonnet"),
            "sonnet"
        );
    }

    #[test]
    fn resolve_role_none_incoming_falls_back() {
        let role_models: RoleModelMap = [
            ("sonnet".into(), "sonnet-model".into()),
            ("haiku".into(), "haiku-model".into()),
        ]
        .into();
        assert_eq!(resolve_role(None, &role_models, "sonnet"), "sonnet");
    }

    #[test]
    fn resolve_role_empty_map_falls_back() {
        let role_models: RoleModelMap = RoleModelMap::new();
        assert_eq!(
            resolve_role(Some("anything"), &role_models, "sonnet"),
            "sonnet"
        );
    }

    #[test]
    fn normalizes_explicit_writes_and_keeps_anthropic_input_disjoint() {
        let openai = extract_responses_usage(&json!({"usage":{
            "input_tokens":1000, "output_tokens":50,
            "input_tokens_details":{"cached_tokens":800, "cache_write_tokens":100}
        }}))
        .unwrap();
        let anthropic = extract_anthropic_usage(&json!({"usage":{
            "input_tokens":100, "output_tokens":50,
            "cache_read_input_tokens":800, "cache_creation_input_tokens":100
        }}))
        .unwrap();
        for raw in [openai, anthropic] {
            let usage = normalize_provider_usage(raw);
            assert_eq!(usage.input_tokens, Some(100));
            assert_eq!(usage.cache_read_input_tokens, Some(800));
            assert_eq!(usage.cache_creation_input_tokens, Some(100));
            assert_eq!(usage.output_tokens, Some(50));
        }
    }

    #[test]
    fn rejects_openai_cache_parts_larger_than_reported_prompt_total() {
        let usage = normalize_provider_usage(TokenUsage {
            input_tokens: Some(100),
            output_tokens: Some(10),
            cache_read_input_tokens: Some(90),
            cache_creation_input_tokens: Some(20),
            ..Default::default()
        });
        assert_eq!(usage.usage_source, None);
        assert_eq!(usage.input_tokens, None);
        assert_eq!(usage.cache_read_input_tokens, None);
    }

    #[test]
    fn extracts_responses_api_non_streaming_usage() {
        // Non-streaming: usage at top level
        let body = serde_json::json!({
            "id": "resp_abc",
            "usage": {
                "input_tokens": 500,
                "output_tokens": 100
            }
        });
        let usage = extract_responses_usage(&body).unwrap();
        assert_eq!(usage.input_tokens, Some(500));
        assert_eq!(usage.output_tokens, Some(100));
    }

    #[test]
    fn extracts_responses_api_streaming_usage_from_completed_event() {
        // Streaming: response.completed event nests usage under body.response.usage
        let body = serde_json::json!({
            "type": "response.completed",
            "response": {
                "id": "resp_xyz",
                "usage": {
                    "input_tokens": 1200,
                    "output_tokens": 350
                }
            }
        });
        let usage = extract_responses_usage(&body).unwrap();
        assert_eq!(usage.input_tokens, Some(1200));
        assert_eq!(usage.output_tokens, Some(350));
    }

    #[test]
    fn extracts_responses_api_cached_tokens_from_details() {
        let body = serde_json::json!({
            "id": "resp_cached",
            "usage": {
                "input_tokens": 1000,
                "output_tokens": 200,
                "input_tokens_details": {
                    "cached_tokens": 640
                }
            }
        });

        let usage = extract_responses_usage(&body).unwrap();

        assert_eq!(usage.input_tokens, Some(1000));
        assert_eq!(usage.output_tokens, Some(200));
        assert_eq!(usage.cache_read_input_tokens, Some(640));
        let normalized = normalize_provider_usage(usage.clone());
        assert_eq!(normalized.input_tokens, Some(360));
        assert_eq!(normalized.usage_source.as_deref(), Some("reported"));
        assert_eq!(usage.cache_creation_input_tokens, None);
    }

    #[test]
    fn extracts_responses_api_usage_ignores_null_usage_in_intermediate_events() {
        // Intermediate events (e.g. response.created) have usage: null
        let body = serde_json::json!({
            "type": "response.created",
            "response": {
                "id": "resp_abc",
                "usage": null
            }
        });
        assert!(extract_responses_usage(&body).is_none());
    }
}
