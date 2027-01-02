//! AgentActiveHub V2 wiring for the desktop app: the V2 SQLite store, startup
//! seed (built-in agents + provider template import), and the Tauri commands
//! that back the Providers / Runtimes UI.
//!
//! The legacy account commands in `lib.rs` are untouched; V2 runs alongside
//! them until the UI fully switches over.

use agentacle_core::{
    ActivityUsageRow, Agent, FilterOptions, Model, NewActivityLog, NewModel, NewProviderInstance,
    NewRuntime, ProtocolType, ProviderInstance, ProviderStore, ProviderTemplate, ProviderUsageRow,
    ResponsesApiSupport, Result, RoleModelMap, Runtime, RuntimeStore, SecretStore, TimeGranularity,
    TrendPoint, UpdateProviderInstance, UpdateRuntime, UsageFilters, UsageSummary,
};
use agentacle_secret_store::ResilientSecretStore;
use agentacle_store::SqliteStore;
use agentacle_template::{resource_root, TemplateLoader};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

type Store = SqliteStore<ResilientSecretStore>;

/// Shared secret store (keyring with encrypted-SQLite fallback). Probing the
/// keyring is done once and cached.
pub fn secret_store() -> Result<ResilientSecretStore> {
    static STORE: OnceLock<ResilientSecretStore> = OnceLock::new();
    if let Some(s) = STORE.get() {
        return Ok(s.clone());
    }
    let store = ResilientSecretStore::with_defaults()?;
    let _ = STORE.set(store.clone());
    Ok(store)
}

/// Open the V2 store (separate DB file from the legacy account store).
fn store() -> Result<Store> {
    open_store()
}

/// Open the V2 store. Public so the gateway integration can resolve runtimes.
pub fn open_store() -> Result<Store> {
    SqliteStore::open(&db_path()?, secret_store()?)
}

/// Cached store for the gateway resolver hot path. Avoids re-opening a SQLite
/// connection and re-running migrations on every gateway request.
pub fn cached_open_store() -> Result<Store> {
    static STORE: OnceLock<Store> = OnceLock::new();
    if let Some(s) = STORE.get() {
        return Ok(s.clone());
    }
    let store = open_store()?;
    let _ = STORE.set(store.clone());
    Ok(store)
}

fn db_path() -> Result<PathBuf> {
    let base = dirs::data_dir().ok_or_else(|| {
        agentacle_core::AgentacleError::Io("system data directory not found".into())
    })?;
    Ok(base.join("Agentacle").join("agentacle_v2.sqlite3"))
}

/// Built-in agents seeded on every launch. Each agent defines the wire protocol
/// and environment variables the gateway / wrapper needs to inject at launch time.
fn builtin_agents() -> Vec<Agent> {
    vec![
        Agent {
            id: "claude".into(),
            name: "Claude Code".into(),
            command: "claude".into(),
            protocol_type: ProtocolType::Anthropic,
            base_url_env: "ANTHROPIC_BASE_URL".into(),
            api_key_env: Some("ANTHROPIC_API_KEY".into()),
            enabled: true,
        },
        Agent {
            id: "codex".into(),
            name: "Codex CLI".into(),
            command: "codex".into(),
            protocol_type: ProtocolType::OpenaiCompatible,
            base_url_env: "BASE_URL".into(),
            api_key_env: Some("OPENAI_API_KEY".into()),
            enabled: true,
        },
        Agent {
            id: "cursor".into(),
            name: "Cursor".into(),
            command: "cursor".into(),
            protocol_type: ProtocolType::OpenaiCompatible,
            base_url_env: "CURSOR_BASE_URL".into(),
            api_key_env: Some("CURSOR_API_KEY".into()),
            enabled: true,
        },
        Agent {
            id: "gemini".into(),
            name: "Gemini CLI".into(),
            command: "gemini".into(),
            protocol_type: ProtocolType::OpenaiCompatible,
            base_url_env: "GOOGLE_GEMINI_BASE_URL".into(),
            api_key_env: Some("GEMINI_API_KEY".into()),
            enabled: true,
        },
        // WorkBuddy is configured through its desktop model list, without a CLI shim.
        Agent {
            id: "workbuddy".into(),
            name: "WorkBuddy".into(),
            command: String::new(),
            protocol_type: ProtocolType::OpenaiCompatible,
            base_url_env: String::new(),
            api_key_env: None,
            enabled: true,
        },
        // Harness plans run directly through dsh headless in the session center.
        Agent {
            id: "deepseek-harness".into(),
            name: "DeepSeek Harness".into(),
            command: String::new(),
            protocol_type: ProtocolType::OpenaiCompatible,
            base_url_env: String::new(),
            api_key_env: None,
            enabled: true,
        },
    ]
}

/// Seed built-in agents and import/upgrade provider templates from the bundled
/// resource directory. Idempotent — safe to call on every launch.
pub fn seed(resource_dir: &Path) -> Result<()> {
    let store = store()?;
    seed_into(&store, resource_dir)
}

/// Core seed logic against a given store — extracted so tests can drive it with
/// an in-memory store and the real bundled resources.
fn seed_into(store: &Store, resource_dir: &Path) -> Result<()> {
    for agent in builtin_agents() {
        store.upsert_agent(&agent)?;
    }
    let root = resource_root(resource_dir);
    if root.join("version.json").exists() {
        TemplateLoader::new(root).sync(store)?;
    }
    Ok(())
}

// ── Tauri commands ──────────────────────────────────────────────────────

#[tauri::command]
pub async fn list_agents() -> std::result::Result<Vec<Agent>, String> {
    store()
        .map_err(stringify)?
        .list_agents()
        .await
        .map_err(stringify)
}

