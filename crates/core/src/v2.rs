//! AgentActiveHub V2 domain model.
//!
//! V2 introduces the runtime-centric model the user actually switches between:
//!
//! ```text
//! Agent → ProviderTemplate → ProviderInstance → Model → Runtime
//! ```
//!
//! This module is intentionally separate from the legacy `Account` model in
//! `lib.rs`; the V2 stack replaces it incrementally (templates/instances/models
//! /runtimes first, Gateway last). See `docs/new_product/`.

use crate::Result;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Wire protocol an agent or provider speaks. V2 MVP supports two.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProtocolType {
    /// Anthropic Messages API (`/v1/messages`).
    Anthropic,
    /// OpenAI Chat Completions compatible (`/v1/chat/completions`).
    OpenaiCompatible,
}

impl ProtocolType {
    pub fn as_str(&self) -> &'static str {
        match self {
            ProtocolType::Anthropic => "anthropic",
            ProtocolType::OpenaiCompatible => "openai-compatible",
        }
    }

    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "anthropic" => Ok(ProtocolType::Anthropic),
            "openai-compatible" => Ok(ProtocolType::OpenaiCompatible),
            other => Err(crate::AgentacleError::Validation(format!(
                "unsupported protocol type: {other}"
            ))),
        }
    }
}

/// How a provider handles the OpenAI Responses API (`/v1/responses`).
///
/// Codex CLI sends requests in Responses API format. The gateway needs to know
/// whether to forward natively or translate to Chat Completions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ResponsesApiSupport {
    /// Provider natively supports Responses API (e.g. OpenAI official).
    Native,
    /// Provider only speaks Chat Completions; gateway must translate.
    ChatCompletions,
    /// Auto-detect via URL heuristic (backward compatible default).
    Auto,
}

impl ResponsesApiSupport {
    pub fn as_str(&self) -> &'static str {
        match self {
            ResponsesApiSupport::Native => "native",
            ResponsesApiSupport::ChatCompletions => "chat-completions",
            ResponsesApiSupport::Auto => "auto",
        }
    }

    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "native" => Ok(ResponsesApiSupport::Native),
            "chat-completions" => Ok(ResponsesApiSupport::ChatCompletions),
            "auto" => Ok(ResponsesApiSupport::Auto),
            other => Err(crate::AgentacleError::Validation(format!(
                "unsupported responses API support type: {other}"
            ))),
        }
    }

    /// Resolve to a concrete boolean for the gateway's routing decision.
    ///
    /// `Native` → true (forward), `ChatCompletions` → false (translate),
    /// `Auto` → heuristic based on provider URL.
    pub fn resolve(&self, base_url: &str) -> bool {
        match self {
            ResponsesApiSupport::Native => true,
            ResponsesApiSupport::ChatCompletions => false,
            ResponsesApiSupport::Auto => base_url.contains("api.openai.com"),
        }
    }
}

/// How a provider's available models are discovered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModelDiscoveryType {
    /// Call `GET {baseUrl}{path}` (usually `/models`).
    Endpoint,
    /// Use the template's preset model list; no network call.
    Preset,
}

impl ModelDiscoveryType {
    pub fn as_str(&self) -> &'static str {
        match self {
            ModelDiscoveryType::Endpoint => "endpoint",
            ModelDiscoveryType::Preset => "preset",
        }
    }

    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "endpoint" => Ok(ModelDiscoveryType::Endpoint),
            "preset" => Ok(ModelDiscoveryType::Preset),
            other => Err(crate::AgentacleError::Validation(format!(
                "unsupported model discovery type: {other}"
            ))),
        }
    }
}

/// A coding agent (Claude Code, Codex, …). The unit a provider ecosystem
/// belongs to — provider templates are scoped per agent (原则3).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Agent {
    pub id: String,
    pub name: String,
    pub command: String,
    pub protocol_type: ProtocolType,
    pub base_url_env: String,
    pub api_key_env: Option<String>,
    pub enabled: bool,
}

/// A preset model carried by a template (display name + the model id sent on the wire).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresetModel {
    pub display_name: String,
    pub model_name: String,
}

