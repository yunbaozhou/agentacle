//! Claude plugin compatibility mode.
//!
//! This is an explicitly user-enabled integration for IDE plugins that read
//! Claude Code's `settings.json`. Agentacle only manages a small `env` patch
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

const SETTINGS_AGENT_ID: &str = "claude-plugin-compat";

const MANAGED_KEYS: &[&str] = &[
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudePluginCompatStatus {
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
}

#[tauri::command]
pub async fn claude_plugin_compat_status() -> Result<ClaudePluginCompatStatus, String> {
    let state = read_state().map_err(|err| err.to_string())?;
    let settings_path = state
        .as_ref()
        .map(|s| s.settings_path.clone())
        .unwrap_or_else(default_settings_path);
    status_from_state(state, settings_path)
}

#[tauri::command]
pub async fn set_claude_plugin_compat(enabled: bool) -> Result<ClaudePluginCompatStatus, String> {
    if enabled {
        ensure_gateway_running().await?;
        enable_compat()?;
        record_activity(
            "claude_plugin_compat.enabled",
            "integration",
            Some("claude-plugin-compat"),
            Some("Claude plugin compatibility"),
            None,
        );
    } else {
        disable_compat()?;
        record_activity(
            "claude_plugin_compat.disabled",
            "integration",
            Some("claude-plugin-compat"),
            Some("Claude plugin compatibility"),
            None,
        );
    }
    claude_plugin_compat_status().await
}

fn status_from_state(
    state: Option<CompatState>,
    settings_path: PathBuf,
) -> Result<ClaudePluginCompatStatus, String> {
    let gw = gateway_integration::gateway_status();
    let gateway_address = gateway_base_url_from_status(&gw).unwrap_or_default();
    let managed_env = if gateway_address.is_empty() {
        BTreeMap::new()
    } else {
        expected_env_for_gateway(&gateway_address)
    };
    let settings = read_settings_or_empty(&settings_path)?;
    let synced = settings_env_matches(&settings, &managed_env);
    let enabled = state.as_ref().map(|s| s.enabled).unwrap_or(false);

    // A status read can race gateway startup. Never restore old credentials on a read.
    let managed_env = managed_env
        .into_iter()
        .map(|(name, value)| {
            let value = if name == "ANTHROPIC_BASE_URL" {
                value
            } else {
                "••••".to_string()
            };
            (name, value)
        })
        .collect();
    let issue = if enabled && gw.running && !synced {
        Some("claudePluginCompatIssueDrifted".to_string())
    } else if !enabled && synced {
        Some("claudePluginCompatIssueStale".to_string())
    } else {
        None
    };

    let routed_request_count = state
        .as_ref()
        .and_then(|s| s.gateway_request_count_baseline)
        .map(|baseline| gw.request_count.saturating_sub(baseline));

    Ok(ClaudePluginCompatStatus {
        enabled,
        synced: enabled && synced,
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

fn can_sync(settings: &Value) -> bool {
    let env = &settings["env"];
    env["ANTHROPIC_BASE_URL"]
        .as_str()
        .is_some_and(gateway_integration::managed_address)
        && ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"]
            .iter()
            .all(|key| {
                env[*key].is_null()
                    || env[*key]
                        .as_str()
                        .is_some_and(gateway_integration::managed_key)
            })
}

pub(crate) fn sync_enabled_gateway() -> Result<(), String> {
    let Some(mut state) = read_state()
        .map_err(|e| e.to_string())?
        .filter(|s| s.enabled)
    else {
        return Ok(());
    };
    if state.settings_path != default_settings_path() || state.settings_path.is_symlink() {
        return Ok(());
    }
    let mut settings = read_settings_or_empty(&state.settings_path)?;
    let expected = expected_env_for_gateway(&current_gateway_base_url()?);
    if !can_sync(&settings) || settings_env_matches(&settings, &expected) {
        return Ok(());
    }
    patch_env(&mut settings, &expected)?;
    state.last_backup_path = Some(backup_settings(&state.settings_path)?);
    write_settings(&state.settings_path, &settings)?;
    state.last_synced_at = now_string();
    write_state(&state).map_err(|e| e.to_string())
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
            "Claude settings env must be a JSON object before Agentacle can manage it.".into(),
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
                .map_err(|e| format!("cannot remove Claude settings: {e}"))?;
        } else {
            write_settings(&settings_path, &settings)?;
        }
    }

    let disabled_state = CompatState {
        enabled: false,
        settings_path,
        previous_settings_existed: state.previous_settings_existed,
        previous_env_existed: state.previous_env_existed,
        previous_values: state.previous_values,
        last_synced_at: now_string(),
        last_backup_path: Some(backup_path),
        gateway_request_count_baseline: None,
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
            "ANTHROPIC_BASE_URL".to_string(),
            gateway_base_url.to_string(),
        ),
        (
            "ANTHROPIC_API_KEY".to_string(),
            crate::gateway_integration::gateway_key(),
        ),
        (
            "ANTHROPIC_AUTH_TOKEN".to_string(),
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
    let raw = fs::read_to_string(path).map_err(|e| format!("cannot read Claude settings: {e}"))?;
    if raw.trim().is_empty() {
        return Ok(Value::Object(Map::new()));
    }
    let value: Value =
        serde_json::from_str(&raw).map_err(|e| format!("invalid Claude settings JSON: {e}"))?;
    if !value.is_object() {
        return Err("Claude settings root must be a JSON object.".into());
    }
    Ok(value)
}

fn patch_env(settings: &mut Value, env: &BTreeMap<String, String>) -> Result<(), String> {
    let root = settings
        .as_object_mut()
        .ok_or_else(|| "Claude settings root must be a JSON object.".to_string())?;
    let entry = root
        .entry("env".to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    let env_obj = entry
        .as_object_mut()
        .ok_or_else(|| "Claude settings env must be a JSON object.".to_string())?;
    for (key, value) in env {
        env_obj.insert(key.clone(), Value::String(value.clone()));
    }
    Ok(())
}

fn restore_env(settings: &mut Value, state: &CompatState) -> Result<(), String> {
    let root = settings
        .as_object_mut()
        .ok_or_else(|| "Claude settings root must be a JSON object.".to_string())?;
    let Some(env_value) = root.get_mut("env") else {
        return Ok(());
    };
    let env_obj = env_value
        .as_object_mut()
        .ok_or_else(|| "Claude settings env must be a JSON object.".to_string())?;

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
        .map_err(|e| format!("cannot serialize Claude settings: {e}"))?;
    atomic_write(path, &content).map_err(|e| format!("cannot write Claude settings: {e}"))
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
            .map_err(|e| format!("cannot backup Claude settings: {e}"))?;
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
        .join("claude-plugin-compat.json"))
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
        .join(".claude")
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
        }
    }

    #[test]
    fn gateway_sync_rejects_foreign_credentials_and_nonlocal_endpoints() {
        let mut settings =
            serde_json::json!({"env":{"ANTHROPIC_BASE_URL":"http://127.0.0.1:8788"}});
        assert!(can_sync(&settings));
        settings["env"]["ANTHROPIC_AUTH_TOKEN"] = Value::String("user-value".into());
        assert!(!can_sync(&settings));
        settings["env"]["ANTHROPIC_AUTH_TOKEN"] =
            Value::String(agentacle_gateway::generate_token());
        assert!(can_sync(&settings));
        settings["env"]["ANTHROPIC_BASE_URL"] =
            Value::String("http://127.0.0.1:8788@remote".into());
        assert!(!can_sync(&settings));
    }

    #[test]
    fn restore_removes_only_values_agentacle_added() {
        let mut settings = serde_json::json!({
            "env": {
                "ANTHROPIC_BASE_URL": "http://127.0.0.1:8788",
                "ANTHROPIC_API_KEY": "runtimedeck-gateway",
                "ANTHROPIC_AUTH_TOKEN": "runtimedeck-gateway",
                "OTHER": "keep"
            }
        });

        restore_env(&mut settings, &state(true, snapshot_values(&Map::new()))).unwrap();

        let env = settings.get("env").and_then(Value::as_object).unwrap();
        assert_eq!(env.get("OTHER").and_then(Value::as_str), Some("keep"));
        assert!(!env.contains_key("ANTHROPIC_BASE_URL"));
        assert!(!env.contains_key("ANTHROPIC_API_KEY"));
        assert!(!env.contains_key("ANTHROPIC_AUTH_TOKEN"));
    }

    #[test]
    fn restore_preserves_user_values_that_existed_before_enable() {
        let mut previous = BTreeMap::new();
        previous.insert(
            "ANTHROPIC_BASE_URL".into(),
            Some(Value::String("https://old.example".into())),
        );
        previous.insert("ANTHROPIC_API_KEY".into(), None);
        previous.insert("ANTHROPIC_AUTH_TOKEN".into(), None);
        let mut settings = serde_json::json!({
            "env": {
                "ANTHROPIC_BASE_URL": "http://127.0.0.1:8788",
                "ANTHROPIC_API_KEY": "runtimedeck-gateway",
                "ANTHROPIC_AUTH_TOKEN": "runtimedeck-gateway"
            }
        });

        restore_env(&mut settings, &state(true, previous)).unwrap();

        let env = settings.get("env").and_then(Value::as_object).unwrap();
        assert_eq!(
            env.get("ANTHROPIC_BASE_URL").and_then(Value::as_str),
            Some("https://old.example")
        );
        assert!(!env.contains_key("ANTHROPIC_API_KEY"));
        assert!(!env.contains_key("ANTHROPIC_AUTH_TOKEN"));
    }

    #[test]
    fn restore_removes_env_when_agentacle_created_it() {
        let mut settings = serde_json::json!({
            "env": {
                "ANTHROPIC_BASE_URL": "http://127.0.0.1:8788",
                "ANTHROPIC_API_KEY": "runtimedeck-gateway",
                "ANTHROPIC_AUTH_TOKEN": "runtimedeck-gateway"
            }
        });

        restore_env(&mut settings, &state(false, snapshot_values(&Map::new()))).unwrap();

        assert!(settings.get("env").is_none());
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