#[tauri::command]
pub async fn list_provider_templates(
    agent_id: String,
) -> std::result::Result<Vec<ProviderTemplate>, String> {
    store()
        .map_err(stringify)?
        .list_templates(&agent_id)
        .await
        .map_err(stringify)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateProviderInstanceRequest {
    pub agent_id: String,
    #[serde(default)]
    pub agent_ids: Option<Vec<String>>,
    pub template_id: Option<String>,
    pub name: String,
    pub remark: Option<String>,
    pub base_url: String,
    pub protocol_type: String,
    pub auth_type: String,
    pub auth_header: String,
    pub api_key: Option<String>,
    #[serde(default)]
    pub extra_headers: Option<HashMap<String, String>>,
    #[serde(default)]
    pub responses_api: Option<String>,
}

#[tauri::command]
pub async fn create_provider_instance(
    input: CreateProviderInstanceRequest,
) -> std::result::Result<ProviderInstance, String> {
    let name = input.name.trim().to_string();
    if name.is_empty() {
        return Err("provider name is required".into());
    }
    let base_url = input.base_url.trim().to_string();
    if base_url.is_empty() {
        return Err("base URL is required".into());
    }
    let api_key = trim_optional(input.api_key);
    if input.auth_type == "api-key" && api_key.is_none() {
        return Err("API Key is required".into());
    }
    // Determine responses_api: user explicit value > template value > None (auto)
    let s = store().map_err(stringify)?;

    let responses_api = if let Some(ref val) = input.responses_api {
        Some(ResponsesApiSupport::parse(val).map_err(stringify)?)
    } else if let Some(tid) = input.template_id.as_deref() {
        s.get_template(tid).await.ok().and_then(|t| t.responses_api)
    } else {
        None
    };
    s.create_instance(NewProviderInstance {
        agent_id: input.agent_id,
        agent_ids: input.agent_ids,
        template_id: input.template_id,
        name,
        remark: trim_optional(input.remark),
        base_url,
        protocol_type: ProtocolType::parse(&input.protocol_type).map_err(stringify)?,
        auth_type: input.auth_type,
        auth_header: input.auth_header,
        api_key,
        extra_headers: input.extra_headers,
        responses_api,
    })
    .await
    .map(|inst| {
        if let Ok(s) = store() {
            log_activity(
                &s,
                "provider.created",
                "provider",
                Some(&inst.id),
                Some(&inst.name),
                None,
            );
        }
        inst
    })
    .map_err(stringify)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProviderInstanceRequest {
    pub id: String,
    #[serde(default)]
    pub agent_ids: Option<Vec<String>>,
    pub name: String,
    pub remark: Option<String>,
    pub base_url: String,
    pub protocol_type: String,
    pub auth_type: String,
    pub auth_header: String,
    pub api_key: Option<String>,
    #[serde(default)]
    pub extra_headers: Option<HashMap<String, String>>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub responses_api: Option<String>,
}

#[tauri::command]
pub async fn update_provider_instance(
    input: UpdateProviderInstanceRequest,
) -> std::result::Result<ProviderInstance, String> {
    let api_key = trim_optional(input.api_key);
    let store = store().map_err(stringify)?;
    if api_key.is_none() && input.auth_type == "api-key" {
        let existing = store.get_instance(&input.id).await.map_err(stringify)?;
        secret_store()
            .map_err(stringify)?
            .get_secret(&existing.key_ref)
            .await
            .map_err(|_| {
                "API Key is required because this provider has no saved key.".to_string()
            })?;
    }
    // Parse responses_api if provided: Some → override, None → don't touch
    let responses_api = input
        .responses_api
        .as_deref()
        .map(ResponsesApiSupport::parse)
        .transpose()
        .map_err(stringify)?;
    store
        .update_instance(UpdateProviderInstance {
            id: input.id,
            agent_ids: input.agent_ids,
            name: input.name.trim().to_string(),
            remark: trim_optional(input.remark),
            base_url: input.base_url.trim().to_string(),
            protocol_type: ProtocolType::parse(&input.protocol_type).map_err(stringify)?,
            auth_type: input.auth_type,
            auth_header: input.auth_header,
            api_key,
            extra_headers: input.extra_headers,
            enabled: input.enabled,
            responses_api,
        })
        .await
        .map(|inst| {
            log_activity(
                &store,
                "provider.updated",
                "provider",
                Some(&inst.id),
                Some(&inst.name),
                None,
            );
            inst
        })
        .map_err(stringify)
}

#[tauri::command]
pub async fn delete_provider_instance(id: String) -> std::result::Result<(), String> {
    let store = store().map_err(stringify)?;
    let instance = store.get_instance(&id).await.map_err(stringify)?;
    let name = instance.name;
    store.delete_instance(&id).await.map_err(stringify)?;
    let _ = store
        .secret_store_ref()
        .delete_secret(&crate::gateway_integration::workbuddy_ref(&id))
        .await;
    log_activity(
        &store,
        "provider.deleted",
        "provider",
        Some(&id),
        Some(&name),
        None,
    );
    Ok(())
}

#[tauri::command]
pub async fn list_provider_instances(
    agent_id: String,
) -> std::result::Result<Vec<ProviderInstance>, String> {
    store()
        .map_err(stringify)?
        .list_instances(&agent_id)
        .await
        .map_err(stringify)
}

/// All provider instances across every agent — for the overview panel, which
/// is not scoped to a single agent.
#[tauri::command]
pub async fn list_all_provider_instances() -> std::result::Result<Vec<ProviderInstance>, String> {
    store()
        .map_err(stringify)?
        .list_all_instances()
        .await
        .map_err(stringify)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretPreview {
    pub has_secret: bool,
    pub preview: Option<String>,
}

#[tauri::command]
pub async fn get_provider_secret_preview(
    provider_instance_id: String,
) -> std::result::Result<SecretPreview, String> {
    let store = store().map_err(stringify)?;
    let instance = store
        .get_instance(&provider_instance_id)
        .await
        .map_err(stringify)?;
    let secret = secret_store()
        .map_err(stringify)?
        .get_secret(&instance.key_ref)
        .await
        .ok();
    Ok(SecretPreview {
        has_secret: secret.is_some(),
        preview: secret.as_deref().map(mask_secret),
    })
}

#[tauri::command]
pub async fn reveal_provider_key(
    provider_instance_id: String,
) -> std::result::Result<String, &'static str> {
    let store = store().map_err(|_| "unavailable")?;
    let instance = store
        .get_instance(&provider_instance_id)
        .await
        .map_err(|_| "unavailable")?;
    store
        .secret_store_ref()
        .get_secret(&instance.key_ref)
        .await
        .map_err(|_| "unavailable")
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddModelRequest {
    pub provider_instance_id: String,
    pub display_name: String,
    pub model_name: String,
    #[serde(default)]
    pub capability_tags: Vec<String>,
    pub context_window: Option<i64>,
    #[serde(default = "default_true")]
    pub support_stream: bool,
    #[serde(default = "default_true")]
    pub support_tool: bool,
    #[serde(default)]
    pub support_vision: bool,
}

fn default_true() -> bool {
    true
}

#[tauri::command]
pub async fn add_model(input: AddModelRequest) -> std::result::Result<Model, String> {
    let model_name = input.model_name.trim().to_string();
    if model_name.is_empty() {
        return Err("model name is required".into());
    }
    let display_name = if input.display_name.trim().is_empty() {
        model_name.clone()
    } else {
        input.display_name.trim().to_string()
    };
    store()
        .map_err(stringify)?
        .add_model(NewModel {
            provider_instance_id: input.provider_instance_id,
            display_name,
            model_name,
            capability_tags: input.capability_tags,
            context_window: input.context_window,
            support_stream: input.support_stream,
            support_tool: input.support_tool,
            support_vision: input.support_vision,
        })
        .await
        .map_err(stringify)
}

#[tauri::command]
pub async fn list_models(provider_instance_id: String) -> std::result::Result<Vec<Model>, String> {
    store()
        .map_err(stringify)?
        .list_models(&provider_instance_id)
        .await
        .map_err(stringify)
}

#[tauri::command]
pub async fn delete_model(id: String) -> std::result::Result<(), String> {
    store()
        .map_err(stringify)?
        .delete_model(&id)
        .await
        .map_err(stringify)
}

/// A model surfaced by `GET {baseUrl}/models`. Not yet persisted — the UI lets
/// the user pick which discovered models to keep.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredModel {
    pub display_name: String,
    pub model_name: String,
}

/// Stateless model discovery against `{baseUrl}{path}` (default `/models`).
///
/// This is *discovery only* — a plain authenticated GET, not the Gateway proxy.
/// Accepts the OpenAI-compatible `{ "data": [{ "id": "..." }] }` shape and a
/// bare `[ { "id": "..." } ]` array. On any failure the UI falls back to manual
/// model entry, so errors are returned as strings rather than panicking.
///
/// Shared by [`discover_models`] (reads a saved instance's key by reference) and
/// [`probe_models`] (stateless — key passed in, nothing persisted). The latter
/// replaces the old create→discover→delete transient-instance hack.
async fn probe(
    base_url: &str,
    api_key: Option<&str>,
    auth_header: &str,
    model_discovery_path: Option<&str>,
    extra_headers: Option<&HashMap<String, String>>,
) -> std::result::Result<Vec<DiscoveredModel>, String> {
    let base = base_url.trim_end_matches('/');
    let path = model_discovery_path
        .filter(|p| !p.trim().is_empty())
        .unwrap_or("/models");
    let url = if path == "/models"
        && auth_header.eq_ignore_ascii_case("x-api-key")
        && !base.ends_with("/v1")
    {
        format!("{base}/v1/models")
    } else {
        format!("{base}/{}", path.trim_start_matches('/'))
    };

    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .map_err(stringify)?;

    let mut request = client.get(&url);
    if let Some(key) = api_key.filter(|k| !k.is_empty()) {
        // Most OpenAI-compatible providers use a Bearer token; Anthropic uses
        // x-api-key. Honor whatever auth header the instance declares.
        if auth_header.eq_ignore_ascii_case("authorization") {
            request = request.bearer_auth(key);
        } else {
            request = request.header(auth_header, key);
        }
    }
    if let Some(headers) = extra_headers {
        for (name, value) in headers {
            request = request.header(name.as_str(), value.as_str());
        }
    }

    if auth_header.eq_ignore_ascii_case("x-api-key")
        && !extra_headers.is_some_and(|h| {
            h.keys()
                .any(|k| k.eq_ignore_ascii_case("anthropic-version"))
        })
    {
        request = request.header("anthropic-version", "2023-06-01");
    }
    let mut models = std::collections::BTreeMap::new();
    let mut cursors = std::collections::HashSet::new();
    let mut after: Option<String> = None;
    loop {
        let mut page = request.try_clone().ok_or("invalid model request")?;
        if let Some(cursor) = &after {
            page = page.query(&[("after_id", cursor)]);
        }
        let response = page
            .send()
            .await
            .map_err(|_| "model discovery request failed")?;
        if !response.status().is_success() {
            return Err(format!(
                "model discovery returned HTTP {}",
                response.status().as_u16()
            ));
        }
        let body = response
            .json::<serde_json::Value>()
            .await
            .map_err(|_| "invalid model discovery response")?;
        let items = body
            .get("data")
            .or_else(|| body.get("models"))
            .unwrap_or(&body)
            .as_array()
            .ok_or("missing model list")?;
        for item in items {
            let Some(id) = item
                .get("id")
                .or_else(|| item.get("name"))
                .unwrap_or(item)
                .as_str()
                .map(str::trim)
                .filter(|id| !id.is_empty())
            else {
                continue;
            };
            let label = item
                .get("display_name")
                .or_else(|| item.get("displayName"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(id);
            models
                .entry(id.to_owned())
                .or_insert_with(|| DiscoveredModel {
                    display_name: label.to_owned(),
                    model_name: id.to_owned(),
                });
        }
        if body["has_more"] != true {
            return Ok(models.into_values().collect());
        }
        let cursor = body["last_id"].as_str().ok_or("missing model cursor")?;
        if cursors.len() >= 100 || !cursors.insert(cursor.to_owned()) {
            return Err("invalid model pagination".into());
        }
        after = Some(cursor.to_owned());
    }
}

/// Discover models for an already-saved provider instance (edit flow). Reads the
/// stored key by reference.
#[tauri::command]
pub async fn discover_models(
    provider_instance_id: String,
) -> std::result::Result<Vec<DiscoveredModel>, String> {
    let store = store().map_err(stringify)?;
    let instance = store
        .get_instance(&provider_instance_id)
        .await
        .map_err(stringify)?;

    let secret_store = secret_store().map_err(stringify)?;
    let api_key = secret_store.get_secret(&instance.key_ref).await.ok();
    let extra_headers = match instance.headers_ref.as_deref() {
        None => None,
        Some(headers_ref) => match secret_store.get_secret(headers_ref).await.ok() {
            None => None,
            Some(json) => serde_json::from_str::<HashMap<String, String>>(&json).ok(),
        },
    };

    probe(
        &instance.base_url,
        api_key.as_deref(),
        &instance.auth_header,
        None,
        extra_headers.as_ref(),
    )
    .await
}

/// Stateless probe — discover models *without* persisting an instance. Used by
/// the add-provider flow before save, replacing the old transient-instance hack.
/// Doubles as a connection test: success ⇒ the provider is reachable.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbeModelsRequest {
    pub base_url: String,
    #[serde(default)]
    pub api_key: Option<String>,
    pub auth_header: String,
    #[serde(default)]
    pub model_discovery_path: Option<String>,
    #[serde(default)]
    pub extra_headers: Option<HashMap<String, String>>,
}

#[tauri::command]
pub async fn probe_models(
    input: ProbeModelsRequest,
) -> std::result::Result<Vec<DiscoveredModel>, String> {
    let base_url = input.base_url.trim();
    if base_url.is_empty() {
        return Err("base URL is required".into());
    }
    probe(
        base_url,
        input.api_key.as_deref(),
        &input.auth_header,
        input.model_discovery_path.as_deref(),
        input.extra_headers.as_ref(),
    )
    .await
}

/// Replace the full model set for an instance in one call (id-preserving upsert
/// by model_name). Replaces the frontend's serial `add_model` loop.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetModelInput {
    pub display_name: String,
    pub model_name: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetModelsRequest {
    pub provider_instance_id: String,
    pub models: Vec<SetModelInput>,
}

#[tauri::command]
pub async fn set_models(input: SetModelsRequest) -> std::result::Result<Vec<Model>, String> {
    let models = input
        .models
        .into_iter()
        .map(|m| NewModel {
            provider_instance_id: input.provider_instance_id.clone(),
            display_name: m.display_name,
            model_name: m.model_name,
            capability_tags: Vec::new(),
            context_window: None,
            support_stream: true,
            support_tool: true,
            support_vision: false,
        })
        .collect::<Vec<_>>();
    store()
        .map_err(stringify)?
        .set_models(&input.provider_instance_id, models)
        .await
        .map_err(stringify)
}

pub(crate) async fn harness_key(
    secrets: &impl SecretStore,
    provider: &ProviderInstance,
) -> std::result::Result<String, &'static str> {
    if !provider.serves_agent("deepseek-harness")
        || !provider.enabled
        || !reqwest::Url::parse(&provider.base_url).is_ok_and(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.has_host()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
        })
    {
        return Err("provider");
    }
    // SQLite reserves a reference even when no custom headers are stored.
    if let Some(reference) = &provider.headers_ref {
        match secrets.get_secret(reference).await {
            Err(agentacle_core::AgentacleError::Secret(reason))
                if reason == format!("secret reference not found: {reference}") => {}
            Ok(raw)
                if serde_json::from_str::<HashMap<String, String>>(&raw)
                    .is_ok_and(|headers| headers.is_empty()) => {}
            _ => return Err("provider"),
        }
    }
    let key = secrets
        .get_secret(&provider.key_ref)
        .await
        .map_err(|_| "provider")?;
    if key.trim().is_empty() {
        return Err("provider");
    }
    Ok(key)
}

#[tauri::command]
pub async fn apply_harness_models(
    provider_instance_id: String,
    model_names: Vec<String>,
    base_url: String,
) -> std::result::Result<usize, &'static str> {
    use agentacle_agent_adapters::JsonAgentAdapter;
    use agentacle_core::AgentacleError;

    let store = store().map_err(|_| "provider")?;
    let provider = store
        .get_instance(&provider_instance_id)
        .await
        .map_err(|_| "provider")?;
    if provider.base_url != base_url {
        return Err("provider");
    }
    let mut models = store
        .list_models(&provider.id)
        .await
        .map_err(|_| "provider")?;
    models.retain(|model| model.enabled);
    if models.is_empty() || models.iter().map(|m| &m.model_name).ne(model_names.iter()) {
        return Err("provider");
    }
    let key = harness_key(store.secret_store_ref(), &provider).await?;
    JsonAgentAdapter::deepseek_harness()
        .map_err(|_| "write")?
        .apply_harness_models(&provider, &models, &key)
        .await
        .map_err(|err| match err {
            AgentacleError::NotFound(_) => "missing",
            AgentacleError::Validation(_) => "provider",
            AgentacleError::Unsupported(_) | AgentacleError::Serialization(_) => "format",
            AgentacleError::Storage(_) => "rollback",
            _ => "write",
        })?;
    Ok(models.len())
}