/// Developer-maintained provider template, scoped to an agent. Imported from
/// `resources/provider_templates/` into SQLite on first launch.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderTemplate {
    pub id: String,
    pub agent_id: String,
    pub name: String,
    pub logo: Option<String>,
    pub website: Option<String>,
    pub provider_type: String,
    pub protocol_type: ProtocolType,
    pub default_base_url: String,
    pub auth_type: String,
    pub auth_header: String,
    pub model_discovery_type: ModelDiscoveryType,
    pub model_discovery_path: Option<String>,
    pub preset_models: Vec<PresetModel>,
    /// How this provider handles Responses API requests. `None` = auto-detect.
    pub responses_api: Option<ResponsesApiSupport>,
    pub enabled: bool,
    pub version: i64,
}

/// A user's actual provider configuration (e.g. "我的百炼账号").
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderInstance {
    pub id: String,
    /// Original template context, retained for existing connections and imports.
    pub agent_id: String,
    pub agent_ids: Vec<String>,
    pub template_id: Option<String>,
    pub name: String,
    pub remark: Option<String>,
    pub base_url: String,
    pub protocol_type: ProtocolType,
    pub auth_type: String,
    pub auth_header: String,
    /// Reference into the secret store (never the raw key).
    pub key_ref: String,
    /// Optional reference into the secret store holding a JSON object of extra
    /// request headers (e.g. `OpenAI-Organization`). `None` = no extra headers.
    pub headers_ref: Option<String>,
    /// Override template's Responses API support. `None` = inherit from template or auto-detect.
    pub responses_api: Option<ResponsesApiSupport>,
    pub enabled: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl ProviderInstance {
    pub fn serves_agent(&self, id: &str) -> bool {
        self.agent_ids.iter().any(|agent| agent == id)
    }
}

/// Input for creating a provider instance. `api_key` is stored via the secret
/// store and only a `key_ref` is persisted on the instance.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewProviderInstance {
    pub agent_id: String,
    #[serde(default)]
    pub agent_ids: Option<Vec<String>>,
    pub template_id: Option<String>,
    pub name: String,
    pub remark: Option<String>,
    pub base_url: String,
    pub protocol_type: ProtocolType,
    pub auth_type: String,
    pub auth_header: String,
    pub api_key: Option<String>,
    /// Extra request headers to send upstream (name → value). Values are stored
    /// via the secret store under a `headers_ref`; the map itself is not
    /// persisted on the instance row.
    pub extra_headers: Option<HashMap<String, String>>,
    /// Override the template's Responses API support level.
    pub responses_api: Option<ResponsesApiSupport>,
}

/// Input for updating a provider instance. A `None` `api_key` keeps the
/// existing secret untouched.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProviderInstance {
    pub id: String,
    #[serde(default)]
    pub agent_ids: Option<Vec<String>>,
    pub name: String,
    pub remark: Option<String>,
    pub base_url: String,
    pub protocol_type: ProtocolType,
    pub auth_type: String,
    pub auth_header: String,
    pub api_key: Option<String>,
    /// `None` leaves extra headers untouched; `Some(map)` replaces them whole
    /// (an empty map clears them).
    pub extra_headers: Option<HashMap<String, String>>,
    /// `None` leaves the enabled flag unchanged; `Some(true/false)` toggles it.
    pub enabled: Option<bool>,
    /// `None` leaves the Responses API support level unchanged.
    pub responses_api: Option<ResponsesApiSupport>,
}

/// A model belonging to a provider instance (discovered or hand-added).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Model {
    pub id: String,
    pub provider_instance_id: String,
    pub display_name: String,
    pub model_name: String,
    pub capability_tags: Vec<String>,
    pub context_window: Option<i64>,
    pub support_stream: bool,
    pub support_tool: bool,
    pub support_vision: bool,
    pub enabled: bool,
}

/// Input for adding a model to a provider instance.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewModel {
    pub provider_instance_id: String,
    pub display_name: String,
    pub model_name: String,
    pub capability_tags: Vec<String>,
    pub context_window: Option<i64>,
    pub support_stream: bool,
    pub support_tool: bool,
    pub support_vision: bool,
}

/// 角色 → 实际请求模型名的映射。值统一为发往上游的 model_name 字符串：
/// 下拉选中的存其 model_name，手动输入的存原始串，两条路径归一，注入 env
/// 时直接使用、无需再查库。角色集随 agent 而异（Claude: sonnet/opus/haiku/fable）。
pub type RoleModelMap = std::collections::BTreeMap<String, String>;

