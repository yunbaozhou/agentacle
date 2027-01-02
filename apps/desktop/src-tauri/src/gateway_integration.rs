//! Desktop integration for the local Gateway.
//!
//! Starts the loopback gateway once at launch, and implements [`RuntimeResolver`]
//! against the V2 store. Explicit conversation choices take precedence over
//! the agent default without rewriting another conversation's configuration.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use serde::Serialize;
use tokio::time::sleep;

/// Gateway health status shared between backend and frontend.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GatewayStatus {
    pub running: bool,
    pub port: u16,
    pub address: String,
    pub request_count: u64,
    pub started_at: Option<String>,
    pub last_request_at: Option<String>,
    pub error: Option<String>,
}

use agentacle_core::{
    NewRequestLog, ProtocolType, ProviderStore, RuntimeStore, SecretStore, TokenUsage,
};
use agentacle_gateway::{
    ClaudeHookEvent, ClaudeHookSink, CodexHookEvent, CodexHookSink, Gateway, MonitorStatusSink,
    RequestLogSink, RequestOutcome, RuntimeResolver, RuntimeTarget, TargetProtocol,
};
use agentacle_secret_store::ResilientSecretStore;
use agentacle_store::SqliteStore;

use crate::v2::{cached_open_store, open_store, secret_store};

/// The loopback port the gateway listens on once started. Set once at launch.
static GATEWAY_PORT: OnceLock<u16> = OnceLock::new();

static GATEWAY_STATUS: OnceLock<std::sync::Mutex<GatewayStatusInner>> = OnceLock::new();
static GATEWAY_SESSION_ID: OnceLock<String> = OnceLock::new();

struct GatewayStatusInner {
    running: bool,
    port: u16,
    request_count: u64,
    started_at: Option<String>,
    last_request_at: Option<String>,
    error: Option<String>,
}

/// The shared placeholder every install used to write into agent configs as
/// their "API key". It authenticates nothing, so the gateway no longer
/// accepts it; configs still carrying it are upgraded at startup.
pub(crate) const LEGACY_GATEWAY_KEY: &str = "runtimedeck-gateway";

