//! Gemini plugin compatibility mode.
//!
//! This is an explicitly user-enabled integration for IDE plugins that read
//! Gemini CLI's `settings.json`. Agentacle only manages a small `env` patch
//! that points those plugins at the local Gateway; real provider keys remain in
//! Agentacle's secret store.

use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::{data_dir, gateway_integration, record_activity};

const SETTINGS_AGENT_ID: &str = "gemini-plugin-compat";

const MANAGED_KEYS: &[&str] = &[
    "GOOGLE_GEMINI_BASE_URL",
    "GEMINI_API_BASE",
    "GEMINI_API_KEY",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeminiPluginCompatStatus {
    pub enabled: bool,
    pub synced: bool,
    pub settings_path: String,
    pub gateway_address: String,
    pub managed_env: BTreeMap<String, String>,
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
    settings_path: PathBuf,
    previous_settings_existed: bool,
    previous_env_existed: bool,
    previous_values: BTreeMap<String, Option<Value>>,
    last_synced_at: String,
    last_backup_path: Option<PathBuf>,
    #[serde(default)]
    gateway_request_count_baseline: Option<u64>,
    #[serde(default)]
    antigravity_settings_path: Option<PathBuf>,
    #[serde(default)]
    antigravity_previous_settings_existed: bool,
    #[serde(default)]
    antigravity_previous_env_existed: bool,
    #[serde(default)]
    antigravity_previous_values: BTreeMap<String, Option<Value>>,
    #[serde(default)]
    antigravity_last_backup_path: Option<PathBuf>,
}

#[tauri::command]
pub async fn gemini_plugin_compat_status() -> Result<GeminiPluginCompatStatus, String> {
    let state = read_state().map_err(|err| err.to_string())?;
    let settings_path = state
        .as_ref()
        .map(|s| s.settings_path.clone())
        .unwrap_or_else(default_settings_path);
    status_from_state(state, settings_path)
}

/// One-time migration: auto-disable Gemini plugin compat if it was previously enabled.
/// Antigravity IDE/CLI use Google OAuth + internal API protocol, bypassing the gateway.
/// This feature is no longer supported, so we clean up any leftover env patches.
pub fn migrate_disable_compat() {
    let was_enabled = match read_state() {
        Ok(Some(s)) => s.enabled,
        _ => return,
    };
    if !was_enabled {
        return;
    }

    tracing::info!("Gemini plugin compat was enabled but is no longer supported; auto-disabling");

    if let Err(err) = disable_compat() {
        tracing::warn!(error = %err, "Failed to auto-disable Gemini plugin compat");
        return;
    }

    // Record the auto-disable activity
    let _ = crate::record_activity(
        "gemini_plugin_compat.auto_disabled",
        "integration",
        Some("gemini-plugin-compat"),
        Some("Gemini plugin compatibility auto-disabled (unsupported)"),
        None,
    );
}

#[tauri::command]
pub async fn set_gemini_plugin_compat(enabled: bool) -> Result<GeminiPluginCompatStatus, String> {
    if enabled {
        ensure_gateway_running().await?;
        enable_compat()?;
        record_activity(
            "gemini_plugin_compat.enabled",
            "integration",
            Some("gemini-plugin-compat"),
            Some("Gemini plugin compatibility"),
            None,
        );
    } else {
        disable_compat()?;
        record_activity(
            "gemini_plugin_compat.disabled",
            "integration",
            Some("gemini-plugin-compat"),
            Some("Gemini plugin compatibility"),
            None,
        );
    }
    gemini_plugin_compat_status().await
}

fn status_from_state(
    state: Option<CompatState>,
    settings_path: PathBuf,
) -> Result<GeminiPluginCompatStatus, String> {
    let gw = gateway_integration::gateway_status();
    let gateway_address = gateway_base_url_from_status(&gw).unwrap_or_default();
    let managed_env = if gateway_address.is_empty() {
        BTreeMap::new()
    } else {
        expected_env_for_gateway(&gateway_address)
    };
    let settings = read_settings_or_empty(&settings_path)?;
    let synced = settings_env_matches(&settings, &managed_env);

    let antg_settings_path = state
        .as_ref()
        .and_then(|s| s.antigravity_settings_path.clone())
        .unwrap_or_else(antigravity_settings_path);
    let antg_settings = read_settings_or_empty(&antg_settings_path)?;
    let antg_synced = settings_env_matches(&antg_settings, &managed_env);

    let all_synced = synced && antg_synced;
    let enabled = state.as_ref().map(|s| s.enabled).unwrap_or(false);

    // Auto-disable when plugin compat is enabled but settings have drifted
    if enabled && !all_synced {
        let _ = disable_compat();
        // Re-read state and settings after auto-disable
        let state = read_state().map_err(|err| err.to_string())?;
        let settings = read_settings_or_empty(&settings_path)?;
        let synced = settings_env_matches(&settings, &managed_env);

        let antg_settings = read_settings_or_empty(&antg_settings_path)?;
        let antg_synced = settings_env_matches(&antg_settings, &managed_env);
        let all_synced = synced && antg_synced;

        let enabled = state.as_ref().map(|s| s.enabled).unwrap_or(false);

        let routed_request_count = state
            .as_ref()
            .and_then(|s| s.gateway_request_count_baseline)
            .map(|baseline| gw.request_count.saturating_sub(baseline));

        return Ok(GeminiPluginCompatStatus {
            enabled,
            synced: enabled && all_synced,
            settings_path: settings_path.to_string_lossy().to_string(),
            gateway_address,
            managed_env,
            last_synced_at: state.as_ref().map(|s| s.last_synced_at.clone()),
            last_backup_path: state
                .as_ref()
                .and_then(|s| s.last_backup_path.as_ref())
                .map(|p| p.to_string_lossy().to_string()),
            issue: Some("geminiPluginCompatIssueDrifted".to_string()),
            gateway_running: gw.running,
            routed_request_count,
            last_request_at: gw.last_request_at,
        });
    }

    let issue = if !enabled && all_synced {
        Some("geminiPluginCompatIssueStale".to_string())
    } else {
        None
    };

    let routed_request_count = state
        .as_ref()
        .and_then(|s| s.gateway_request_count_baseline)
        .map(|baseline| gw.request_count.saturating_sub(baseline));

    Ok(GeminiPluginCompatStatus {
        enabled,
        synced: enabled && all_synced,
        settings_path: settings_path.to_string_lossy().to_string(),
        gateway_address,
        managed_env,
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

fn restore_antigravity_env(settings: &mut Value, state: &CompatState) -> Result<(), String> {
    let root = settings
        .as_object_mut()
        .ok_or_else(|| "Gemini settings root must be a JSON object.".to_string())?;
    let Some(env_value) = root.get_mut("env") else {
        return Ok(());
    };
    let env_obj = env_value
        .as_object_mut()
        .ok_or_else(|| "Gemini settings env must be a JSON object.".to_string())?;

    for key in MANAGED_KEYS {
        match state.antigravity_previous_values.get(*key) {
            Some(Some(value)) => {
                env_obj.insert((*key).to_string(), value.clone());
            }
            _ => {
                env_obj.remove(*key);
            }
        }
    }

    if !state.antigravity_previous_env_existed && env_obj.is_empty() {
        root.remove("env");
    }
    Ok(())
}

fn enable_compat() -> Result<(), String> {
    let settings_path = default_settings_path();
    let previous_settings_existed = settings_path.exists();
    let mut settings = read_settings_or_empty(&settings_path)?;
    let env_existed = settings.get("env").is_some();

    let current_env = settings
        .get("env")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    if settings.get("env").is_some() && settings.get("env").and_then(Value::as_object).is_none() {
        return Err(
            "Gemini settings env must be a JSON object before Agentacle can manage it.".into(),
        );
    }

    let existing_state = read_state().map_err(|err| err.to_string())?;
    let previous_values = existing_state
        .as_ref()
        .filter(|s| s.enabled && s.settings_path == settings_path)
        .map(|s| s.previous_values.clone())
        .unwrap_or_else(|| snapshot_values(&current_env));
    let previous_env_existed = existing_state
        .as_ref()
        .filter(|s| s.enabled && s.settings_path == settings_path)
        .map(|s| s.previous_env_existed)
        .unwrap_or(env_existed);
    let previous_settings_existed = existing_state
        .as_ref()
        .filter(|s| s.enabled && s.settings_path == settings_path)
        .map(|s| s.previous_settings_existed)
        .unwrap_or(previous_settings_existed);

    let backup_path = backup_settings(&settings_path)?;
    let gateway_base_url = current_gateway_base_url()?;
    patch_env(&mut settings, &expected_env_for_gateway(&gateway_base_url))?;
    write_settings(&settings_path, &settings)?;

    // --- Antigravity IDE configuration ---
    let antg_settings_path = antigravity_settings_path();
    let antg_previous_settings_existed = antg_settings_path.exists();
    let mut antg_settings = read_settings_or_empty(&antg_settings_path)?;

    let antg_current_env = antg_settings
        .get("env")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();

    let antg_previous_values = existing_state
        .as_ref()
        .filter(|s| s.enabled && s.antigravity_settings_path.as_ref() == Some(&antg_settings_path))
        .map(|s| s.antigravity_previous_values.clone())
        .unwrap_or_else(|| snapshot_values(&antg_current_env));

    let antg_previous_env_existed = existing_state
        .as_ref()
        .filter(|s| s.enabled && s.antigravity_settings_path.as_ref() == Some(&antg_settings_path))
        .map(|s| s.antigravity_previous_env_existed)
        .unwrap_or(antg_settings.get("env").is_some());

    let antg_previous_settings_existed = existing_state
        .as_ref()
        .filter(|s| s.enabled && s.antigravity_settings_path.as_ref() == Some(&antg_settings_path))
        .map(|s| s.antigravity_previous_settings_existed)
        .unwrap_or(antg_previous_settings_existed);

    let antg_backup_path = backup_settings(&antg_settings_path)?;
    patch_env(
        &mut antg_settings,
        &expected_env_for_gateway(&gateway_base_url),
    )?;
    write_settings(&antg_settings_path, &antg_settings)?;
    // --- End Antigravity IDE configuration ---

    let baseline = gateway_integration::gateway_status().request_count;
    let state = CompatState {
        enabled: true,
        settings_path,
        previous_settings_existed,
        previous_env_existed,
        previous_values,
        last_synced_at: now_string(),
        last_backup_path: Some(backup_path),
        gateway_request_count_baseline: Some(baseline),
        antigravity_settings_path: Some(antg_settings_path),
        antigravity_previous_settings_existed: antg_previous_settings_existed,
        antigravity_previous_env_existed: antg_previous_env_existed,
        antigravity_previous_values: antg_previous_values,
        antigravity_last_backup_path: Some(antg_backup_path),
    };
    write_state(&state).map_err(|err| err.to_string())
}

fn disable_compat() -> Result<(), String> {
    let Some(state) = read_state().map_err(|err| err.to_string())? else {
        return Ok(());
    };
    let settings_path = state.settings_path.clone();
    let backup_path = backup_settings(&settings_path)?;

    if settings_path.exists() {
        let mut settings = read_settings_or_empty(&settings_path)?;
        restore_env(&mut settings, &state)?;

        if !state.previous_settings_existed && settings_object_is_empty(&settings) {
            fs::remove_file(&settings_path)
                .map_err(|e| format!("cannot remove Gemini settings: {e}"))?;
        } else {
            write_settings(&settings_path, &settings)?;
        }
    }

    // --- Antigravity IDE configuration ---
    let mut antg_backup_path = None;
    if let Some(ref antg_settings_path) = state.antigravity_settings_path {
        let antg_backup = backup_settings(antg_settings_path)?;
        antg_backup_path = Some(antg_backup);

        if antg_settings_path.exists() {
            let mut antg_settings = read_settings_or_empty(antg_settings_path)?;
            restore_antigravity_env(&mut antg_settings, &state)?;

            if !state.antigravity_previous_settings_existed
                && settings_object_is_empty(&antg_settings)
            {
                fs::remove_file(antg_settings_path)
                    .map_err(|e| format!("cannot remove Antigravity Gemini settings: {e}"))?;
            } else {
                write_settings(antg_settings_path, &antg_settings)?;
            }
        }
    }
    // --- End Antigravity IDE configuration ---

    let disabled_state = CompatState {
        enabled: false,
        settings_path,
        previous_settings_existed: state.previous_settings_existed,
        previous_env_existed: state.previous_env_existed,
        previous_values: state.previous_values,
        last_synced_at: now_string(),
        last_backup_path: Some(backup_path),
        gateway_request_count_baseline: None,
        antigravity_settings_path: state.antigravity_settings_path.clone(),
        antigravity_previous_settings_existed: state.antigravity_previous_settings_existed,
        antigravity_previous_env_existed: state.antigravity_previous_env_existed,
        antigravity_previous_values: state.antigravity_previous_values.clone(),
        antigravity_last_backup_path: antg_backup_path,
    };
    write_state(&disabled_state).map_err(|err| err.to_string())
}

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

fn expected_env_for_gateway(gateway_base_url: &str) -> BTreeMap<String, String> {
    BTreeMap::from([
        (
            "GOOGLE_GEMINI_BASE_URL".to_string(),
            gateway_base_url.to_string(),
        ),
        ("GEMINI_API_BASE".to_string(), gateway_base_url.to_string()),
        (
            "GEMINI_API_KEY".to_string(),
            crate::gateway_integration::gateway_key(),
        ),
    ])
}

fn current_gateway_base_url() -> Result<String, String> {
    let status = gateway_integration::gateway_status();
    gateway_base_url_from_status(&status).ok_or_else(|| {
        "Local Gateway address is not available. Start or retry the Gateway before enabling plugin compatibility.".into()
    })
}

fn gateway_base_url_from_status(status: &gateway_integration::GatewayStatus) -> Option<String> {
    if status.running && !status.address.trim().is_empty() {
        Some(format!("http://{}", status.address.trim()))
    } else {
        None
    }
}

fn read_settings_or_empty(path: &Path) -> Result<Value, String> {
    if !path.exists() {
        return Ok(Value::Object(Map::new()));
    }
    let raw = fs::read_to_string(path).map_err(|e| format!("cannot read Gemini settings: {e}"))?;
    if raw.trim().is_empty() {
        return Ok(Value::Object(Map::new()));
    }
    let value: Value =
        serde_json::from_str(&raw).map_err(|e| format!("invalid Gemini settings JSON: {e}"))?;
    if !value.is_object() {
        return Err("Gemini settings root must be a JSON object.".into());
    }
    Ok(value)
}

fn patch_env(settings: &mut Value, env: &BTreeMap<String, String>) -> Result<(), String> {
    let root = settings
        .as_object_mut()
        .ok_or_else(|| "Gemini settings root must be a JSON object.".to_string())?;
    let entry = root
        .entry("env".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    let env_obj = entry
        .as_object_mut()
        .ok_or_else(|| "Gemini settings env must be a JSON object.".to_string())?;
    for (key, value) in env {
        env_obj.insert(key.clone(), Value::String(value.clone()));
    }
    Ok(())
}

fn restore_env(settings: &mut Value, state: &CompatState) -> Result<(), String> {
    let root = settings
        .as_object_mut()
        .ok_or_else(|| "Gemini settings root must be a JSON object.".to_string())?;
    let Some(env_value) = root.get_mut("env") else {
        return Ok(());
    };
    let env_obj = env_value
        .as_object_mut()
        .ok_or_else(|| "Gemini settings env must be a JSON object.".to_string())?;

    for key in MANAGED_KEYS {
        match state.previous_values.get(*key) {
            Some(Some(value)) => {
                env_obj.insert((*key).to_string(), value.clone());
            }
            _ => {
                env_obj.remove(*key);
            }
        }
    }

    if !state.previous_env_existed && env_obj.is_empty() {
        root.remove("env");
    }
    Ok(())
}

fn snapshot_values(env: &Map<String, Value>) -> BTreeMap<String, Option<Value>> {
    MANAGED_KEYS
        .iter()
        .map(|key| ((*key).to_string(), env.get(*key).cloned()))
        .collect()
}

fn settings_env_matches(settings: &Value, expected: &BTreeMap<String, String>) -> bool {
    if expected.is_empty() {
        return false;
    }
    let Some(env) = settings.get("env").and_then(Value::as_object) else {
        return false;
    };
    expected
        .iter()
        .all(|(key, value)| env.get(key).and_then(Value::as_str) == Some(value.as_str()))
}

fn settings_object_is_empty(settings: &Value) -> bool {
    settings.as_object().map(|o| o.is_empty()).unwrap_or(false)
}

fn write_settings(path: &Path, settings: &Value) -> Result<(), String> {
    let content = serde_json::to_vec_pretty(settings)
        .map_err(|e| format!("cannot serialize Gemini settings: {e}"))?;
    atomic_write(path, &content).map_err(|e| format!("cannot write Gemini settings: {e}"))
}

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
    if path.exists() {
        fs::remove_file(path)?;
    }
    temp_path.persist(path).map(|_| ()).map_err(|e| e.error)
}

fn backup_settings(settings_path: &Path) -> Result<PathBuf, String> {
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
    let backup_path = backup_root.join("settings.json");
    if settings_path.exists() {
        fs::copy(settings_path, &backup_path)
            .map_err(|e| format!("cannot backup Gemini settings: {e}"))?;
        Ok(backup_path)
    } else {
        let marker_path = backup_root.join("settings.json.missing");
        fs::write(&marker_path, b"missing")
            .map_err(|e| format!("cannot write backup marker: {e}"))?;
        Ok(marker_path)
    }
}

fn state_path() -> Result<PathBuf, std::io::Error> {
    Ok(data_dir()
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::Other, err))?
        .join("gemini-plugin-compat.json"))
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

fn default_settings_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".gemini")
        .join("settings.json")
}

fn antigravity_settings_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".gemini")
        .join("antigravity-ide")
        .join("settings.json")
}