/// The object the user ultimately switches between (默认开发 / 快速编码 / …).
/// Composes an agent, a provider instance and a model.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Runtime {
    pub id: String,
    pub agent_id: String,
    pub name: String,
    pub provider_instance_id: String,
    pub model_id: Option<String>,
    /// Per-role model overrides (Claude: sonnet/opus/haiku/fable). Empty for
    /// legacy single-model runtimes; the wrapper falls back to `model_id` then.
    #[serde(default)]
    pub role_models: RoleModelMap,
    pub is_default: bool,
    pub enabled: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Input for creating a runtime.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewRuntime {
    pub agent_id: String,
    pub name: String,
    pub provider_instance_id: String,
    pub model_id: Option<String>,
    #[serde(default)]
    pub role_models: RoleModelMap,
    pub is_default: bool,
}

/// Input for updating a runtime.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateRuntime {
    pub id: String,
    pub name: String,
    pub provider_instance_id: String,
    pub model_id: Option<String>,
    #[serde(default)]
    pub role_models: RoleModelMap,
}

/// Persistence for agents, provider instances and models.
#[async_trait]
pub trait ProviderStore: Send + Sync {
    async fn list_agents(&self) -> Result<Vec<Agent>>;
    async fn get_agent(&self, id: &str) -> Result<Agent>;

    async fn list_templates(&self, agent_id: &str) -> Result<Vec<ProviderTemplate>>;
    async fn get_template(&self, id: &str) -> Result<ProviderTemplate>;

    async fn create_instance(&self, input: NewProviderInstance) -> Result<ProviderInstance>;
    async fn update_instance(&self, input: UpdateProviderInstance) -> Result<ProviderInstance>;
    async fn delete_instance(&self, id: &str) -> Result<()>;
    async fn list_instances(&self, agent_id: &str) -> Result<Vec<ProviderInstance>>;
    /// All instances across every agent — for the overview panel, which is
    /// not scoped to a single agent.
    async fn list_all_instances(&self) -> Result<Vec<ProviderInstance>>;
    async fn get_instance(&self, id: &str) -> Result<ProviderInstance>;

    async fn add_model(&self, input: NewModel) -> Result<Model>;
    async fn list_models(&self, provider_instance_id: &str) -> Result<Vec<Model>>;
    async fn get_model(&self, id: &str) -> Result<Model>;
    async fn delete_model(&self, id: &str) -> Result<()>;
    /// Replace the full model set for an instance in one transaction. Existing
    /// models are kept (id-preserving upsert by `model_name`), models whose
    /// `model_name` is no longer present are deleted, and new ones are inserted.
    /// Returns the resulting model list. Refuses to delete a model still
    /// referenced by a runtime's `model_id`.
    async fn set_models(
        &self,
        provider_instance_id: &str,
        models: Vec<NewModel>,
    ) -> Result<Vec<Model>>;

    /// Quick toggle of the `enabled` flag only — no other fields change.
    async fn toggle_instance(&self, id: &str, enabled: bool) -> Result<ProviderInstance>;
}

/// Persistence for runtimes.
#[async_trait]
pub trait RuntimeStore: Send + Sync {
    async fn create_runtime(&self, input: NewRuntime) -> Result<Runtime>;
    async fn update_runtime(&self, input: UpdateRuntime) -> Result<Runtime>;
    async fn delete_runtime(&self, id: &str) -> Result<()>;
    async fn list_runtimes(&self, agent_id: &str) -> Result<Vec<Runtime>>;
    async fn get_runtime(&self, id: &str) -> Result<Runtime>;
    /// Make `runtime_id` the default for its agent (clears the previous default).
    async fn set_default_runtime(&self, runtime_id: &str) -> Result<()>;
}

/// Import & upgrade of developer-maintained provider templates.
pub trait TemplateRepository: Send + Sync {
    /// Read the on-disk template version map (`version.json`).
    fn disk_version(&self, template_type: &str) -> Result<i64>;
    /// Read the version recorded in the DB for a template type.
    fn db_version(&self, template_type: &str) -> Result<Option<i64>>;
    /// Import or upgrade templates for a type; never touches user instances.
    fn sync(&self, template_type: &str) -> Result<()>;
}