#[tauri::command]
pub async fn apply_workbuddy_models(
    provider_instance_id: String,
    model_names: Vec<String>,
    via_gateway: bool,
) -> std::result::Result<usize, &'static str> {
    use agentacle_agent_adapters::JsonAgentAdapter;
    use agentacle_core::AgentacleError;

    static APPLY: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = APPLY.lock().await;
    let store = store().map_err(|_| "provider")?;
    let provider = store
        .get_instance(&provider_instance_id)
        .await
        .map_err(|_| "provider")?;
    if !provider.serves_agent("workbuddy")
        || !provider.enabled
        || provider.protocol_type != ProtocolType::OpenaiCompatible
        || provider.auth_type != "api-key"
        || !provider.auth_header.eq_ignore_ascii_case("Authorization")
        || !reqwest::Url::parse(&provider.base_url).is_ok_and(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.has_host()
                && url.username().is_empty()
                && url.password().is_none()
        })
    {
        return Err("provider");
    }
    let mut models = store
        .list_models(&provider.id)
        .await
        .map_err(|_| "provider")?;
    models.retain(|model| model.enabled);
    if models.is_empty() || models.iter().map(|m| &m.model_name).ne(model_names.iter()) {
        return Err("provider");
    }
    let key = store
        .secret_store_ref()
        .get_secret(&provider.key_ref)
        .await
        .map_err(|_| "provider")?;
    let (url, credential) = if via_gateway {
        let url = crate::gateway_integration::workbuddy_url().ok_or("gateway")?;
        let reference = crate::gateway_integration::workbuddy_ref(&provider.id);
        let secrets = store.secret_store_ref();
        let proof = match secrets.get_secret(&reference).await {
            Ok(value) if !value.is_empty() => value,
            _ => {
                let value = uuid::Uuid::new_v4().to_string();
                secrets
                    .set_secret(&reference, &value)
                    .await
                    .map_err(|_| "gateway")?;
                value
            }
        };
        (url, format!("{}.{}", provider.id, proof))
    } else {
        (provider.base_url, key)
    };
    JsonAgentAdapter::workbuddy()
        .map_err(|_| "write")?
        .apply_workbuddy_models(&models, &url, &credential)
        .await
        .map_err(|err| match err {
            AgentacleError::NotFound(_) => "missing",
            AgentacleError::Serialization(_) | AgentacleError::Unsupported(_) => "format",
            _ => "write",
        })?;
    Ok(models.len())
}