fn now_string() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(
        previous_env_existed: bool,
        previous_values: BTreeMap<String, Option<Value>>,
    ) -> CompatState {
        CompatState {
            enabled: true,
            settings_path: PathBuf::from("settings.json"),
            previous_settings_existed: true,
            previous_env_existed,
            previous_values,
            last_synced_at: "now".into(),
            last_backup_path: None,
            gateway_request_count_baseline: None,
            antigravity_settings_path: None,
            antigravity_previous_settings_existed: false,
            antigravity_previous_env_existed: false,
            antigravity_previous_values: BTreeMap::new(),
            antigravity_last_backup_path: None,
        }
    }

    #[test]
    fn restore_removes_only_values_agentacle_added() {
        let mut settings = serde_json::json!({
            "env": {
                "GOOGLE_GEMINI_BASE_URL": "http://127.0.0.1:8788",
                "GEMINI_API_BASE": "http://127.0.0.1:8788",
                "GEMINI_API_KEY": "runtimedeck-gateway",
                "OTHER": "keep"
            }
        });

        restore_env(&mut settings, &state(true, snapshot_values(&Map::new()))).unwrap();

        let env = settings.get("env").and_then(Value::as_object).unwrap();
        assert_eq!(env.get("OTHER").and_then(Value::as_str), Some("keep"));
        assert!(!env.contains_key("GOOGLE_GEMINI_BASE_URL"));
        assert!(!env.contains_key("GEMINI_API_BASE"));
        assert!(!env.contains_key("GEMINI_API_KEY"));
    }

    #[test]
    fn restore_preserves_user_values_that_existed_before_enable() {
        let mut previous = BTreeMap::new();
        previous.insert(
            "GOOGLE_GEMINI_BASE_URL".into(),
            Some(Value::String("https://old.example".into())),
        );
        previous.insert(
            "GEMINI_API_BASE".into(),
            Some(Value::String("https://old.api.example".into())),
        );
        previous.insert("GEMINI_API_KEY".into(), None);
        let mut settings = serde_json::json!({
            "env": {
                "GOOGLE_GEMINI_BASE_URL": "http://127.0.0.1:8788",
                "GEMINI_API_BASE": "http://127.0.0.1:8788",
                "GEMINI_API_KEY": "runtimedeck-gateway"
            }
        });

        restore_env(&mut settings, &state(true, previous)).unwrap();

        let env = settings.get("env").and_then(Value::as_object).unwrap();
        assert_eq!(
            env.get("GOOGLE_GEMINI_BASE_URL").and_then(Value::as_str),
            Some("https://old.example")
        );
        assert_eq!(
            env.get("GEMINI_API_BASE").and_then(Value::as_str),
            Some("https://old.api.example")
        );
        assert!(!env.contains_key("GEMINI_API_KEY"));
    }

    #[test]
    fn restore_removes_env_when_agentacle_created_it() {
        let mut settings = serde_json::json!({
            "env": {
                "GOOGLE_GEMINI_BASE_URL": "http://127.0.0.1:8788",
                "GEMINI_API_BASE": "http://127.0.0.1:8788",
                "GEMINI_API_KEY": "runtimedeck-gateway"
            }
        });

        restore_env(&mut settings, &state(false, snapshot_values(&Map::new()))).unwrap();

        assert!(settings.get("env").is_none());
    }

    #[test]
    fn restore_antigravity_removes_only_values_agentacle_added() {
        let mut settings = serde_json::json!({
            "env": {
                "GOOGLE_GEMINI_BASE_URL": "http://127.0.0.1:8788",
                "GEMINI_API_BASE": "http://127.0.0.1:8788",
                "GEMINI_API_KEY": "runtimedeck-gateway",
                "OTHER": "keep"
            }
        });

        let mut antg_state = state(true, BTreeMap::new());
        antg_state.antigravity_previous_values = snapshot_values(&Map::new());
        antg_state.antigravity_previous_env_existed = true;

        restore_antigravity_env(&mut settings, &antg_state).unwrap();

        let env = settings.get("env").and_then(Value::as_object).unwrap();
        assert_eq!(env.get("OTHER").and_then(Value::as_str), Some("keep"));
        assert!(!env.contains_key("GOOGLE_GEMINI_BASE_URL"));
        assert!(!env.contains_key("GEMINI_API_BASE"));
        assert!(!env.contains_key("GEMINI_API_KEY"));
    }

    #[test]
    fn gateway_base_url_uses_bound_gateway_address() {
        let status = gateway_integration::GatewayStatus {
            running: true,
            port: 49231,
            address: "127.0.0.1:49231".into(),
            request_count: 0,
            started_at: None,
            last_request_at: None,
            error: None,
        };

        assert_eq!(
            gateway_base_url_from_status(&status).as_deref(),
            Some("http://127.0.0.1:49231")
        );
    }

    #[test]
    fn gateway_base_url_is_unavailable_without_runtime_address() {
        let status = gateway_integration::GatewayStatus {
            running: false,
            port: 0,
            address: String::new(),
            request_count: 0,
            started_at: None,
            last_request_at: None,
            error: None,
        };

        assert!(gateway_base_url_from_status(&status).is_none());
    }
}