/// Token usage from an upstream LLM response.
///
/// Cache fields come only from provider-reported usage metadata.
/// They stay `None` when an upstream does not expose prompt-cache metrics.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenUsage {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trace: Option<RequestTrace>,
    /// Raw upstream input until the gateway normalizes the usage for storage.
    pub usage_source: Option<String>,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub cache_creation_input_tokens: Option<i64>,
    pub cache_read_input_tokens: Option<i64>,
    pub cache_creation_count: Option<i64>,
    pub cache_hit_count: Option<i64>,
    pub cache_source: Option<String>,
    #[serde(
        rename = "contextReuseEligibleTokens",
        alias = "localCacheEligibleTokens"
    )]
    pub local_cache_eligible_tokens: Option<i64>,
    #[serde(
        rename = "contextReuseRepeatedTokens",
        alias = "localCacheReusedTokens"
    )]
    pub local_cache_reused_tokens: Option<i64>,
    #[serde(rename = "contextReuseNewTokens", alias = "localCacheNewTokens")]
    pub local_cache_new_tokens: Option<i64>,
    #[serde(rename = "contextReuseHitCount", alias = "localCacheHitCount")]
    pub local_cache_hit_count: Option<i64>,
    #[serde(rename = "contextReuseSource", alias = "localCacheSource")]
    pub local_cache_source: Option<String>,
    pub message_input_tokens: Option<i64>,
    pub tool_definition_input_tokens: Option<i64>,
    pub tool_result_input_tokens: Option<i64>,
    pub other_input_tokens: Option<i64>,
    pub input_breakdown_source: Option<String>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageCost {
    pub amounts: std::collections::BTreeMap<String, f64>,
    pub priced: i64,
    pub unpriced: i64,
    pub estimated: i64,
    pub missing: i64,
    pub legacy: i64,
}

/// Local, per-million-token prices. Model-specific rows override provider defaults.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsagePrice {
    pub provider_instance_id: String,
    pub model_name: Option<String>,
    pub currency: String,
    pub input_per_million: f64,
    pub cache_read_per_million: f64,
    pub cache_write_per_million: f64,
    pub output_per_million: f64,
    pub effective_from: String,
}

/// Local routing and timing facts. Never persist request bodies or upstream errors here.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RequestTrace {
    pub identity: String,
    pub requested_model: Option<String>,
    pub initial_model: Option<String>,
    pub fallback_status: Option<u16>,
    pub first_chunk_ms: Option<i64>,
    pub completed_ms: Option<i64>,
    pub reason: Option<String>,
    pub option_retry: bool,
}

/// A persisted record of one proxied Gateway request (observability).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestLog {
    #[serde(default)]
    pub cost: UsageCost,
    #[serde(default)]
    pub trace: Option<RequestTrace>,
    #[serde(default)]
    pub usage_source: Option<String>,
    pub id: String,
    pub project_id: Option<String>,
    pub project_name: Option<String>,
    pub project_path: Option<String>,
    pub session_id: Option<String>,
    pub conversation_id: Option<String>,
    pub conversation_name: Option<String>,
    pub turn_id: Option<String>,
    pub turn_index: Option<i64>,
    pub turn_name: Option<String>,
    pub activity_id: Option<String>,
    pub activity_type: Option<String>,
    pub activity_name: Option<String>,
    pub correlation_id: Option<String>,
    pub agent_id: Option<String>,
    pub agent_name: Option<String>,
    pub runtime_id: Option<String>,
    pub runtime_name: Option<String>,
    pub provider_instance_id: Option<String>,
    pub provider_name: Option<String>,
    pub model_id: Option<String>,
    pub model_name: Option<String>,
    pub request_path: Option<String>,
    pub status_code: Option<i64>,
    pub duration_ms: Option<i64>,
    pub error_message: Option<String>,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    #[serde(default)]
    pub estimated_input_tokens: Option<i64>,
    #[serde(default)]
    pub estimated_output_tokens: Option<i64>,
    pub cache_creation_input_tokens: Option<i64>,
    pub cache_read_input_tokens: Option<i64>,
    pub cache_creation_count: Option<i64>,
    pub cache_hit_count: Option<i64>,
    pub cache_source: Option<String>,
    #[serde(
        rename = "contextReuseEligibleTokens",
        alias = "localCacheEligibleTokens"
    )]
    pub local_cache_eligible_tokens: Option<i64>,
    #[serde(
        rename = "contextReuseRepeatedTokens",
        alias = "localCacheReusedTokens"
    )]
    pub local_cache_reused_tokens: Option<i64>,
    #[serde(rename = "contextReuseNewTokens", alias = "localCacheNewTokens")]
    pub local_cache_new_tokens: Option<i64>,
    #[serde(rename = "contextReuseHitCount", alias = "localCacheHitCount")]
    pub local_cache_hit_count: Option<i64>,
    #[serde(rename = "contextReuseSource", alias = "localCacheSource")]
    pub local_cache_source: Option<String>,
    pub message_input_tokens: Option<i64>,
    pub tool_definition_input_tokens: Option<i64>,
    pub tool_result_input_tokens: Option<i64>,
    pub other_input_tokens: Option<i64>,
    pub input_breakdown_source: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// Aggregated stats for request logs within a date range (status-filter independent).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestLogStats {
    pub total: i64,
    pub success_count: i64,
    pub avg_latency_ms: Option<f64>,
}