/// Masked preview of a provider instance's extra headers (names + masked
/// values), mirroring `get_provider_secret_preview`. Lets the edit form show
/// which custom headers are configured without exposing raw values.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderHeadersPreview {
    pub has_headers: bool,
    /// header name → masked value (keeps the last 4 chars, like the key preview).
    pub headers: HashMap<String, String>,
}

#[tauri::command]
pub async fn get_provider_headers_preview(
    provider_instance_id: String,
) -> std::result::Result<ProviderHeadersPreview, String> {
    let store = store().map_err(stringify)?;
    let instance = store
        .get_instance(&provider_instance_id)
        .await
        .map_err(stringify)?;
    let Some(headers_ref) = instance.headers_ref.as_deref() else {
        return Ok(ProviderHeadersPreview {
            has_headers: false,
            headers: HashMap::new(),
        });
    };
    let secret_store = secret_store().map_err(stringify)?;
    let json = secret_store
        .get_secret(headers_ref)
        .await
        .map_err(stringify)?;
    let map: HashMap<String, String> = serde_json::from_str(&json)
        .map_err(|err| format!("extra headers were not valid JSON: {err}"))?;
    let headers: HashMap<String, String> = map
        .into_iter()
        .map(|(name, value)| (name, mask_secret(&value)))
        .collect();
    Ok(ProviderHeadersPreview {
        has_headers: !headers.is_empty(),
        headers,
    })
}