pub(crate) fn managed_key(value: &str) -> bool {
    value == LEGACY_GATEWAY_KEY
        || value
            .strip_prefix("agt-")
            .is_some_and(|key| key.len() == 64 && key.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub(crate) fn managed_address(url: &str) -> bool {
    url.strip_prefix("http://127.0.0.1:")
        .and_then(|port| port.parse::<u16>().ok())
        .is_some_and(|port| port != 0)
}

/// The key agents must present to this install's gateway. Written into agent
/// configs in place of a provider key, and appended to hook URLs.
pub(crate) fn gateway_key() -> String {
    // Tests compare against fixtures and must not touch the real data dir.
    #[cfg(test)]
    {
        LEGACY_GATEWAY_KEY.to_string()
    }
    #[cfg(not(test))]
    {
        static KEY: OnceLock<String> = OnceLock::new();
        KEY.get_or_init(|| match crate::data_dir() {
            Ok(dir) => load_or_create_gateway_key(&dir.join("gateway.token")),
            // No data dir: still protect this run with a throwaway key.
            Err(_) => agentacle_gateway::generate_token(),
        })
        .clone()
    }
}

/// Read the install's gateway key, creating it on first use. The key must
/// survive restarts: it is baked into agent config files and hook URLs.
pub(crate) fn load_or_create_gateway_key(path: &std::path::Path) -> String {
    if let Ok(existing) = std::fs::read_to_string(path) {
        let existing = existing.trim();
        if existing.len() >= 36 && existing.starts_with("agt-") {
            return existing.to_string();
        }
    }
    let key = agentacle_gateway::generate_token();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Err(error) = write_private_file(path, key.as_bytes()) {
        tracing::warn!("could not persist the gateway key: {error}");
    }
    key
}

#[cfg(unix)]
fn write_private_file(path: &std::path::Path, content: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?
        .write_all(content)
}

#[cfg(not(unix))]
fn write_private_file(path: &std::path::Path, content: &[u8]) -> std::io::Result<()> {
    std::fs::write(path, content)
}

/// Replace the legacy shared placeholder in an agent config file with this
/// install's key. Only Agentacle ever wrote that exact value, so a file
/// without it is left untouched. Returns whether the file was rewritten.
pub(crate) fn upgrade_legacy_gateway_key(path: &std::path::Path, key: &str) -> bool {
    let Ok(original) = std::fs::read_to_string(path) else {
        return false;
    };
    let legacy = format!("\"{LEGACY_GATEWAY_KEY}\"");
    if key == LEGACY_GATEWAY_KEY || !original.contains(&legacy) {
        return false;
    }
    let upgraded = original.replace(&legacy, &format!("\"{key}\""));
    let temp = path.with_extension("agt-upgrade.tmp");
    let written = std::fs::write(&temp, upgraded).and_then(|()| std::fs::rename(&temp, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    written.is_ok()
}

/// Legacy fallback for old outcomes that did not carry an agent id.
const GATEWAY_AGENT_ID: &str = "claude";

/// Resolves the active runtime target for the gateway agent from the V2 store.
struct StoreRuntimeResolver;

fn session_model<'a>(
    models: &'a [agentacle_core::Model],
    choice: &crate::session_chat::route::Choice,
    incoming: Option<&str>,
) -> Option<Option<&'a agentacle_core::Model>> {
    let enabled = |m: &&agentacle_core::Model| {
        m.enabled && m.provider_instance_id == choice.provider_id && !m.model_name.trim().is_empty()
    };
    let selected = match &choice.model_id {
        Some(id) => Some(models.iter().filter(enabled).find(|m| &m.id == id)?),
        None => None,
    };
    // A client may choose another enabled model, never another provider.
    // Unknown client aliases (e.g. Claude role names) retain the confirmed choice.
    let requested = models
        .iter()
        .filter(enabled)
        .find(|m| Some(m.model_name.as_str()) == incoming);
    Some(requested.or(selected))
}

#[async_trait::async_trait]
impl RuntimeResolver for StoreRuntimeResolver {
    async fn resolve_workbuddy(&self, token: &str, model: &str) -> Option<RuntimeTarget> {
        let (id, proof) = token.split_once('.')?;
        let id = uuid::Uuid::parse_str(id).ok()?.to_string();
        let store = cached_open_store().ok()?;
        let provider = store.get_instance(&id).await.ok()?;
        if !provider.serves_agent("workbuddy")
            || !provider.enabled
            || provider.protocol_type != ProtocolType::OpenaiCompatible
        {
            return None;
        }
        let secrets = store.secret_store_ref();
        let expected = secrets.get_secret(&workbuddy_ref(&id)).await.ok()?;
        if proof.is_empty() || proof != expected {
            return None;
        }
        let models = store.list_models(&id).await.ok()?;
        let enabled = |name: &str| models.iter().any(|m| m.enabled && m.model_name == name);
        if !enabled(model) {
            return None;
        }
        let plan = store
            .list_runtimes("workbuddy")
            .await
            .ok()?
            .into_iter()
            .find(|r| r.enabled && r.is_default && r.provider_instance_id == id);
        let mut identity = agentacle_gateway::RouteIdentity {
            provider_instance_id: id,
            provider_name: provider.name,
            ..Default::default()
        };
        let mut routes = agentacle_gateway::ModelRoutes::default();
        if let Some(plan) = plan {
            // An explicit non-default custom model must not be rewritten by the default plan.
            if plan
                .role_models
                .get("default")
                .is_some_and(|name| name == model)
            {
                routes = agentacle_gateway::ModelRoutes::load(&store, &plan).await;
            }
            identity.runtime_id = plan.id;
            identity.runtime_name = plan.name;
        }
        Some(RuntimeTarget {
            identity,
            base_url: provider.base_url,
            protocol: TargetProtocol::OpenAiCompatible,
            auth_header: provider.auth_header,
            api_key: secrets.get_secret(&provider.key_ref).await.ok(),
            model_name: Some(model.to_owned()),
            routes,
            extra_headers: vec![],
            supports_responses_api: false,
        })
    }

    async fn resolve(&self, agent_id: &str, incoming_model: Option<&str>) -> Option<RuntimeTarget> {
        self.resolve_session(agent_id, incoming_model, None).await
    }

    async fn resolve_session(
        &self,
        agent_id: &str,
        incoming_model: Option<&str>,
        session_id: Option<&str>,
    ) -> Option<RuntimeTarget> {
        let choice = match session_id {
            Some(id) => crate::session_chat::route::load(agent_id, id).ok()?,
            None => None,
        };
        let store = cached_open_store().ok()?;
        let runtimes = store.list_runtimes(agent_id).await.ok()?;
        let mut active = runtimes.into_iter().find(|r| match &choice {
            Some(c) => r.enabled && r.id == c.runtime_id && r.provider_instance_id == c.provider_id,
            None => r.is_default,
        })?;

        let instance = store
            .get_instance(&active.provider_instance_id)
            .await
            .ok()?;

        // Block requests when the provider is disabled.
        if !instance.enabled || !instance.serves_agent(agent_id) {
            return None;
        }
        if let Some(c) = &choice {
            let models = store.list_models(&instance.id).await.ok()?;
            if let Some(model) = session_model(&models, c, incoming_model)? {
                active.model_id = Some(model.id.clone());
                active.role_models.clear();
            }
        }

        // Route by role: Claude falls back to "sonnet"; Codex falls back to
        // its single "default" model role. This mirrors the CLI resolver so
        // plugin traffic and wrapper launches force the same runtime model.
        let primary_role = agentacle_gateway::primary_role_for_agent(agent_id);
        let role =
            agentacle_gateway::resolve_role(incoming_model, &active.role_models, primary_role);
        // Try to get model from role_models: first the resolved role,
        // then the agent's primary role, then any non-empty role.
        let model_name: Option<String> = match active
            .role_models
            .get(&role)
            .filter(|v| !v.trim().is_empty())
            .cloned()
            .or_else(|| {
                active
                    .role_models
                    .get(primary_role)
                    .filter(|v| !v.trim().is_empty())
                    .cloned()
            })
            .or_else(|| {
                // Fallback: try any non-empty role in the map
                active
                    .role_models
                    .iter()
                    .filter(|(key, _)| !agentacle_gateway::is_route(key))
                    .map(|(_, value)| value)
                    .find(|v| !v.trim().is_empty())
                    .cloned()
            }) {
            Some(m) => Some(m),
            None => match &active.model_id {
                Some(mid) if choice.is_some() => {
                    let model = store.get_model(mid).await.ok()?;
                    if !model.enabled || model.provider_instance_id != instance.id {
                        return None;
                    }
                    Some(model.model_name)
                }
                Some(mid) => store.get_model(mid).await.ok().map(|m| m.model_name),
                None => None,
            },
        };

        let api_key = secret_store()
            .ok()?
            .get_secret(&instance.key_ref)
            .await
            .ok();

        // Resolve extra request headers (stored as a JSON object under the
        // instance's `headers_ref`). Missing/empty → no extra headers.
        let extra_headers = match instance.headers_ref.as_deref() {
            None => Vec::new(),
            Some(headers_ref) => {
                let json = match secret_store().ok() {
                    Some(store) => store.get_secret(headers_ref).await.ok(),
                    None => None,
                };
                match json.and_then(|json| {
                    serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&json).ok()
                }) {
                    Some(map) => map
                        .into_iter()
                        .filter_map(|(name, value)| value.as_str().map(|v| (name, v.to_string())))
                        .collect(),
                    None => Vec::new(),
                }
            }
        };

        // Resolve Responses API support: instance value → auto-detect (URL heuristic).
        // The backfill migration copies responses_api from template to instance at startup,
        // and create_provider_instance copies it from template at creation time.
        // This avoids an extra get_template() query on every gateway request.
        let responses_api = instance
            .responses_api
            .unwrap_or(agentacle_core::ResponsesApiSupport::Auto);
        let supports_responses_api = responses_api.resolve(&instance.base_url);

        Some(RuntimeTarget {
            identity: agentacle_gateway::RouteIdentity {
                runtime_id: active.id.clone(),
                runtime_name: active.name.clone(),
                provider_instance_id: active.provider_instance_id.clone(),
                provider_name: instance.name.clone(),
            },
            base_url: instance.base_url,
            protocol: match instance.protocol_type {
                ProtocolType::Anthropic => TargetProtocol::Anthropic,
                ProtocolType::OpenaiCompatible => TargetProtocol::OpenAiCompatible,
            },
            auth_header: instance.auth_header,
            api_key,
            model_name,
            routes: agentacle_gateway::ModelRoutes::load(&store, &active).await,
            extra_headers,
            supports_responses_api,
        })
    }
}

/// Start the gateway on a loopback port (best effort). Records the bound port so
/// `use_runtime` can point the agent config at it and `app_status` can report it.
///
/// Called from the Tauri async runtime (the app already runs on tokio).
pub async fn start_gateway() {
    let preferred = 8788;
    let max_retries = 3;
    let delays = [
        Duration::from_secs(2),
        Duration::from_secs(4),
        Duration::from_secs(8),
    ];

    for attempt in 0..max_retries {
        if attempt > 0 {
            tracing::warn!(
                attempt,
                max_retries,
                "gateway start failed, retrying after backoff"
            );
            sleep(delays[attempt - 1]).await;
        }

        let gateway = Gateway::new(Arc::new(StoreRuntimeResolver))
            .log_sink(Arc::new(StoreLogSink))
            .claude_hook_sink(Arc::new(MonitorHookSink))
            .codex_hook_sink(Arc::new(CodexMonitorHookSink))
            .monitor_status_sink(Arc::new(MonitorPushSink))
            .record_prompt_text(crate::tray::load_preferences().options.record_prompt_text)
            // Limits are re-read on the fly, so a change in Settings applies
            // to requests already flowing through this gateway.
            .policy(Arc::new(agentacle_gateway::GuardrailPolicy::live(
                || crate::tray::load_preferences().options.guardrails,
                StoreUsage,
            )))
            .auth_token(gateway_key());

        // Try preferred port first, then fall back to OS-assigned port.
        let bound = match gateway.clone().serve(preferred).await {
            Ok((addr, _handle)) => Some(addr.port()),
            Err(err) => {
                tracing::warn!(
                    attempt,
                    port = preferred,
                    error = %err,
                    "preferred port failed, trying OS-assigned"
                );
                match gateway.serve(0).await {
                    Ok((addr, _handle)) => Some(addr.port()),
                    Err(err) => {
                        update_gateway_status(false, 0, Some(err.to_string()));
                        None
                    }
                }
            }
        };

        if let Some(port) = bound {
            let _ = GATEWAY_PORT.set(port);
            let _ = GATEWAY_SESSION_ID.set(format!(
                "gateway-session-{}",
                chrono::Utc::now().timestamp_millis()
            ));
            update_gateway_status(true, port, None);
            // The actual port is known only after binding, including fallback ports.
            if crate::codex_plugin_compat::sync_enabled_gateway().is_err() {
                tracing::warn!("Could not synchronize the managed Codex gateway");
            }
            if crate::claude_plugin_compat::sync_enabled_gateway().is_err() {
                tracing::warn!("Could not synchronize the managed Claude gateway");
            }
            return;
        }
    }

    update_gateway_status(false, 0, Some("failed to start after retries".into()));
}

/// Guardrail accounting against the request log.
struct StoreUsage;

impl agentacle_gateway::UsageSource for StoreUsage {
    fn tokens_since(
        &self,
        since: chrono::DateTime<chrono::Utc>,
        project_id: Option<&str>,
    ) -> Option<i64> {
        cached_open_store()
            .ok()?
            .tokens_since(since, project_id)
            .ok()
    }
}

/// Persists each proxied request to the V2 store's `request_logs` table.
struct StoreLogSink;

struct MonitorHookSink;

#[async_trait::async_trait]
impl ClaudeHookSink for MonitorHookSink {
    async fn record(&self, event: ClaudeHookEvent) {
        crate::session_chat::note_hook("claude", &event.session_id, &event.event_name);
        crate::monitor_widget::record_claude_hook_event(event);
    }
}

struct CodexMonitorHookSink;

#[async_trait::async_trait]
impl CodexHookSink for CodexMonitorHookSink {
    async fn record(&self, event: CodexHookEvent) {
        crate::session_chat::note_hook("codex", &event.session_id, &event.event_name);
        crate::monitor_widget::record_codex_hook_event(event);
    }
}

struct MonitorPushSink;

#[async_trait::async_trait]
impl MonitorStatusSink for MonitorPushSink {
    async fn record(&self, payload: agentacle_core::monitor_protocol::MonitorStatusPayload) {
        crate::monitor_protocol::registry().record_push(payload);
        crate::monitor_widget::notify_changed();
    }
}

impl StoreLogSink {
    /// Build a `NewRequestLog` from an outcome, resolving runtime names.
    async fn build_log(outcome: &RequestOutcome) -> Option<NewRequestLog> {
        let agent_id = outcome.agent_id.as_deref().unwrap_or(GATEWAY_AGENT_ID);
        let route = outcome.route.as_ref();
        let runtime_name = route
            .map(|r| r.runtime_name.clone())
            .filter(|name| !name.is_empty());
        let provider_name = route.map(|r| r.provider_name.clone());
        let model_name = outcome.model_name.clone();
        let model_id = if let (Some(r), Some(model), Some(store)) =
            (route, model_name.as_ref(), cached_open_store().ok())
        {
            store
                .list_models(&r.provider_instance_id)
                .await
                .ok()
                .and_then(|models| models.into_iter().find(|m| &m.model_name == model))
                .map(|m| m.id)
        } else {
            None
        };

        let agent_name = agent_display_name(agent_id);
        let session_id = outcome
            .session_id
            .clone()
            .unwrap_or_else(gateway_session_id);
        let conversation_id = outcome
            .conversation_id
            .clone()
            .unwrap_or_else(|| session_id.clone());
        let conversation_name = outcome
            .conversation_name
            .clone()
            .unwrap_or_else(|| format!("{agent_name} conversation"));
        let activity_id = outcome
            .activity_id
            .clone()
            .unwrap_or_else(|| conversation_id.clone());
        let activity_type = outcome
            .activity_type
            .clone()
            .unwrap_or_else(|| "conversation".to_string());
        let activity_name = outcome
            .activity_name
            .clone()
            .or_else(|| {
                runtime_name
                    .as_ref()
                    .map(|name| format!("{agent_name} - {name}"))
            })
            .unwrap_or_else(|| format!("{agent_name} session"));

        Some(NewRequestLog {
            project_id: outcome.project_id.clone(),
            project_name: outcome.project_name.clone(),
            project_path: outcome.project_path.clone(),
            session_id: Some(session_id),
            conversation_id: Some(conversation_id),
            conversation_name: Some(conversation_name),
            turn_id: outcome.turn_id.clone(),
            turn_index: outcome.turn_index,
            turn_name: outcome.turn_name.clone(),
            activity_id: Some(activity_id),
            activity_type: Some(activity_type),
            activity_name: Some(activity_name),
            // A launcher can serve several native threads over its lifetime.
            correlation_id: outcome
                .agent_session_id
                .as_ref()
                .map(|id| format!("thread:{id}")),
            agent_id: Some(agent_id.to_string()),
            agent_name: Some(agent_name.to_string()),
            runtime_id: route
                .map(|r| r.runtime_id.clone())
                .filter(|id| !id.is_empty()),
            runtime_name,
            provider_instance_id: route.map(|r| r.provider_instance_id.clone()),
            provider_name,
            model_id,
            model_name,
            request_path: Some(outcome.request_path.clone()),
            status_code: Some(outcome.status_code as i64),
            duration_ms: Some(outcome.duration_ms),
            error_message: outcome.error_message.clone(),
            trace: outcome.usage.as_ref().and_then(|u| u.trace.clone()),
            usage_source: outcome.usage.as_ref().and_then(|u| u.usage_source.clone()),
            input_tokens: outcome.usage.as_ref().and_then(|u| u.input_tokens),
            output_tokens: outcome.usage.as_ref().and_then(|u| u.output_tokens),
            cache_creation_input_tokens: outcome
                .usage
                .as_ref()
                .and_then(|u| u.cache_creation_input_tokens),
            cache_read_input_tokens: outcome
                .usage
                .as_ref()
                .and_then(|u| u.cache_read_input_tokens),
            cache_creation_count: outcome.usage.as_ref().and_then(|u| u.cache_creation_count),
            cache_hit_count: outcome.usage.as_ref().and_then(|u| u.cache_hit_count),
            cache_source: outcome.usage.as_ref().and_then(|u| u.cache_source.clone()),
            local_cache_eligible_tokens: outcome
                .usage
                .as_ref()
                .and_then(|u| u.local_cache_eligible_tokens),
            local_cache_reused_tokens: outcome
                .usage
                .as_ref()
                .and_then(|u| u.local_cache_reused_tokens),
            local_cache_new_tokens: outcome
                .usage
                .as_ref()
                .and_then(|u| u.local_cache_new_tokens),
            local_cache_hit_count: outcome.usage.as_ref().and_then(|u| u.local_cache_hit_count),
            local_cache_source: outcome
                .usage
                .as_ref()
                .and_then(|u| u.local_cache_source.clone()),
            message_input_tokens: outcome.usage.as_ref().and_then(|u| u.message_input_tokens),
            tool_definition_input_tokens: outcome
                .usage
                .as_ref()
                .and_then(|u| u.tool_definition_input_tokens),
            tool_result_input_tokens: outcome
                .usage
                .as_ref()
                .and_then(|u| u.tool_result_input_tokens),
            other_input_tokens: outcome.usage.as_ref().and_then(|u| u.other_input_tokens),
            input_breakdown_source: outcome
                .usage
                .as_ref()
                .and_then(|u| u.input_breakdown_source.clone()),
        })
    }
}

fn gateway_session_id() -> String {
    GATEWAY_SESSION_ID
        .get()
        .cloned()
        .unwrap_or_else(|| "gateway-session-unstarted".to_string())
}

/// Map an agent_id to its human-readable display name for logs.
fn agent_display_name(agent_id: &str) -> &str {
    match agent_id {
        "claude" => "Claude Code",
        "codex" => "Codex",
        "gemini" => "Gemini CLI",
        "workbuddy" => "WorkBuddy",
        other => other,
    }
}

/// Record, once per conversation per run, that it is served through the
/// gateway, so the session center continues it the same way.
fn note_conversation(outcome: &RequestOutcome) {
    static NOTED: OnceLock<std::sync::Mutex<std::collections::HashSet<(String, String)>>> =
        OnceLock::new();
    let (Some(agent), Some(id)) = (
        outcome.agent_id.as_deref(),
        outcome.agent_session_id.as_deref(),
    ) else {
        return;
    };
    let Ok(mut noted) = NOTED.get_or_init(Default::default).lock() else {
        return;
    };
    if noted.len() >= 1024 {
        noted.clear();
    }
    if noted.insert((agent.to_owned(), id.to_owned())) {
        if let Ok(store) = cached_open_store() {
            let _ = store.note_gateway_conversation(agent, id);
        }
    }
}

#[async_trait::async_trait]
impl RequestLogSink for StoreLogSink {
    async fn record(&self, outcome: RequestOutcome) {
        note_conversation(&outcome);
        if let Some(log) = Self::build_log(&outcome).await {
            // The cached handle: opening the database again for every
            // request log would repeat the open and migration checks.
            if let Ok(store) = cached_open_store() {
                let _ = store.record_request_log(&log);
            }
        }
        increment_request_count();
        crate::monitor_widget::notify_changed();
    }

    async fn record_with_id(&self, outcome: RequestOutcome) -> Option<String> {
        note_conversation(&outcome);
        let log = Self::build_log(&outcome).await?;
        let id = cached_open_store().ok()?.record_request_log(&log).ok()?;
        increment_request_count();
        crate::monitor_widget::notify_changed();
        Some(id)
    }

    async fn update_tokens(&self, log_id: &str, usage: TokenUsage) {
        if let Ok(store) = cached_open_store() {
            let _ = store.update_request_log_tokens(log_id, &usage);
        }
    }
}

fn update_gateway_status(running: bool, port: u16, error: Option<String>) {
    let status = GATEWAY_STATUS.get_or_init(|| {
        std::sync::Mutex::new(GatewayStatusInner {
            running: false,
            port: 0,
            request_count: 0,
            started_at: None,
            last_request_at: None,
            error: None,
        })
    });
    if let Ok(mut inner) = status.lock() {
        inner.running = running;
        inner.port = port;
        inner.error = error;
        if running && inner.started_at.is_none() {
            inner.started_at = Some(chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string());
        }
    }
}

/// Increment the request counter. Called from the log sink.
pub fn increment_request_count() {
    if let Some(status) = GATEWAY_STATUS.get() {
        if let Ok(mut inner) = status.lock() {
            inner.request_count += 1;
            inner.last_request_at = Some(chrono::Utc::now().to_rfc3339());
        }
    }
}

/// Tauri command: returns the current gateway health status.
#[tauri::command]
pub fn gateway_status() -> GatewayStatus {
    let inner = GATEWAY_STATUS
        .get()
        .and_then(|s| s.lock().ok())
        .map(|inner| GatewayStatus {
            running: inner.running,
            port: inner.port,
            address: if inner.running {
                format!("127.0.0.1:{}", inner.port)
            } else {
                String::new()
            },
            // 请求次数取持久化累计值（request_logs 表总数），App 重启不归零，
            // 与日志页/分析页语义一致；store 不可用时回退到本次会话的内存计数器。
            request_count: persistent_request_count().unwrap_or(inner.request_count),
            started_at: inner.started_at.clone(),
            last_request_at: inner.last_request_at.clone(),
            error: inner.error.clone(),
        })
        .unwrap_or(GatewayStatus {
            running: false,
            port: 0,
            address: String::new(),
            request_count: 0,
            started_at: None,
            last_request_at: None,
            error: None,
        });
    inner
}

/// 网关累计处理的请求数，来自持久化的 `request_logs` 表总数。
///
/// 内存计数器（`increment_request_count`）只在本次进程内有效，重启即归零，
/// 无法反映历史累计；这里改读 store，使卡片显示的"请求次数"与日志数据一致。
fn persistent_request_count() -> Option<u64> {
    let store = open_store().ok()?;
    store
        .count_request_logs(None, None, None, None)
        .ok()
        .map(|n| n as u64)
}

pub(crate) fn workbuddy_ref(provider_id: &str) -> String {
    format!("instance:{provider_id}:workbuddy")
}

pub(crate) fn workbuddy_url() -> Option<String> {
    let status = GATEWAY_STATUS.get()?.lock().ok()?;
    status
        .running
        .then(|| format!("http://127.0.0.1:{}/workbuddy/v1", status.port))
}

/// Whether the gateway is running.
pub fn is_running() -> bool {
    GATEWAY_STATUS
        .get()
        .and_then(|s| s.lock().ok())
        .map(|inner| inner.running)
        .unwrap_or(false)
}

/// Tauri command: restarts the gateway (with retry logic) and returns the new status.
#[tauri::command]
pub async fn restart_gateway() -> GatewayStatus {
    // Reset status to "starting" state.
    update_gateway_status(false, 0, None);
    // Re-run the startup logic (with retries).
    start_gateway().await;
    // Record the activity.
    if let Ok(store) = open_store() {
        let _ = store.record_activity_log(&agentacle_core::NewActivityLog {
            action: "gateway.restarted".to_string(),
            target_type: "gateway".to_string(),
            target_id: None,
            target_name: None,
            detail: None,
        });
    }
    // Return current status.
    gateway_status()
}

// Keep a type alias visible for the resolver's store usage.
#[allow(dead_code)]
type Store = SqliteStore<ResilientSecretStore>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_choice_checks_model_and_provider_before_honoring_client_switches() {
        let choice = crate::session_chat::route::Choice {
            runtime_id: "r".into(),
            provider_id: "p".into(),
            model_id: Some("a".into()),
        };
        let model = |name: &str, provider: &str| agentacle_core::Model {
            id: name.into(),
            model_name: name.into(),
            provider_instance_id: provider.into(),
            display_name: name.into(),
            capability_tags: vec![],
            context_window: None,
            support_stream: true,
            support_tool: true,
            support_vision: false,
            enabled: true,
        };
        let mut models = [model("a", "p"), model("b", "p"), model("c", "other")];
        assert_eq!(
            session_model(&models, &choice, Some("b"))
                .unwrap()
                .unwrap()
                .id,
            "b"
        );
        assert_eq!(
            session_model(&models, &choice, Some("c"))
                .unwrap()
                .unwrap()
                .id,
            "a"
        );
        models[0].enabled = false;
        assert!(session_model(&models, &choice, Some("b")).is_none());
        assert!(session_model(&[], &choice, None).is_none());
    }

    #[test]
    fn gateway_key_is_created_once_and_reused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("gateway.token");
        let first = load_or_create_gateway_key(&path);
        assert!(first.starts_with("agt-") && first.len() >= 36);
        assert_eq!(load_or_create_gateway_key(&path), first);

        // A damaged or foreign file is replaced rather than trusted.
        std::fs::write(&path, "runtimedeck-gateway").unwrap();
        let replaced = load_or_create_gateway_key(&path);
        assert_ne!(replaced, "runtimedeck-gateway");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), replaced);
    }

    #[test]
    fn legacy_placeholder_is_upgraded_in_place_and_only_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        std::fs::write(
            &path,
            r#"{"env":{"ANTHROPIC_API_KEY":"runtimedeck-gateway","ANTHROPIC_AUTH_TOKEN":"runtimedeck-gateway","OTHER":"keep"}}"#,
        )
        .unwrap();

        assert!(upgrade_legacy_gateway_key(&path, "agt-new-key"));
        let upgraded: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(upgraded["env"]["ANTHROPIC_API_KEY"], "agt-new-key");
        assert_eq!(upgraded["env"]["ANTHROPIC_AUTH_TOKEN"], "agt-new-key");
        assert_eq!(upgraded["env"]["OTHER"], "keep");

        assert!(!upgrade_legacy_gateway_key(&path, "agt-new-key"));
        assert!(!upgrade_legacy_gateway_key(
            &dir.path().join("missing.json"),
            "agt-new-key"
        ));
    }

    #[test]
    fn files_that_never_held_the_placeholder_are_not_touched() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("auth.json");
        let original = r#"{"OPENAI_API_KEY":"sk-real","note":"runtimedeck-gateway-like text"}"#;
        std::fs::write(&path, original).unwrap();
        assert!(!upgrade_legacy_gateway_key(&path, "agt-new-key"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    }
}