/// Result of a connectivity health check against a provider instance.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderHealthCheck {
    /// Whether the provider endpoint responded (any HTTP status counts as reachable).
    pub ok: bool,
    /// HTTP status code; `None` if the request never reached the server.
    pub status: Option<u16>,
    /// Round-trip latency in milliseconds.
    pub latency_ms: u64,
    /// Human-readable error message when `ok` is false.
    pub error: Option<String>,
}

/// Input for recording a request log.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewRequestLog {
    pub trace: Option<RequestTrace>,
    pub usage_source: Option<String>,
    pub project_id: Option<String>,
    pub project_name: Option<String>,
    pub project_path: Option<String>,
    pub session_id: Option<String>,
    pub conversation_id: Option<String>,
    pub conversation_name: Option<String>,
    pub turn_id: Option<String>,
    pub turn_index: Option<i64>,
    pub turn_name: Option<String>,
    pub activity_id: Option<String>,
    pub activity_type: Option<String>,
    pub activity_name: Option<String>,
    pub correlation_id: Option<String>,
    pub agent_id: Option<String>,
    pub agent_name: Option<String>,
    pub runtime_id: Option<String>,
    pub runtime_name: Option<String>,
    pub provider_instance_id: Option<String>,
    pub provider_name: Option<String>,
    pub model_id: Option<String>,
    pub model_name: Option<String>,
    pub request_path: Option<String>,
    pub status_code: Option<i64>,
    pub duration_ms: Option<i64>,
    pub error_message: Option<String>,
    pub input_tokens: Option<i64>,
    pub output_tokens: Option<i64>,
    pub cache_creation_input_tokens: Option<i64>,
    pub cache_read_input_tokens: Option<i64>,
    pub cache_creation_count: Option<i64>,
    pub cache_hit_count: Option<i64>,
    pub cache_source: Option<String>,
    #[serde(
        rename = "contextReuseEligibleTokens",
        alias = "localCacheEligibleTokens"
    )]
    pub local_cache_eligible_tokens: Option<i64>,
    #[serde(
        rename = "contextReuseRepeatedTokens",
        alias = "localCacheReusedTokens"
    )]
    pub local_cache_reused_tokens: Option<i64>,
    #[serde(rename = "contextReuseNewTokens", alias = "localCacheNewTokens")]
    pub local_cache_new_tokens: Option<i64>,
    #[serde(rename = "contextReuseHitCount", alias = "localCacheHitCount")]
    pub local_cache_hit_count: Option<i64>,
    #[serde(rename = "contextReuseSource", alias = "localCacheSource")]
    pub local_cache_source: Option<String>,
    pub message_input_tokens: Option<i64>,
    pub tool_definition_input_tokens: Option<i64>,
    pub tool_result_input_tokens: Option<i64>,
    pub other_input_tokens: Option<i64>,
    pub input_breakdown_source: Option<String>,
}

/// A persisted record of a user-initiated operation (audit trail).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityLog {
    pub id: String,
    /// Dot-separated action key, e.g. "provider.created", "runtime.deleted".
    pub action: String,
    /// Category of the affected entity: "provider", "runtime", "account", "takeover", "gateway".
    pub target_type: String,
    /// Primary key of the affected entity (when applicable).
    pub target_id: Option<String>,
    /// Human-readable name of the affected entity.
    pub target_name: Option<String>,
    /// Optional human-readable detail (e.g. "enabled → disabled").
    pub detail: Option<String>,
    pub created_at: DateTime<Utc>,
}

/// Input for recording an activity log.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewActivityLog {
    pub action: String,
    pub target_type: String,
    pub target_id: Option<String>,
    pub target_name: Option<String>,
    pub detail: Option<String>,
}