// ── Runtime commands ────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateRuntimeRequest {
    pub agent_id: String,
    pub name: String,
    pub provider_instance_id: String,
    #[serde(default)]
    pub model_id: String,
    /// Per-role model map (Claude: sonnet/opus/haiku/fable → model name).
    #[serde(default)]
    pub role_models: RoleModelMap,
    #[serde(default)]
    pub is_default: bool,
}

#[tauri::command]
pub async fn create_runtime(
    app: tauri::AppHandle,
    input: CreateRuntimeRequest,
) -> std::result::Result<Runtime, String> {
    let name = input.name.trim().to_string();
    if name.is_empty() {
        return Err("runtime name is required".into());
    }
    let store = store().map_err(stringify)?;
    let agent_id = input.agent_id.clone();
    let model_id = resolve_runtime_model_id(
        &store,
        &agent_id,
        &input.provider_instance_id,
        input.model_id,
        &input.role_models,
    )
    .await
    .map_err(stringify)?;
    store
        .create_runtime(NewRuntime {
            agent_id,
            name,
            provider_instance_id: input.provider_instance_id,
            model_id,
            role_models: input.role_models,
            is_default: input.is_default,
        })
        .await
        .map(|rt| {
            log_activity(
                &store,
                "runtime.created",
                "runtime",
                Some(&rt.id),
                Some(&rt.name),
                None,
            );
            rt
        })
        .map_err(stringify)
        .and_then(|rt| {
            // Fire-and-forget: keep tray menu and tooltip in sync.
            tauri::async_runtime::spawn(async move {
                let _ = crate::tray::rebuild_tray_menu(app.clone()).await;
                let _ = crate::tray::update_tray_tooltip(app);
            });
            Ok(rt)
        })
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateRuntimeRequest {
    pub id: String,
    pub name: String,
    pub provider_instance_id: String,
    #[serde(default)]
    pub model_id: String,
    #[serde(default)]
    pub role_models: RoleModelMap,
}

#[tauri::command]
pub async fn update_runtime(
    app: tauri::AppHandle,
    input: UpdateRuntimeRequest,
) -> std::result::Result<Runtime, String> {
    let store = store().map_err(stringify)?;
    let agent_id = store
        .get_runtime(&input.id)
        .await
        .map_err(stringify)?
        .agent_id;
    let model_id = resolve_runtime_model_id(
        &store,
        &agent_id,
        &input.provider_instance_id,
        input.model_id,
        &input.role_models,
    )
    .await
    .map_err(stringify)?;
    store
        .update_runtime(UpdateRuntime {
            id: input.id,
            name: input.name.trim().to_string(),
            provider_instance_id: input.provider_instance_id,
            model_id,
            role_models: input.role_models,
        })
        .await
        .map(|rt| {
            log_activity(
                &store,
                "runtime.updated",
                "runtime",
                Some(&rt.id),
                Some(&rt.name),
                None,
            );
            rt
        })
        .map_err(stringify)
        .and_then(|rt| {
            // Fire-and-forget: keep tray menu and tooltip in sync.
            tauri::async_runtime::spawn(async move {
                let _ = crate::tray::rebuild_tray_menu(app.clone()).await;
                let _ = crate::tray::update_tray_tooltip(app);
            });
            Ok(rt)
        })
}

/// Return `model_id` if non-empty, else derive it from the runtime's
/// `role_models` map (primary role first, then any role).  Returns `None` when
/// no model is configured, which is valid for API proxy providers that only
/// need an address + key.
async fn resolve_runtime_model_id(
    store: &Store,
    agent_id: &str,
    provider_instance_id: &str,
    model_id: String,
    role_models: &RoleModelMap,
) -> Result<Option<String>> {
    if agent_id == "deepseek-harness" {
        let provider = store.get_instance(provider_instance_id).await?;
        let selected = role_models.get("default");
        let models = store.list_models(provider_instance_id).await?;
        return models
            .into_iter()
            .find(|m| {
                provider.serves_agent(agent_id)
                    && provider.enabled
                    && m.enabled
                    && role_models.len() == 1
                    && selected == Some(&m.model_name)
                    && (model_id.is_empty() || model_id == m.id)
            })
            .map(|m| Some(m.id))
            .ok_or_else(|| {
                agentacle_core::AgentacleError::Validation(
                    "Unavailable Harness provider or model".into(),
                )
            });
    }
    if !model_id.trim().is_empty() {
        return Ok(Some(model_id));
    }
    let models = store.list_models(provider_instance_id).await?;
    // Prefer the agent's primary role model name so the FK points to the model
    // that actually drives most requests (Claude: sonnet, Codex: default).
    let primary_role = agentacle_gateway::primary_role_for_agent(agent_id);
    if let Some(primary_name) = role_models
        .get(primary_role)
        .filter(|v| !v.trim().is_empty())
    {
        if let Some(m) = models.iter().find(|m| m.model_name == *primary_name) {
            return Ok(Some(m.id.clone()));
        }
    }
    // Next, try any role with a non-empty model name.
    for (role, name) in role_models.iter() {
        if agentacle_gateway::is_route(role) {
            continue;
        }
        if let Some(m) = models.iter().find(|mm| mm.model_name == *name) {
            return Ok(Some(m.id.clone()));
        }
    }
    // No model configured — valid for provider-agnostic runtimes.
    Ok(None)
}

#[tauri::command]
pub async fn delete_runtime(app: tauri::AppHandle, id: String) -> std::result::Result<(), String> {
    let store = store().map_err(stringify)?;
    let name = store
        .get_runtime(&id)
        .await
        .map(|r| r.name)
        .unwrap_or_default();
    store.delete_runtime(&id).await.map_err(stringify)?;
    log_activity(
        &store,
        "runtime.deleted",
        "runtime",
        Some(&id),
        Some(&name),
        None,
    );
    // Fire-and-forget: keep tray menu and tooltip in sync.
    tauri::async_runtime::spawn(async move {
        let _ = crate::tray::rebuild_tray_menu(app.clone()).await;
        let _ = crate::tray::update_tray_tooltip(app);
    });
    Ok(())
}

#[tauri::command]
pub async fn list_runtimes(agent_id: String) -> std::result::Result<Vec<Runtime>, String> {
    store()
        .map_err(stringify)?
        .list_runtimes(&agent_id)
        .await
        .map_err(stringify)
}

/// Result of switching to a runtime.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UseRuntimeResult {
    pub runtime_id: String,
    pub message: String,
    /// True when the local Gateway is available for wrapper-launched sessions.
    pub via_gateway: bool,
}

