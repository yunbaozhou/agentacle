//! Codex plugin compatibility mode.
//!
//! Mirrors the Claude plugin compat pattern: Agentacle manages Codex's
//! `~/.codex/auth.json` and `~/.codex/config.toml`, pointing them at the
//! local Gateway with a placeholder key. Real API keys stay in Agentacle's
//! secret store.

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as JsonValue};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::{data_dir, gateway_integration, record_activity, v2::open_store};
use agentacle_core::{ProviderStore, RuntimeStore};

// ─── Constants ───

const SETTINGS_AGENT_ID: &str = "codex-plugin-compat";

const PROVIDER_NAME: &str = "agentacle";
pub(crate) const SESSION_PROVIDER: &str = "agentacle_gateway";
const LEGACY_PROVIDER: &str = "runtimedeck";
const LEGACY_SESSION: &str = "runtimedeck_gateway";

/// Fields managed in `auth.json`.
const AUTH_JSON_MANAGED_KEYS: &[&str] = &["auth_mode", "OPENAI_API_KEY"];

// ─── Public types ───

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexPluginCompatStatus {
    pub enabled: bool,
    pub synced: bool,
    pub gateway_address: String,
    pub last_synced_at: Option<String>,
    pub last_backup_path: Option<String>,
    pub issue: Option<String>,
    pub gateway_running: bool,
    pub routed_request_count: Option<u64>,
    pub last_request_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CompatState {
    enabled: bool,
    auth_json_path: PathBuf,
    config_toml_path: PathBuf,
    // auth.json snapshot
    previous_auth_json_existed: bool,
    previous_auth_values: BTreeMap<String, Option<JsonValue>>,
    // config.toml snapshot
    previous_config_toml_existed: bool,
    previous_model_provider: Option<String>,
    previous_provider_section: Option<toml::Value>,
    #[serde(default)]
    managed_session_provider: Option<toml::Value>,
    #[serde(default)]
    previous_model: Option<Option<String>>,
    // common
    last_synced_at: String,
    last_backup_path: Option<PathBuf>,
    #[serde(default)]
    gateway_request_count_baseline: Option<u64>,
}

// ─── Tauri commands ───

#[tauri::command]
pub async fn codex_plugin_compat_status() -> Result<CodexPluginCompatStatus, String> {
    if crate::tray::agent_launch_mode("codex") == crate::tray::AgentLaunchMode::Official {
        let _ = disable_compat();
    }
    let state = read_state().map_err(|err| err.to_string())?;
    let auth_path = state
        .as_ref()
        .map(|s| s.auth_json_path.clone())
        .unwrap_or_else(default_auth_json_path);
    let toml_path = state
        .as_ref()
        .map(|s| s.config_toml_path.clone())
        .unwrap_or_else(default_config_toml_path);
    status_from_state(state, auth_path, toml_path)
}

#[tauri::command]
pub async fn set_codex_plugin_compat(enabled: bool) -> Result<CodexPluginCompatStatus, String> {
    if enabled {
        if crate::tray::agent_launch_mode("codex") == crate::tray::AgentLaunchMode::Official {
            return Err("Codex agent takeover is off. Enable Codex takeover before enabling plugin compatibility.".into());
        }
        ensure_gateway_running().await?;
        enable_compat().await?;
        record_activity(
            "codex_plugin_compat.enabled",
            "integration",
            Some("codex-plugin-compat"),
            Some("Codex plugin compatibility"),
            None,
        );
    } else {
        disable_compat()?;
        record_activity(
            "codex_plugin_compat.disabled",
            "integration",
            Some("codex-plugin-compat"),
            Some("Codex plugin compatibility"),
            None,
        );
    }
    codex_plugin_compat_status().await
}

// ─── Status computation ───

fn status_from_state(
    state: Option<CompatState>,
    auth_path: PathBuf,
    toml_path: PathBuf,
) -> Result<CodexPluginCompatStatus, String> {
    let gw = gateway_integration::gateway_status();
    let gateway_address = gateway_base_url_from_status(&gw).unwrap_or_default();

    let expected_auth = expected_auth_json_values();

    let auth_json = read_auth_json_or_empty(&auth_path)?;
    let config_toml = read_config_toml_or_empty(&toml_path)?;

    let auth_synced = auth_json_matches(&auth_json, &expected_auth);
    let toml_synced = config_toml_matches(&config_toml, PROVIDER_NAME, &gateway_address);
    let synced = auth_synced
        && (toml_synced || config_toml_matches(&config_toml, LEGACY_PROVIDER, &gateway_address));
    let enabled = state.as_ref().map(|s| s.enabled).unwrap_or(false);

    // A status read can race gateway startup. Never restore old credentials on a read.
    let session_synced = provider_matches(&config_toml, SESSION_PROVIDER, &gateway_address);
    let issue = if enabled && gw.running && (!synced || !session_synced) {
        Some("codexPluginCompatIssueDrifted".to_string())
    } else if !enabled && synced {
        Some("codexPluginCompatIssueStale".to_string())
    } else {
        None
    };

    let routed_request_count = state
        .as_ref()
        .and_then(|s| s.gateway_request_count_baseline)
        .map(|baseline| gw.request_count.saturating_sub(baseline));

    Ok(CodexPluginCompatStatus {
        enabled,
        synced: enabled && toml_synced && auth_synced && session_synced,
        gateway_address,
        last_synced_at: state.as_ref().map(|s| s.last_synced_at.clone()),
        last_backup_path: state
            .as_ref()
            .and_then(|s| s.last_backup_path.as_ref())
            .map(|p| p.to_string_lossy().to_string()),
        issue,
        gateway_running: gw.running,
        routed_request_count,
        last_request_at: gw.last_request_at,
    })
}

// ─── Enable / Disable ───

async fn enable_compat() -> Result<(), String> {
    let auth_path = default_auth_json_path();
    let toml_path = default_config_toml_path();

    // Snapshot auth.json
    let previous_auth_json_existed = auth_path.exists();
    let current_auth = read_auth_json_or_empty(&auth_path)?;
    let auth_obj = current_auth.as_object().cloned().unwrap_or_default();

    let existing_state = read_state().map_err(|err| err.to_string())?;
    let previous_auth_values = existing_state
        .as_ref()
        .filter(|s| s.enabled && s.auth_json_path == auth_path)
        .map(|s| s.previous_auth_values.clone())
        .unwrap_or_else(|| snapshot_auth_values(&auth_obj));

    // Snapshot config.toml
    let previous_config_toml_existed = toml_path.exists();
    let mut current_toml = read_config_toml_or_empty(&toml_path)?;
    let active = existing_state
        .as_ref()
        .filter(|s| s.enabled && s.config_toml_path == toml_path);
    if let Some(state) = active {
        migrate_provider_ids(&mut current_toml, state)?;
    }
    let previous_model_provider = active
        .map(|s| s.previous_model_provider.clone())
        .unwrap_or_else(|| extract_model_provider(&current_toml));
    let previous_provider_section = active
        .map(|s| s.previous_provider_section.clone())
        .unwrap_or_else(|| extract_provider_section(&current_toml, PROVIDER_NAME));
    let previous_model = active
        .map(|s| s.previous_model.clone())
        .unwrap_or_else(|| Some(extract_model(&current_toml)));

    // Resolve the active codex runtime's model name so we can write it
    // into config.toml. This ensures the Codex client (CLI or IDE plugin)
    // sends the runtime's actual model in the request body, so the
    // gateway can forward it to the provider without guessing.
    let runtime_model = resolve_codex_runtime_model().await;

    // Validate both patches before changing either file.
    let gateway_base_url = current_gateway_base_url()?;
    let mut auth = current_auth;
    patch_auth_json(&mut auth)?;
    let mut config = current_toml;
    patch_config_toml(
        &mut config,
        active.and_then(|s| s.managed_session_provider.as_ref()),
        &gateway_base_url,
        runtime_model.as_deref(),
    )?;
    let backup_path = backup_codex_configs(&auth_path, &toml_path)?;
    write_auth_json(&auth_path, &auth)?;
    write_config_toml(&toml_path, &config)?;

    let baseline = gateway_integration::gateway_status().request_count;
    let state = CompatState {
        enabled: true,
        auth_json_path: auth_path,
        config_toml_path: toml_path,
        previous_auth_json_existed,
        previous_auth_values,
        previous_config_toml_existed,
        previous_model_provider,
        previous_provider_section,
        managed_session_provider: extract_provider_section(&config, SESSION_PROVIDER),
        previous_model,
        last_synced_at: now_string(),
        last_backup_path: Some(backup_path),
        gateway_request_count_baseline: Some(baseline),
    };
    write_state(&state).map_err(|err| err.to_string())
}

// Rename only the sections owned by the enabled plugin. Keep the original
// restore snapshot and the user's selected model and credentials intact.
fn migrate_provider_ids(config: &mut toml::Value, state: &CompatState) -> Result<bool, String> {
    if !state.enabled || extract_model_provider(config).as_deref() != Some(LEGACY_PROVIDER) {
        return Ok(false);
    }
    if state.previous_provider_section.is_some()
        || extract_provider_section(config, PROVIDER_NAME).is_some()
        || extract_provider_section(config, SESSION_PROVIDER).is_some()
        || extract_provider_section(config, LEGACY_SESSION) != state.managed_session_provider
    {
        return Err(
            "Conflicting Codex providers. Disable plugin compatibility before upgrading.".into(),
        );
    }
    let providers = config
        .get_mut("model_providers")
        .and_then(toml::Value::as_table_mut)
        .ok_or("Missing Codex providers")?;
    let mut primary = providers
        .remove(LEGACY_PROVIDER)
        .ok_or("Missing Codex provider")?;
    primary
        .as_table_mut()
        .ok_or("Invalid Codex provider")?
        .insert("name".into(), "Agentacle".into());
    providers.insert(PROVIDER_NAME.into(), primary);
    if let Some(session) = providers.remove(LEGACY_SESSION) {
        providers.insert(SESSION_PROVIDER.into(), session);
    }
    config["model_provider"] = PROVIDER_NAME.into();
    Ok(true)
}

fn can_sync(auth: &JsonValue, config: &toml::Value, state: &CompatState) -> bool {
    let Some(provider) = extract_provider_section(config, PROVIDER_NAME) else {
        return false;
    };
    let Some(url) = provider.get("base_url").and_then(toml::Value::as_str) else {
        return false;
    };
    let session = extract_provider_section(config, SESSION_PROVIDER);
    state.enabled
        && config_toml_matches(config, PROVIDER_NAME, url)
        && url
            .strip_suffix("/v1")
            .is_some_and(gateway_integration::managed_address)
        && (session.is_none() || session == state.managed_session_provider)
        && (auth["auth_mode"].is_null() || auth["auth_mode"] == "apikey")
        && (auth["tokens"].is_null()
            || (auth["auth_mode"] == "apikey"
                && auth["OPENAI_API_KEY"]
                    .as_str()
                    .is_some_and(gateway_integration::managed_key)))
        && (auth["OPENAI_API_KEY"].is_null()
            || auth["OPENAI_API_KEY"]
                .as_str()
                .is_some_and(gateway_integration::managed_key))
}

pub(crate) fn sync_enabled_gateway() -> Result<(), String> {
    let Some(mut state) = read_state()
        .map_err(|e| e.to_string())?
        .filter(|s| s.enabled)
    else {
        return Ok(());
    };
    if state.config_toml_path != default_config_toml_path()
        || state.auth_json_path != default_auth_json_path()
        || state.config_toml_path.is_symlink()
        || state.auth_json_path.is_symlink()
        || crate::tray::agent_launch_mode("codex") == crate::tray::AgentLaunchMode::Official
    {
        return Ok(());
    }
    if sync_gateway_files(
        &mut state,
        &current_gateway_base_url()?,
        backup_codex_configs,
    )? {
        write_state(&state).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn sync_gateway_files(
    state: &mut CompatState,
    url: &str,
    backup: impl FnOnce(&Path, &Path) -> Result<PathBuf, String>,
) -> Result<bool, String> {
    let mut config = read_config_toml_or_empty(&state.config_toml_path)?;
    let mut auth = read_auth_json_or_empty(&state.auth_json_path)?;
    if !can_sync(&auth, &config, state) {
        return Ok(false);
    }
    let update_auth = !auth_json_matches(&auth, &expected_auth_json_values());
    let update_config = !config_toml_matches(&config, PROVIDER_NAME, url)
        || !provider_matches(&config, SESSION_PROVIDER, url);
    if !update_auth && !update_config {
        return Ok(false);
    }
    if update_auth {
        patch_auth_json(&mut auth)?;
    }
    if update_config {
        // Keep the user's model, unrelated providers and the original restore snapshot.
        let providers = config
            .get_mut("model_providers")
            .and_then(toml::Value::as_table_mut)
            .ok_or("Missing Codex providers")?;
        providers
            .get_mut(PROVIDER_NAME)
            .ok_or("Missing Codex provider")?["base_url"] = url.into();
        let session = gateway_provider("Agentacle Gateway", url);
        providers.insert(SESSION_PROVIDER.into(), session.clone());
        state.managed_session_provider = Some(session);
    }
    state.last_backup_path = Some(backup(&state.auth_json_path, &state.config_toml_path)?);
    if update_auth {
        write_auth_json(&state.auth_json_path, &auth)?;
    }
    if update_config {
        write_config_toml(&state.config_toml_path, &config)?;
    }
    state.last_synced_at = now_string();
    Ok(true)
}

pub(crate) fn migrate_enabled_providers() -> Result<(), String> {
    let Some(state) = read_state()
        .map_err(|err| err.to_string())?
        .filter(|s| s.enabled)
    else {
        return Ok(());
    };
    let mut config = read_config_toml_or_empty(&state.config_toml_path)?;
    if migrate_provider_ids(&mut config, &state)? {
        backup_codex_configs(&state.auth_json_path, &state.config_toml_path)?;
        write_config_toml(&state.config_toml_path, &config)?;
    }
    Ok(())
}

pub(crate) fn disable_compat() -> Result<(), String> {
    let Some(state) = read_state().map_err(|err| err.to_string())? else {
        return Ok(());
    };
    let auth_path = state.auth_json_path.clone();
    let toml_path = state.config_toml_path.clone();

    // Backup before restore
    backup_codex_configs(&auth_path, &toml_path)?;

    // Restore auth.json
    if auth_path.exists() {
        let mut auth = read_auth_json_or_empty(&auth_path)?;
        restore_auth_json(&mut auth, &state)?;

        if !state.previous_auth_json_existed && json_object_is_empty(&auth) {
            fs::remove_file(&auth_path).map_err(|e| format!("cannot remove auth.json: {e}"))?;
        } else {
            write_auth_json(&auth_path, &auth)?;
        }
    }

    // Restore config.toml
    if toml_path.exists() {
        let mut config = read_config_toml_or_empty(&toml_path)?;
        let provider = if extract_model_provider(&config).as_deref() == Some(LEGACY_PROVIDER) {
            LEGACY_PROVIDER
        } else {
            PROVIDER_NAME
        };
        restore_config_toml(&mut config, &state, provider)?;

        if !state.previous_config_toml_existed && toml_table_is_empty(&config) {
            fs::remove_file(&toml_path).map_err(|e| format!("cannot remove config.toml: {e}"))?;
        } else {
            write_config_toml(&toml_path, &config)?;
        }
    }

    let disabled_state = CompatState {
        enabled: false,
        auth_json_path: auth_path,
        config_toml_path: toml_path,
        previous_auth_json_existed: state.previous_auth_json_existed,
        previous_auth_values: state.previous_auth_values,
        previous_config_toml_existed: state.previous_config_toml_existed,
        previous_model_provider: state.previous_model_provider,
        previous_provider_section: state.previous_provider_section,
        managed_session_provider: None,
        previous_model: state.previous_model,
        last_synced_at: now_string(),
        last_backup_path: state.last_backup_path,
        gateway_request_count_baseline: None,
    };
    write_state(&disabled_state).map_err(|err| err.to_string())
}

// ─── auth.json operations ───

fn expected_auth_json_values() -> BTreeMap<String, String> {
    BTreeMap::from([
        ("auth_mode".to_string(), "apikey".to_string()),
        (
            "OPENAI_API_KEY".to_string(),
            crate::gateway_integration::gateway_key(),
        ),
    ])
}

fn patch_auth_json(auth: &mut JsonValue) -> Result<(), String> {
    let root = auth
        .as_object_mut()
        .ok_or_else(|| "auth.json root must be a JSON object.".to_string())?;
    let expected = expected_auth_json_values();
    for (key, value) in &expected {
        root.insert(key.clone(), JsonValue::String(value.clone()));
    }
    Ok(())
}

fn restore_auth_json(auth: &mut JsonValue, state: &CompatState) -> Result<(), String> {
    let root = auth
        .as_object_mut()
        .ok_or_else(|| "auth.json root must be a JSON object.".to_string())?;
    for key in AUTH_JSON_MANAGED_KEYS {
        match state.previous_auth_values.get(*key) {
            Some(Some(value)) => {
                root.insert((*key).to_string(), value.clone());
            }
            _ => {
                root.remove(*key);
            }
        }
    }
    Ok(())
}

fn snapshot_auth_values(auth: &Map<String, JsonValue>) -> BTreeMap<String, Option<JsonValue>> {
    AUTH_JSON_MANAGED_KEYS
        .iter()
        .map(|key| ((*key).to_string(), auth.get(*key).cloned()))
        .collect()
}

fn auth_json_matches(auth: &JsonValue, expected: &BTreeMap<String, String>) -> bool {
    if expected.is_empty() {
        return false;
    }
    let Some(obj) = auth.as_object() else {
        return false;
    };
    expected
        .iter()
        .all(|(key, value)| obj.get(key).and_then(JsonValue::as_str) == Some(value.as_str()))
}

fn read_auth_json_or_empty(path: &Path) -> Result<JsonValue, String> {
    if !path.exists() {
        return Ok(JsonValue::Object(Map::new()));
    }
    let raw = fs::read_to_string(path).map_err(|e| format!("cannot read auth.json: {e}"))?;
    if raw.trim().is_empty() {
        return Ok(JsonValue::Object(Map::new()));
    }
    let value: JsonValue =
        serde_json::from_str(&raw).map_err(|e| format!("invalid auth.json: {e}"))?;
    if !value.is_object() {
        return Err("auth.json root must be a JSON object.".into());
    }
    Ok(value)
}

fn write_auth_json(path: &Path, auth: &JsonValue) -> Result<(), String> {
    let content =
        serde_json::to_vec_pretty(auth).map_err(|e| format!("cannot serialize auth.json: {e}"))?;
    atomic_write(path, &content).map_err(|e| format!("cannot write auth.json: {e}"))
}

// ─── config.toml operations ───

fn patch_config_toml(
    config: &mut toml::Value,
    managed_session_provider: Option<&toml::Value>,
    gateway_url: &str,
    model: Option<&str>,
) -> Result<(), String> {
    if let Some(existing) = extract_provider_section(config, SESSION_PROVIDER) {
        if managed_session_provider != Some(&existing) {
            return Err(
                "Codex provider agentacle_gateway already exists outside Agentacle management."
                    .into(),
            );
        }
    }
    let root = config
        .as_table_mut()
        .ok_or_else(|| "config.toml root must be a TOML table.".to_string())?;

    // Set top-level model_provider
    root.insert(
        "model_provider".to_string(),
        toml::Value::String(PROVIDER_NAME.to_string()),
    );

    // Set top-level model so the Codex client sends the runtime's actual
    // model name in the request body. Without this, Codex CLI / plugin
    // falls back to its own default (e.g. "o4-mini") and the gateway
    // must rely on role-based routing, which may not match.
    if let Some(model_name) = model {
        if !model_name.trim().is_empty() {
            root.insert(
                "model".to_string(),
                toml::Value::String(model_name.to_string()),
            );
        }
    }

    // Ensure [model_providers] table exists
    let providers_table = root
        .entry("model_providers".to_string())
        .or_insert(toml::Value::Table(toml::map::Map::new()));
    let providers_table = providers_table
        .as_table_mut()
        .ok_or_else(|| "model_providers must be a TOML table.".to_string())?;

    providers_table.insert(
        PROVIDER_NAME.into(),
        gateway_provider("Agentacle", gateway_url),
    );
    providers_table.insert(
        SESSION_PROVIDER.into(),
        gateway_provider("Agentacle Gateway", gateway_url),
    );
    Ok(())
}

fn gateway_provider(name: &str, gateway_url: &str) -> toml::Value {
    let mut section = toml::map::Map::new();
    section.insert("name".to_string(), toml::Value::String(name.to_string()));
    section.insert(
        "base_url".to_string(),
        toml::Value::String(gateway_url.to_string()),
    );
    section.insert(
        "wire_api".to_string(),
        toml::Value::String("responses".to_string()),
    );
    section.insert(
        "requires_openai_auth".to_string(),
        toml::Value::Boolean(true),
    );

    toml::Value::Table(section)
}

fn restore_config_toml(
    config: &mut toml::Value,
    state: &CompatState,
    provider_name: &str,
) -> Result<(), String> {
    let root = config
        .as_table_mut()
        .ok_or_else(|| "config.toml root must be a TOML table.".to_string())?;

    // Restore model_provider
    match &state.previous_model_provider {
        Some(original) => {
            root.insert(
                "model_provider".to_string(),
                toml::Value::String(original.clone()),
            );
        }
        None => {
            root.remove("model_provider");
        }
    }

    // Restore top-level model field.
    // `previous_model` is Option<Option<String>>:
    //   None          = old state file, field not tracked → remove
    //   Some(None)    = user had no model before we patched → remove
    //   Some(Some(v)) = user had model = "..." → restore it
    match &state.previous_model {
        Some(Some(original)) => {
            root.insert("model".to_string(), toml::Value::String(original.clone()));
        }
        _ => {
            root.remove("model");
        }
    }

    // Restore [model_providers.<name>] section
    if let Some(providers_value) = root.get_mut("model_providers") {
        if let Some(providers_table) = providers_value.as_table_mut() {
            if let Some(managed) = &state.managed_session_provider {
                let session = if provider_name == LEGACY_PROVIDER {
                    LEGACY_SESSION
                } else {
                    SESSION_PROVIDER
                };
                if providers_table.get(session) == Some(managed) {
                    providers_table.remove(session);
                }
            }
            match &state.previous_provider_section {
                Some(original_section) => {
                    providers_table.insert(provider_name.to_string(), original_section.clone());
                }
                None => {
                    providers_table.remove(provider_name);
                }
            }
            // Remove model_providers table if it's now empty and the user
            // didn't have a [model_providers.<name>] section before we
            // patched it. Using previous_provider_section (not
            // previous_config_toml_existed) ensures cleanup even when the
            // config file existed but had no managed provider section.
            if providers_table.is_empty() && state.previous_provider_section.is_none() {
                root.remove("model_providers");
            }
        }
    }

    Ok(())
}

fn config_toml_matches(config: &toml::Value, provider_name: &str, gateway_url: &str) -> bool {
    config.get("model_provider").and_then(|v| v.as_str()) == Some(provider_name)
        && provider_matches(config, provider_name, gateway_url)
}

fn provider_matches(root: &toml::Value, provider_name: &str, gateway_url: &str) -> bool {
    let Some(section) = root
        .get("model_providers")
        .and_then(|v| v.as_table())
        .and_then(|t| t.get(provider_name))
        .and_then(|v| v.as_table())
    else {
        return false;
    };

    section.get("base_url").and_then(|v| v.as_str()) == Some(gateway_url)
        && section.get("wire_api").and_then(|v| v.as_str()) == Some("responses")
        && section
            .get("requires_openai_auth")
            .and_then(|v| v.as_bool())
            == Some(true)
}

fn read_config_toml_or_empty(path: &Path) -> Result<toml::Value, String> {
    if !path.exists() {
        return Ok(toml::Value::Table(toml::map::Map::new()));
    }
    let raw = fs::read_to_string(path).map_err(|e| format!("cannot read config.toml: {e}"))?;
    if raw.trim().is_empty() {
        return Ok(toml::Value::Table(toml::map::Map::new()));
    }
    toml::from_str(&raw).map_err(|e| format!("invalid config.toml: {e}"))
}

fn write_config_toml(path: &Path, config: &toml::Value) -> Result<(), String> {
    let content =
        toml::to_string_pretty(config).map_err(|e| format!("cannot serialize config.toml: {e}"))?;
    atomic_write(path, content.as_bytes()).map_err(|e| format!("cannot write config.toml: {e}"))
}

// ─── TOML value helpers ───

fn extract_model_provider(config: &toml::Value) -> Option<String> {
    config
        .as_table()
        .and_then(|t| t.get("model_provider"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
}

fn extract_model(config: &toml::Value) -> Option<String> {
    config
        .as_table()
        .and_then(|t| t.get("model"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
}

/// Look up the active codex runtime's primary model name from the store.
/// This is used to write `model = "..."` into config.toml so the Codex
/// client sends the runtime's actual model in the request body.
async fn resolve_codex_runtime_model() -> Option<String> {
    const CODEX_AGENT_ID: &str = "codex";
    let store = open_store().ok()?;
    let runtimes = store.list_runtimes(CODEX_AGENT_ID).await.ok()?;
    let active = runtimes.into_iter().find(|r| r.is_default)?;

    // Try role_models first (the new path), then fall back to model_id
    match active
        .role_models
        .values()
        .find(|v| !v.trim().is_empty())
        .cloned()
    {
        Some(m) => Some(m),
        None => match active.model_id.as_deref() {
            Some(mid) => store.get_model(mid).await.ok().map(|m| m.model_name),
            None => None,
        },
    }
}

fn extract_provider_section(config: &toml::Value, provider_name: &str) -> Option<toml::Value> {
    config
        .as_table()
        .and_then(|t| t.get("model_providers"))
        .and_then(|v| v.as_table())
        .and_then(|t| t.get(provider_name))
        .cloned()
}

fn toml_table_is_empty(value: &toml::Value) -> bool {
    value.as_table().map(|t| t.is_empty()).unwrap_or(false)
}

fn json_object_is_empty(value: &JsonValue) -> bool {
    value.as_object().map(|o| o.is_empty()).unwrap_or(false)
}

// ─── Backup ───

fn backup_codex_configs(auth_path: &Path, toml_path: &Path) -> Result<PathBuf, String> {
    let backup_root = dirs::home_dir()
        .ok_or_else(|| "home directory not found".to_string())?
        .join(".agentacle")
        .join("backups")
        .join(SETTINGS_AGENT_ID)
        .join(format!(
            "{}-{}",
            Utc::now().format("%Y%m%d%H%M%S%.3f"),
            std::process::id()
        ));
    fs::create_dir_all(&backup_root).map_err(|e| format!("cannot create backup: {e}"))?;

    backup_single_file(auth_path, &backup_root, "auth.json")?;
    backup_single_file(toml_path, &backup_root, "config.toml")?;

    Ok(backup_root)
}

fn backup_single_file(source: &Path, backup_dir: &Path, filename: &str) -> Result<(), String> {
    let dest = backup_dir.join(filename);
    if source.exists() {
        fs::copy(source, &dest).map_err(|e| format!("cannot backup {filename}: {e}"))?;
    } else {
        let marker = backup_dir.join(format!("{filename}.missing"));
        fs::write(&marker, b"missing")
            .map_err(|e| format!("cannot write backup marker for {filename}: {e}"))?;
    }
    Ok(())
}

// ─── Gateway helpers ───

async fn ensure_gateway_running() -> Result<(), String> {
    if !gateway_integration::is_running() {
        gateway_integration::start_gateway().await;
    }
    if gateway_integration::is_running() {
        Ok(())
    } else {
        Err("Local Gateway is not running. Start or retry the Gateway before enabling plugin compatibility.".into())
    }
}

fn current_gateway_base_url() -> Result<String, String> {
    let status = gateway_integration::gateway_status();
    gateway_base_url_from_status(&status).ok_or_else(|| {
        "Local Gateway address is not available. Start or retry the Gateway before enabling plugin compatibility.".into()
    })
}

fn gateway_base_url_from_status(status: &gateway_integration::GatewayStatus) -> Option<String> {
    if status.running && !status.address.trim().is_empty() {
        // Codex CLI appends the endpoint path directly to base_url
        // (e.g. base_url + "/responses"). The gateway routes are under /v1/,
        // so we must include /v1 in the base_url.
        Some(format!("http://{}/v1", status.address.trim()))
    } else {
        None
    }
}

// ─── I/O helpers ───

fn atomic_write(path: &Path, content: &[u8]) -> std::io::Result<()> {
    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("missing parent for {}", path.display()),
        )
    })?;
    fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(content)?;
    temp.flush()?;
    let temp_path = temp.into_temp_path();
    temp_path.persist(path).map(|_| ()).map_err(|e| e.error)
}

// ─── Paths ───

fn default_auth_json_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".codex")
        .join("auth.json")
}

fn default_config_toml_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".codex")
        .join("config.toml")
}