// ── Usage analytics ─────────────────────────────────────────────────────

/// Time range presets for usage analytics queries.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TimeRange {
    Today,
    #[serde(rename = "7days")]
    Days7,
    #[serde(rename = "30days")]
    Days30,
}

/// Time granularity for trend data points.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TimeGranularity {
    Hourly,
    Daily,
}

/// Filters for usage analytics queries. Empty vectors mean "no filter" (show all).
/// When a dimension filter is active, records with NULL in that dimension are excluded.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageFilters {
    pub time_range: TimeRange,
    #[serde(default)]
    pub agents: Vec<String>,
    #[serde(default)]
    pub providers: Vec<String>,
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default)]
    pub runtimes: Vec<String>,
    /// JS `getTimezoneOffset()` value (UTC − local in minutes).
    /// When present, "today" / "7days" / "30days" boundaries are computed in
    /// local time instead of UTC.  Omitted → falls back to UTC midnight.
    #[serde(default)]
    pub tz_offset_minutes: Option<i32>,
}

/// Aggregated usage summary for the KPI cards.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageSummary {
    #[serde(default)]
    pub reported_requests: i64,
    #[serde(default)]
    pub estimated_requests: i64,
    pub total_input_tokens: i64,
    pub total_output_tokens: i64,
    pub total_cache_creation_tokens: i64,
    pub total_cache_read_tokens: i64,
    pub total_cache_creation_count: i64,
    pub total_cache_hit_count: i64,
    #[serde(rename = "totalContextReuseEligibleTokens")]
    pub total_local_cache_eligible_tokens: i64,
    #[serde(rename = "totalContextReuseRepeatedTokens")]
    pub total_local_cache_reused_tokens: i64,
    #[serde(rename = "totalContextReuseNewTokens")]
    pub total_local_cache_new_tokens: i64,
    #[serde(rename = "totalContextReuseHitCount")]
    pub total_local_cache_hit_count: i64,
    pub total_message_input_tokens: i64,
    pub total_tool_definition_input_tokens: i64,
    pub total_tool_result_input_tokens: i64,
    pub total_other_input_tokens: i64,
    pub total_requests: i64,
    /// True when the filtered data includes provider-reported cache metrics.
    pub has_cache_data: bool,
    /// True when the filtered data includes context-reuse estimates.
    #[serde(rename = "hasContextReuseData")]
    pub has_local_cache_data: bool,
    /// True when Agentacle estimated input categories from request structure.
    pub has_input_breakdown_data: bool,
    /// Legacy alias kept for older desktop builds.
    /// True when the filtered data includes at least one Anthropic request with cache data.
    pub has_anthropic_data: bool,
    /// Cache hit rate as a percentage (0.0-100.0).
    /// Formula: cache_read / (input + cache_creation + cache_read) * 100.
    /// Only meaningful when has_cache_data is true.
    pub cache_hit_rate: f64,
    /// Request-level hit rate as a percentage.
    pub cache_request_hit_rate: f64,
    /// Context-reuse estimate: repeated context / comparable context * 100.
    #[serde(rename = "contextReuseRate")]
    pub local_cache_reuse_rate: f64,
    /// Context-reuse estimate: repeated-context requests / all estimated requests.
    #[serde(rename = "contextReuseRequestHitRate")]
    pub local_cache_request_hit_rate: f64,
}

/// A single data point in a usage trend chart.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrendPoint {
    #[serde(default)]
    pub cache_prompt_tokens: i64,
    #[serde(default)]
    pub context_sample_count: i64,
    /// ISO 8601 timestamp (start of the bucket).
    pub timestamp: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_creation_tokens: i64,
    pub cache_read_tokens: i64,
    pub cache_creation_count: i64,
    pub cache_hit_count: i64,
    #[serde(rename = "contextReuseEligibleTokens")]
    pub local_cache_eligible_tokens: i64,
    #[serde(rename = "contextReuseRepeatedTokens")]
    pub local_cache_reused_tokens: i64,
    #[serde(rename = "contextReuseNewTokens")]
    pub local_cache_new_tokens: i64,
    #[serde(rename = "contextReuseHitCount")]
    pub local_cache_hit_count: i64,
    pub request_count: i64,
    /// Input breakdown: ordinary message input tokens.
    pub message_input_tokens: i64,
    /// Input breakdown: tool schema/definition input tokens.
    pub tool_definition_input_tokens: i64,
    /// Input breakdown: tool result input tokens.
    pub tool_result_input_tokens: i64,
    /// Input breakdown: non-message knobs and uncategorized input.
    pub other_input_tokens: i64,
}