/// Core runtime-switching logic. Returns `(runtime_id, runtime_name, via_gateway)`.
///
/// Shared by the Tauri command and the system tray menu handler.
pub async fn switch_runtime(runtime_id: &str) -> Result<(String, String, bool)> {
    let store = store()?;

    let runtime = store.get_runtime(runtime_id).await?;
    let instance = store.get_instance(&runtime.provider_instance_id).await?;
    if let Some(ref model_id) = runtime.model_id {
        let _model = store.get_model(model_id).await?;
    }
    let secret_store = secret_store()?;
    secret_store
        .get_secret(&instance.key_ref)
        .await
        .map_err(|_| {
            agentacle_core::AgentacleError::Io(format!(
                "provider '{}' is missing its API Key. Edit the provider and enter the API Key again.",
                instance.name
            ))
        })?;

    store.set_default_runtime(runtime_id).await?;

    log_activity(
        &store,
        "runtime.activated",
        "runtime",
        Some(runtime_id),
        Some(&runtime.name),
        None,
    );

    let via_gateway = crate::gateway_integration::is_running();
    Ok((runtime_id.to_string(), runtime.name, via_gateway))
}

/// Switch to a runtime (Tauri command).
///
/// Sets the runtime as Agentacle's default only. Official CLI configuration files
/// are left untouched; wrapper launchers such as `agt claude` read this default,
/// start the Gateway, and inject the required environment for that child process.
#[tauri::command]
pub async fn use_runtime(
    app: tauri::AppHandle,
    runtime_id: String,
) -> std::result::Result<UseRuntimeResult, String> {
    let (id, name, via_gateway) = switch_runtime(&runtime_id).await.map_err(stringify)?;

    // Keep the tray menu and tooltip in sync.
    let _ = crate::tray::rebuild_tray_menu(app.clone()).await;
    let _ = crate::tray::update_tray_tooltip(app);

    Ok(UseRuntimeResult {
        runtime_id: id,
        message: format!(
            "Default runtime set to {}. Launch with the Agentacle wrapper for it to take effect.",
            name
        ),
        via_gateway,
    })
}

/// List Gateway request logs (newest first) with pagination and optional filters.
#[tauri::command]
pub async fn list_request_logs(
    limit: Option<i64>,
    offset: Option<i64>,
    date_start: Option<String>,
    date_end: Option<String>,
    status: Option<String>,
    tz_offset_minutes: Option<i32>,
    scope: Option<agentacle_store::RequestScope>,
) -> std::result::Result<Vec<agentacle_core::RequestLog>, String> {
    store()
        .map_err(stringify)?
        .list_scoped_requests(
            limit.unwrap_or(50),
            offset.unwrap_or(0),
            date_start.as_deref(),
            date_end.as_deref(),
            status.as_deref(),
            tz_offset_minutes,
            &scope.unwrap_or_default(),
        )
        .map_err(stringify)
}

/// Count Gateway request logs with optional filters (for pagination totals).
#[tauri::command]
pub async fn count_request_logs(
    date_start: Option<String>,
    date_end: Option<String>,
    status: Option<String>,
    tz_offset_minutes: Option<i32>,
    scope: Option<agentacle_store::RequestScope>,
) -> std::result::Result<i64, String> {
    store()
        .map_err(stringify)?
        .count_scoped_requests(
            date_start.as_deref(),
            date_end.as_deref(),
            status.as_deref(),
            tz_offset_minutes,
            &scope.unwrap_or_default(),
        )
        .map_err(stringify)
}

/// Aggregated request log stats for a date range (total, success count, avg latency).
#[tauri::command]
pub async fn get_request_log_stats(
    date_start: Option<String>,
    date_end: Option<String>,
    tz_offset_minutes: Option<i32>,
) -> std::result::Result<agentacle_core::RequestLogStats, String> {
    store()
        .map_err(stringify)?
        .get_request_log_stats(
            date_start.as_deref(),
            date_end.as_deref(),
            tz_offset_minutes,
        )
        .map_err(stringify)
}

/// Aggregate request token usage by user-visible activity/session.
#[tauri::command]
pub async fn list_activity_usage(
    limit: Option<i64>,
    offset: Option<i64>,
    date_start: Option<String>,
    date_end: Option<String>,
    status: Option<String>,
    tz_offset_minutes: Option<i32>,
    scope: Option<agentacle_store::RequestScope>,
) -> std::result::Result<Vec<ActivityUsageRow>, String> {
    store()
        .map_err(stringify)?
        .list_scoped_usage(
            limit.unwrap_or(20),
            offset.unwrap_or(0),
            date_start.as_deref(),
            date_end.as_deref(),
            status.as_deref(),
            tz_offset_minutes,
            &scope.unwrap_or_default(),
        )
        .map_err(stringify)
}