// ─── State persistence ───

fn state_path() -> Result<PathBuf, std::io::Error> {
    Ok(data_dir()
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::Other, err))?
        .join("codex-plugin-compat.json"))
}

fn read_state() -> Result<Option<CompatState>, std::io::Error> {
    let path = state_path()?;
    if !path.exists() {
        return Ok(None);
    }
    let raw = fs::read_to_string(path)?;
    serde_json::from_str(&raw)
        .map(Some)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::Other, err))
}

fn write_state(state: &CompatState) -> Result<(), std::io::Error> {
    let path = state_path()?;
    let content = serde_json::to_vec_pretty(state)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::Other, err))?;
    atomic_write(&path, &content)
}

fn now_string() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

// ─── Tests ───

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn test_state(
        previous_auth_json_existed: bool,
        previous_auth_values: BTreeMap<String, Option<JsonValue>>,
        previous_config_toml_existed: bool,
        previous_model_provider: Option<String>,
        previous_provider_section: Option<toml::Value>,
    ) -> CompatState {
        CompatState {
            enabled: true,
            auth_json_path: PathBuf::from("auth.json"),
            config_toml_path: PathBuf::from("config.toml"),
            previous_auth_json_existed,
            previous_auth_values,
            previous_config_toml_existed,
            previous_model_provider,
            previous_provider_section,
            managed_session_provider: None,
            previous_model: None,
            last_synced_at: "now".into(),
            last_backup_path: None,
            gateway_request_count_baseline: None,
        }
    }

    // ── auth.json tests ──

    #[test]
    fn gateway_refresh_backs_up_before_repair_and_preserves_the_selected_model() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let mut state = test_state(false, BTreeMap::new(), false, None, None);
        state.config_toml_path = root.join("config.toml");
        state.auth_json_path = root.join("auth.json");
        let mut config = toml::Value::Table(Default::default());
        patch_config_toml(
            &mut config,
            None,
            "http://127.0.0.1:8788/v1",
            Some("original"),
        )
        .unwrap();
        config["model_providers"]
            .as_table_mut()
            .unwrap()
            .remove(SESSION_PROVIDER);
        write_config_toml(&state.config_toml_path, &config).unwrap();
        write_auth_json(&state.auth_json_path, &json!({"extra":42})).unwrap();
        let url = "http://127.0.0.1:9080/v1";
        assert!(sync_gateway_files(&mut state, url, |_, _| Err("backup".into())).is_err());
        assert_eq!(
            read_config_toml_or_empty(&state.config_toml_path).unwrap(),
            config
        );
        assert_eq!(
            read_auth_json_or_empty(&state.auth_json_path).unwrap(),
            json!({"extra":42})
        );
        assert!(sync_gateway_files(&mut state, url, |auth, toml| {
            backup_single_file(auth, root, "original.json")?;
            backup_single_file(toml, root, "original.toml")?;
            Ok(root.to_owned())
        })
        .unwrap());
        assert_eq!(
            read_config_toml_or_empty(&root.join("original.toml")).unwrap(),
            config
        );
        let updated = read_config_toml_or_empty(&state.config_toml_path).unwrap();
        assert!(config_toml_matches(&updated, PROVIDER_NAME, url));
        assert!(provider_matches(&updated, SESSION_PROVIDER, url));
        assert_eq!(updated["model"].as_str(), Some("original"));
        let auth = read_auth_json_or_empty(&state.auth_json_path).unwrap();
        assert!(auth_json_matches(&auth, &expected_auth_json_values()));
        assert_eq!(auth["extra"], 42);
        assert!(!sync_gateway_files(&mut state, url, |_, _| panic!("unnecessary backup")).unwrap());
    }

    #[test]
    fn only_an_enabled_local_integration_can_refresh_credentials() {
        let mut state = test_state(false, BTreeMap::new(), false, None, None);
        let mut config = toml::Value::Table(Default::default());
        patch_config_toml(&mut config, None, "http://127.0.0.1:8788/v1", Some("keep")).unwrap();
        state.managed_session_provider = extract_provider_section(&config, SESSION_PROVIDER);
        assert!(can_sync(&json!({}), &config, &state));
        assert!(can_sync(
            &json!({"OPENAI_API_KEY":agentacle_gateway::generate_token()}),
            &config,
            &state
        ));
        assert!(!can_sync(
            &json!({"OPENAI_API_KEY":"user-value"}),
            &config,
            &state
        ));
        assert!(!can_sync(&json!({"tokens":{}}), &config, &state));
        state.enabled = false;
        assert!(!can_sync(&json!({}), &config, &state));
        state.enabled = true;
        config["model_providers"][SESSION_PROVIDER]["base_url"] = "http://localhost:1111/v1".into();
        assert!(!can_sync(&json!({}), &config, &state));
    }

    #[test]
    fn patch_auth_json_writes_managed_keys() {
        let mut auth = json!({});
        patch_auth_json(&mut auth).unwrap();
        let obj = auth.as_object().unwrap();
        assert_eq!(obj.get("auth_mode").unwrap().as_str(), Some("apikey"));
        assert_eq!(
            obj.get("OPENAI_API_KEY").unwrap().as_str(),
            Some(crate::gateway_integration::LEGACY_GATEWAY_KEY)
        );
    }

    #[test]
    fn patch_auth_json_preserves_other_fields() {
        let mut auth = json!({
            "other_field": "keep-me",
            "auth_mode": "oauth"
        });
        patch_auth_json(&mut auth).unwrap();
        let obj = auth.as_object().unwrap();
        assert_eq!(obj.get("other_field").unwrap().as_str(), Some("keep-me"));
        assert_eq!(obj.get("auth_mode").unwrap().as_str(), Some("apikey"));
    }

    #[test]
    fn restore_auth_json_removes_added_keys() {
        let mut auth = json!({
            "auth_mode": "apikey",
            "OPENAI_API_KEY": "runtimedeck-gateway",
            "other": "keep"
        });
        let state = test_state(true, snapshot_auth_values(&Map::new()), true, None, None);
        restore_auth_json(&mut auth, &state).unwrap();
        let obj = auth.as_object().unwrap();
        assert!(!obj.contains_key("auth_mode"));
        assert!(!obj.contains_key("OPENAI_API_KEY"));
        assert_eq!(obj.get("other").unwrap().as_str(), Some("keep"));
    }

    #[test]
    fn restore_auth_json_preserves_original_values() {
        let mut previous = BTreeMap::new();
        previous.insert("auth_mode".into(), Some(JsonValue::String("oauth".into())));
        previous.insert("OPENAI_API_KEY".into(), None);
        let mut auth = json!({
            "auth_mode": "apikey",
            "OPENAI_API_KEY": "runtimedeck-gateway"
        });
        let state = test_state(true, previous, true, None, None);
        restore_auth_json(&mut auth, &state).unwrap();
        let obj = auth.as_object().unwrap();
        assert_eq!(obj.get("auth_mode").unwrap().as_str(), Some("oauth"));
        assert!(!obj.contains_key("OPENAI_API_KEY"));
    }

    #[test]
    fn auth_json_matches_returns_true_when_synced() {
        let auth = json!({
            "auth_mode": "apikey",
            "OPENAI_API_KEY": "runtimedeck-gateway"
        });
        assert!(auth_json_matches(&auth, &expected_auth_json_values()));
    }

    #[test]
    fn auth_json_matches_returns_false_on_drift() {
        let auth = json!({
            "auth_mode": "apikey",
            "OPENAI_API_KEY": "wrong-key"
        });
        assert!(!auth_json_matches(&auth, &expected_auth_json_values()));
    }

    // ── config.toml tests ──

    #[test]
    fn session_threads_resolve_after_launch_and_restore_without_losing_other_providers() {
        let url = "http://127.0.0.1:8788/v1";
        let original: toml::Value =
            toml::from_str("[model_providers.custom]\nname = 'original'").unwrap();
        let mut config = original.clone();
        patch_config_toml(&mut config, None, url, None).unwrap();
        assert!(config_toml_matches(&config, PROVIDER_NAME, url));
        assert!(provider_matches(&config, "agentacle_gateway", url));
        let mut state = test_state(false, BTreeMap::new(), true, None, None);
        state.managed_session_provider = extract_provider_section(&config, SESSION_PROVIDER);
        let state: CompatState =
            serde_json::from_str(&serde_json::to_string(&state).unwrap()).unwrap();
        restore_config_toml(&mut config, &state, PROVIDER_NAME).unwrap();
        assert_eq!(config, original);
    }

    #[test]
    fn session_provider_conflicts_and_user_edits_are_preserved() {
        let url = "http://127.0.0.1:8788/v1";
        let mut config = toml::Value::Table(Default::default());
        patch_config_toml(&mut config, None, url, None).unwrap();
        let mut state = test_state(false, BTreeMap::new(), true, None, None);
        state.managed_session_provider = extract_provider_section(&config, SESSION_PROVIDER);
        config["model_providers"][SESSION_PROVIDER]["base_url"] = "http://localhost:9999/v1".into();
        let edited = config.clone();
        assert!(!provider_matches(&config, SESSION_PROVIDER, url));
        assert!(patch_config_toml(&mut config, None, url, None).is_err());
        assert_eq!(config, edited);
        restore_config_toml(&mut config, &state, PROVIDER_NAME).unwrap();
        assert_eq!(
            config["model_providers"][SESSION_PROVIDER],
            edited["model_providers"][SESSION_PROVIDER]
        );
    }

    #[test]
    fn migrate_old_ids_preserves_model_and_restore_snapshot() {
        let mut config: toml::Value = toml::from_str(
            "model_provider='runtimedeck'\nmodel='selected'\n[model_providers.runtimedeck]\nname='OpenAI'\n[model_providers.runtimedeck_gateway]\nname='Agentacle Gateway'\n[model_providers.customProxy]\nname='custom'",
        ).unwrap();
        let mut state = test_state(
            false,
            BTreeMap::new(),
            true,
            Some("customProxy".into()),
            None,
        );
        state.enabled = true;
        state.managed_session_provider = extract_provider_section(&config, LEGACY_SESSION);
        let mut conflict = config.clone();
        conflict["model_providers"]
            .as_table_mut()
            .unwrap()
            .insert(SESSION_PROVIDER.into(), "user".into());
        assert!(migrate_provider_ids(&mut conflict, &state).is_err());
        assert!(migrate_provider_ids(&mut config, &state).unwrap());
        assert!(!migrate_provider_ids(&mut config, &state).unwrap());
        assert_eq!(extract_model(&config).as_deref(), Some("selected"));
        assert_eq!(
            extract_model_provider(&config).as_deref(),
            Some("agentacle")
        );
        assert_eq!(
            config["model_providers"]["agentacle"]["name"].as_str(),
            Some("Agentacle")
        );
        assert!(extract_provider_section(&config, LEGACY_PROVIDER).is_none());
        assert!(extract_provider_section(&config, LEGACY_SESSION).is_none());
        assert_eq!(
            extract_provider_section(&config, SESSION_PROVIDER),
            state.managed_session_provider
        );
        restore_config_toml(&mut config, &state, PROVIDER_NAME).unwrap();
        assert_eq!(
            extract_model_provider(&config).as_deref(),
            Some("customProxy")
        );
        assert_eq!(config["model_providers"].as_table().unwrap().len(), 1);
    }

    #[test]
    fn patch_config_toml_writes_managed_provider() {
        let mut config = toml::Value::Table(toml::map::Map::new());
        patch_config_toml(&mut config, None, "http://127.0.0.1:8788/v1", None).unwrap();
        let root = config.as_table().unwrap();

        assert_eq!(
            root.get("model_provider").unwrap().as_str(),
            Some("agentacle")
        );
        let section = root
            .get("model_providers")
            .unwrap()
            .as_table()
            .unwrap()
            .get("agentacle")
            .unwrap()
            .as_table()
            .unwrap();
        assert_eq!(
            section.get("base_url").unwrap().as_str(),
            Some("http://127.0.0.1:8788/v1")
        );
        assert_eq!(section.get("wire_api").unwrap().as_str(), Some("responses"));
        assert_eq!(
            section.get("requires_openai_auth").unwrap().as_bool(),
            Some(true)
        );
    }

    #[test]
    fn patch_config_toml_writes_model_field() {
        let mut config = toml::Value::Table(toml::map::Map::new());
        patch_config_toml(
            &mut config,
            None,
            "http://127.0.0.1:8788/v1",
            Some("qwen3-coder-plus"),
        )
        .unwrap();
        let root = config.as_table().unwrap();
        assert_eq!(
            root.get("model").unwrap().as_str(),
            Some("qwen3-coder-plus")
        );
    }

    #[test]
    fn patch_config_toml_skips_empty_model() {
        let mut config = toml::Value::Table(toml::map::Map::new());
        patch_config_toml(&mut config, None, "http://127.0.0.1:8788/v1", Some("")).unwrap();
        let root = config.as_table().unwrap();
        assert!(!root.contains_key("model"));
    }

    #[test]
    fn patch_config_toml_skips_none_model() {
        let mut config = toml::Value::Table(toml::map::Map::new());
        patch_config_toml(&mut config, None, "http://127.0.0.1:8788/v1", None).unwrap();
        let root = config.as_table().unwrap();
        assert!(!root.contains_key("model"));
    }

    #[test]
    fn patch_config_toml_preserves_other_tables() {
        let mut config: toml::Value = toml::from_str(
            r#"
[other_section]
key = "value"
"#,
        )
        .unwrap();
        patch_config_toml(&mut config, None, "http://127.0.0.1:8788/v1", None).unwrap();
        let root = config.as_table().unwrap();
        assert!(root.contains_key("other_section"));
        assert_eq!(
            root.get("model_provider").unwrap().as_str(),
            Some("agentacle")
        );
    }

    #[test]
    fn restore_config_toml_removes_added_fields() {
        let mut config: toml::Value = toml::from_str(
            r#"
model_provider = "agentacle"

[model_providers.agentacle]
name = "Agentacle"
base_url = "http://127.0.0.1:8788/v1"
wire_api = "responses"
requires_openai_auth = true
"#,
        )
        .unwrap();
        let state = test_state(false, BTreeMap::new(), false, None, None);
        restore_config_toml(&mut config, &state, PROVIDER_NAME).unwrap();
        let root = config.as_table().unwrap();
        assert!(!root.contains_key("model_provider"));
        assert!(!root.contains_key("model_providers"));
    }

    #[test]
    fn restore_config_toml_removes_added_fields_when_file_existed() {
        // Regression: config.toml existed before enabling, but had no
        // model_provider or [model_providers.agentacle]. After disable,
        // both the patched model_provider and the empty [model_providers]
        // table must be removed.
        let mut config: toml::Value = toml::from_str(
            r#"
model_provider = "agentacle"

[model_providers.agentacle]
name = "Agentacle"
base_url = "http://127.0.0.1:8788/v1"
wire_api = "responses"
requires_openai_auth = true

[other_section]
key = "value"
"#,
        )
        .unwrap();
        // previous_config_toml_existed = true, but previous_provider_section = None
        let state = test_state(false, BTreeMap::new(), true, None, None);
        restore_config_toml(&mut config, &state, PROVIDER_NAME).unwrap();
        let root = config.as_table().unwrap();
        assert!(!root.contains_key("model_provider"));
        assert!(!root.contains_key("model_providers"));
        assert!(root.contains_key("other_section"));
    }

    #[test]
    fn restore_config_toml_preserves_model_providers_with_original_section() {
        let mut config: toml::Value = toml::from_str(
            r#"
model_provider = "agentacle"

[model_providers.agentacle]
base_url = "http://127.0.0.1:8788/v1"
wire_api = "responses"
requires_openai_auth = true
"#,
        )
        .unwrap();
        let original_section: toml::Value = toml::from_str(
            r#"
base_url = "https://api.openai.com/v1"
wire_api = "chat"
"#,
        )
        .unwrap();
        let state = test_state(
            true,
            BTreeMap::new(),
            true,
            Some("original-provider".to_string()),
            Some(original_section),
        );
        restore_config_toml(&mut config, &state, PROVIDER_NAME).unwrap();
        let root = config.as_table().unwrap();
        assert_eq!(
            root.get("model_provider").unwrap().as_str(),
            Some("original-provider")
        );
        let section = root
            .get("model_providers")
            .unwrap()
            .as_table()
            .unwrap()
            .get("agentacle")
            .unwrap()
            .as_table()
            .unwrap();
        assert_eq!(
            section.get("base_url").unwrap().as_str(),
            Some("https://api.openai.com/v1")
        );
    }

    #[test]
    fn restore_config_toml_removes_model_when_not_previously_set() {
        let mut config: toml::Value = toml::from_str(
            r#"
model_provider = "agentacle"
model = "qwen3-coder-plus"

[model_providers.agentacle]
base_url = "http://127.0.0.1:8788/v1"
wire_api = "responses"
requires_openai_auth = true
"#,
        )
        .unwrap();
        let state = test_state(false, BTreeMap::new(), false, None, None);
        restore_config_toml(&mut config, &state, PROVIDER_NAME).unwrap();
        let root = config.as_table().unwrap();
        assert!(!root.contains_key("model"));
    }

    #[test]
    fn restore_config_toml_restores_previous_model() {
        let mut config: toml::Value = toml::from_str(
            r#"
model_provider = "agentacle"
model = "qwen3-coder-plus"

[model_providers.agentacle]
base_url = "http://127.0.0.1:8788/v1"
wire_api = "responses"
requires_openai_auth = true
"#,
        )
        .unwrap();
        let mut state = test_state(false, BTreeMap::new(), false, None, None);
        state.previous_model = Some(Some("gpt-4o".to_string()));
        restore_config_toml(&mut config, &state, PROVIDER_NAME).unwrap();
        let root = config.as_table().unwrap();
        assert_eq!(root.get("model").unwrap().as_str(), Some("gpt-4o"));
    }

    #[test]
    fn config_toml_matches_returns_true_when_synced() {
        let config: toml::Value = toml::from_str(
            r#"
model_provider = "agentacle"

[model_providers.agentacle]
name = "Agentacle"
base_url = "http://127.0.0.1:8788/v1"
wire_api = "responses"
requires_openai_auth = true
"#,
        )
        .unwrap();
        assert!(config_toml_matches(
            &config,
            "agentacle",
            "http://127.0.0.1:8788/v1"
        ));
    }

    #[test]
    fn config_toml_matches_returns_false_on_wrong_url() {
        let config: toml::Value = toml::from_str(
            r#"
model_provider = "agentacle"

[model_providers.agentacle]
base_url = "http://wrong:8788/v1"
wire_api = "responses"
requires_openai_auth = true
"#,
        )
        .unwrap();
        assert!(!config_toml_matches(
            &config,
            "agentacle",
            "http://127.0.0.1:8788/v1"
        ));
    }
}