/// One provider's usage totals over a filtered window, for the overview panel.
/// Grouped by `provider_instance_id` so cross-agent name collisions never
/// collapse two distinct instances together.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderUsageRow {
    pub provider_instance_id: String,
    /// `MAX(provider_name)` — tolerant of NULL on legacy rows.
    pub provider_name: String,
    pub agent_name: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub total_requests: i64,
}

/// Distinct filter option values for the analytics filter bar.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilterOptions {
    pub agents: Vec<String>,
    pub providers: Vec<String>,
    pub models: Vec<String>,
    pub runtimes: Vec<String>,
}

/// Token usage aggregated by a user-visible activity/session.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityUsageChildRow {
    #[serde(default)]
    pub provider_instance_id: Option<String>,
    #[serde(default)]
    pub usage_source: String,
    #[serde(default)]
    pub cost: UsageCost,
    pub session_id: Option<String>,
    pub conversation_id: Option<String>,
    pub turn_id: String,
    pub turn_index: i64,
    pub turn_name: String,
    pub activity_id: String,
    pub activity_type: String,
    pub activity_name: String,
    pub agent_name: Option<String>,
    pub runtime_name: Option<String>,
    pub provider_name: Option<String>,
    pub model_name: Option<String>,
    pub request_count: i64,
    pub success_count: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    #[serde(default)]
    pub estimated_tokens: i64,
    pub cache_creation_tokens: i64,
    pub cache_read_tokens: i64,
    #[serde(rename = "contextReuseRepeatedTokens")]
    pub local_cache_reused_tokens: i64,
    #[serde(rename = "contextReuseNewTokens")]
    pub local_cache_new_tokens: i64,
    pub message_input_tokens: i64,
    pub tool_definition_input_tokens: i64,
    pub tool_result_input_tokens: i64,
    pub total_tokens: i64,
    pub avg_latency_ms: Option<f64>,
    pub first_seen_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
}

/// Token usage aggregated by a user-visible activity/session.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityUsageRow {
    #[serde(default)]
    pub cost: UsageCost,
    pub session_id: Option<String>,
    pub conversation_id: String,
    pub conversation_name: String,
    pub activity_id: String,
    pub activity_type: String,
    pub activity_name: String,
    pub agent_name: Option<String>,
    pub runtime_name: Option<String>,
    pub provider_name: Option<String>,
    pub model_name: Option<String>,
    pub request_count: i64,
    pub success_count: i64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    #[serde(default)]
    pub estimated_tokens: i64,
    pub cache_creation_tokens: i64,
    pub cache_read_tokens: i64,
    #[serde(rename = "contextReuseRepeatedTokens")]
    pub local_cache_reused_tokens: i64,
    #[serde(rename = "contextReuseNewTokens")]
    pub local_cache_new_tokens: i64,
    pub message_input_tokens: i64,
    pub tool_definition_input_tokens: i64,
    pub tool_result_input_tokens: i64,
    pub total_tokens: i64,
    pub avg_latency_ms: Option<f64>,
    pub first_seen_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
    #[serde(default)]
    pub children: Vec<ActivityUsageChildRow>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn responses_api_support_resolve() {
        assert_eq!(
            ResponsesApiSupport::Native.resolve("https://example.com"),
            true
        );
        assert_eq!(
            ResponsesApiSupport::ChatCompletions.resolve("https://api.openai.com"),
            false
        );
        assert_eq!(
            ResponsesApiSupport::Auto.resolve("https://api.openai.com"),
            true
        );
        assert_eq!(
            ResponsesApiSupport::Auto.resolve("https://api.deepseek.com"),
            false
        );
    }

    #[test]
    fn responses_api_support_parse() {
        assert_eq!(
            ResponsesApiSupport::parse("native").unwrap(),
            ResponsesApiSupport::Native
        );
        assert_eq!(
            ResponsesApiSupport::parse("chat-completions").unwrap(),
            ResponsesApiSupport::ChatCompletions
        );
        assert_eq!(
            ResponsesApiSupport::parse("auto").unwrap(),
            ResponsesApiSupport::Auto
        );
        assert!(ResponsesApiSupport::parse("invalid").is_err());
    }
}