/// Count activity usage groups (matching the GROUP BY in list_activity_usage).
#[tauri::command]
pub async fn count_activity_usage(
    date_start: Option<String>,
    date_end: Option<String>,
    status: Option<String>,
    tz_offset_minutes: Option<i32>,
    scope: Option<agentacle_store::RequestScope>,
) -> std::result::Result<i64, String> {
    store()
        .map_err(stringify)?
        .count_scoped_usage(
            date_start.as_deref(),
            date_end.as_deref(),
            status.as_deref(),
            tz_offset_minutes,
            &scope.unwrap_or_default(),
        )
        .map_err(stringify)
}

/// List recent activity (audit) logs (newest first).
#[tauri::command]
pub async fn list_activity_logs(
    limit: Option<i64>,
    offset: Option<i64>,
) -> std::result::Result<Vec<agentacle_core::ActivityLog>, String> {
    store()
        .map_err(stringify)?
        .list_activity_logs(limit.unwrap_or(20), offset.unwrap_or(0))
        .map_err(stringify)
}

/// Count total activity log entries.
#[tauri::command]
pub async fn count_activity_logs() -> std::result::Result<i64, String> {
    store()
        .map_err(stringify)?
        .count_activity_logs()
        .map_err(stringify)
}

/// Health check: probe the provider's base URL to verify connectivity.
/// Reuses the same auth logic as `probe()` but only checks reachability,
/// not model list parsing. Returns latency and HTTP status.
#[tauri::command]
pub async fn check_provider_health(
    provider_instance_id: String,
) -> std::result::Result<agentacle_core::ProviderHealthCheck, String> {
    let store = store().map_err(stringify)?;
    let instance = store
        .get_instance(&provider_instance_id)
        .await
        .map_err(stringify)?;
    let secret_store = secret_store().map_err(stringify)?;
    let api_key = secret_store.get_secret(&instance.key_ref).await.ok();
    let extra_headers = match instance.headers_ref.as_deref() {
        None => None,
        Some(headers_ref) => match secret_store.get_secret(headers_ref).await.ok() {
            None => None,
            Some(json) => serde_json::from_str::<HashMap<String, String>>(&json).ok(),
        },
    };

    let base = instance.base_url.trim_end_matches('/');
    // Try a simple GET to the base URL; most APIs return something at root.
    let url = format!("{base}/");

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .build()
        .map_err(stringify)?;

    let mut request = client.get(&url);
    if let Some(key) = api_key.as_deref().filter(|k| !k.is_empty()) {
        if instance.auth_header.eq_ignore_ascii_case("authorization") {
            request = request.bearer_auth(key);
        } else {
            request = request.header(&instance.auth_header, key);
        }
    }
    if let Some(headers) = extra_headers.as_ref() {
        for (name, value) in headers {
            request = request.header(name.as_str(), value.as_str());
        }
    }

    let start = std::time::Instant::now();
    match request.send().await {
        Ok(response) => {
            let latency_ms = start.elapsed().as_millis() as u64;
            Ok(agentacle_core::ProviderHealthCheck {
                ok: true,
                status: Some(response.status().as_u16()),
                latency_ms,
                error: None,
            })
        }
        Err(err) => {
            let latency_ms = start.elapsed().as_millis() as u64;
            Ok(agentacle_core::ProviderHealthCheck {
                ok: false,
                status: None,
                latency_ms,
                error: Some(err.to_string()),
            })
        }
    }
}

/// Quick toggle of a provider instance's `enabled` flag.
#[tauri::command]
pub async fn toggle_provider_instance(
    id: String,
    enabled: bool,
) -> std::result::Result<ProviderInstance, String> {
    store()
        .map_err(stringify)?
        .toggle_instance(&id, enabled)
        .await
        .map(|inst| {
            if let Ok(s) = store() {
                let detail = if enabled { "enabled" } else { "disabled" };
                log_activity(
                    &s,
                    "provider.toggled",
                    "provider",
                    Some(&inst.id),
                    Some(&inst.name),
                    Some(detail),
                );
            }
            inst
        })
        .map_err(stringify)
}

/// Check which runtimes would be affected by disabling a provider instance.
/// Returns the list of runtimes that reference this provider.
#[tauri::command]
pub async fn check_provider_disable_impact(
    provider_instance_id: String,
) -> std::result::Result<Vec<Runtime>, String> {
    let store = store().map_err(stringify)?;
    let instance = store
        .get_instance(&provider_instance_id)
        .await
        .map_err(stringify)?;
    let mut affected = Vec::new();
    for agent in instance.agent_ids {
        let plans = store.list_runtimes(&agent).await.map_err(stringify)?;
        affected.extend(
            plans
                .into_iter()
                .filter(|r| r.provider_instance_id == provider_instance_id),
        );
    }
    Ok(affected)
}

// ── Usage analytics commands ─────────────────────────────────────────────

/// Fetch distinct dimension values for the analytics filter bar.
#[tauri::command]
pub async fn get_filter_options() -> std::result::Result<FilterOptions, String> {
    store()
        .map_err(stringify)?
        .get_filter_options()
        .map_err(stringify)
}

/// Aggregated usage summary for the analytics KPI cards.
#[tauri::command]
pub async fn get_usage_summary(filters: UsageFilters) -> std::result::Result<UsageSummary, String> {
    store()
        .map_err(stringify)?
        .get_usage_summary(&filters)
        .map_err(stringify)
}

/// Per-provider usage totals over a filtered window, for the overview panel.
#[tauri::command]
pub async fn get_usage_by_provider(
    filters: UsageFilters,
) -> std::result::Result<Vec<ProviderUsageRow>, String> {
    store()
        .map_err(stringify)?
        .get_usage_by_provider(&filters)
        .map_err(stringify)
}

/// Time-series trend data for the analytics trend charts.
#[tauri::command]
pub async fn get_usage_trend(
    filters: UsageFilters,
    granularity: TimeGranularity,
) -> std::result::Result<Vec<TrendPoint>, String> {
    store()
        .map_err(stringify)?
        .get_usage_trend(&filters, &granularity)
        .map_err(stringify)
}

// ── Helpers ─────────────────────────────────────────────────────────────

/// Fire-and-forget activity log. Never fails the caller.
fn log_activity(
    store: &Store,
    action: &str,
    target_type: &str,
    target_id: Option<&str>,
    target_name: Option<&str>,
    detail: Option<&str>,
) {
    let _ = store.record_activity_log(&NewActivityLog {
        action: action.to_string(),
        target_type: target_type.to_string(),
        target_id: target_id.map(str::to_string),
        target_name: target_name.map(str::to_string),
        detail: detail.map(str::to_string),
    });
}

fn stringify(err: impl std::fmt::Display) -> String {
    err.to_string()
}

fn trim_optional(value: Option<String>) -> Option<String> {
    value.and_then(|item| {
        let trimmed = item.trim().to_string();
        (!trimmed.is_empty()).then_some(trimmed)
    })
}

fn mask_secret(value: &str) -> String {
    let chars: Vec<char> = value.chars().collect();
    let len = chars.len();
    if len <= 8 {
        return "*".repeat(len);
    }
    let head: String = chars.iter().take(6).collect();
    let tail_len = if len > 20 { 6 } else { 4 };
    let tail: String = chars[len - tail_len..].iter().collect();
    format!("{head}...{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentacle_core::ProviderStore;
    use agentacle_secret_store::ResilientSecretStore;
    use agentacle_store::SqliteStore;

    /// The bundled resource directory, relative to this crate's manifest.
    fn resource_dir() -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources")
    }

    /// Build an in-memory-equivalent store with a throwaway encrypted fallback.
    fn test_store(tmp: &std::path::Path) -> SqliteStore<ResilientSecretStore> {
        let secret = ResilientSecretStore::new(&tmp.join("s.sqlite3"), &tmp.join("s.key")).unwrap();
        SqliteStore::in_memory(secret).unwrap()
    }

    #[tokio::test]
    async fn harness_provider_accepts_reserved_header_reference_only() {
        let secrets = agentacle_secret_store::MemorySecretStore::default();
        let store = SqliteStore::in_memory(secrets.clone()).unwrap();
        let agent = builtin_agents()
            .into_iter()
            .find(|a| a.id == "deepseek-harness")
            .unwrap();
        store.upsert_agent(&agent).unwrap();
        let p = store
            .create_instance(NewProviderInstance {
                agent_id: agent.id,
                agent_ids: None,
                template_id: None,
                name: "Local".into(),
                remark: None,
                base_url: "https://example.invalid/v1".into(),
                protocol_type: agent.protocol_type,
                auth_type: "api-key".into(),
                auth_header: "Authorization".into(),
                api_key: Some("fixture".into()),
                extra_headers: None,
                responses_api: None,
            })
            .await
            .unwrap();
        let reference = p.headers_ref.as_deref().unwrap();
        assert!(harness_key(&secrets, &p).await.is_ok());
        secrets
            .set_secret(reference, r#"{"Extra":"fixture"}"#)
            .await
            .unwrap();
        assert!(harness_key(&secrets, &p).await.is_err());
    }

    #[tokio::test]
    async fn provider_models_are_paginated_and_deduplicated() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for (path, body) in [
                (
                    "/v1/models",
                    r#"{"data":[{"id":"a","display_name":"A"}],"has_more":true,"last_id":"a"}"#,
                ),
                (
                    "/v1/models?after_id=a",
                    r#"{"data":[{"id":"a"},{"id":"b"},{"id":" "}]}"#,
                ),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                let mut bytes = [0; 4096];
                let n = stream.read(&mut bytes).unwrap();
                let request = String::from_utf8_lossy(&bytes[..n]);
                assert!(request.starts_with(&format!("GET {path} HTTP")));
                assert!(request.contains("x-api-key: placeholder"));
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        let models = probe(&base, Some("placeholder"), "x-api-key", None, None)
            .await
            .unwrap();
        server.join().unwrap();
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].display_name, "A");
        assert_eq!(models[1].model_name, "b");
    }

    #[tokio::test]
    async fn harness_provider_catalog_survives_an_upgrade() {
        let tmp = tempfile::tempdir().unwrap();
        let store = test_store(tmp.path());
        for agent in builtin_agents()
            .into_iter()
            .filter(|a| a.id != "deepseek-harness")
        {
            store.upsert_agent(&agent).unwrap();
        }
        seed_into(&store, &resource_dir()).unwrap();
        seed_into(&store, &resource_dir()).unwrap();
        let agents = store.list_agents().await.unwrap();
        assert_eq!(
            agents.iter().filter(|a| a.id == "deepseek-harness").count(),
            1
        );
        let templates = store.list_templates("deepseek-harness").await.unwrap();
        let deepseek = templates
            .iter()
            .find(|t| t.id == "deepseek-harness-deepseek")
            .unwrap();
        assert_eq!(deepseek.protocol_type, ProtocolType::OpenaiCompatible);
        assert_eq!(
            deepseek.responses_api,
            Some(ResponsesApiSupport::ChatCompletions)
        );
        assert!(!deepseek.preset_models.is_empty());
    }

    #[tokio::test]
    async fn seed_imports_bundled_claude_templates() {
        let tmp = tempfile::tempdir().unwrap();
        let store = test_store(tmp.path());
        seed_into(&store, &resource_dir()).unwrap();

        // Built-in claude agent is present.
        let agents = store.list_agents().await.unwrap();
        assert!(agents.iter().any(|a| a.id == "claude"));
        assert!(agents.iter().any(|a| a.id == "workbuddy" && a.enabled));
        assert!(agents
            .iter()
            .any(|a| a.id == "deepseek-harness" && a.enabled && a.command.is_empty()));

        // All 13 bundled claude templates imported and parse correctly.
        let templates = store.list_templates("claude").await.unwrap();
        assert_eq!(templates.len(), 13, "expected 13 claude templates");
        assert!(templates.iter().any(|t| t.id == "claude-anthropic"));
        assert!(templates.iter().any(|t| t.id == "claude-bailian"));

        // Anthropic template uses the Anthropic protocol + x-api-key header.
        let anthropic = templates
            .iter()
            .find(|t| t.id == "claude-anthropic")
            .unwrap();
        assert_eq!(anthropic.protocol_type, ProtocolType::Anthropic);
        assert_eq!(anthropic.auth_header, "x-api-key");
        assert!(!anthropic.preset_models.is_empty());

        // Re-running the seed is idempotent (no duplicate templates).
        seed_into(&store, &resource_dir()).unwrap();
        let again = store.list_templates("claude").await.unwrap();
        assert_eq!(again.len(), 13);
    }

    #[test]
    fn masks_secret_preview_without_plaintext_leak() {
        assert_eq!(mask_secret("short"), "*****");
        assert_eq!(mask_secret("sk-ant-api03-example-tail"), "sk-ant...e-tail");
    }
}
