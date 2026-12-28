//! Agentacle-managed Claude Code hooks for the desktop monitor.
//!
//! Hook payloads are sent to the loopback Gateway. The receiver keeps only
//! lifecycle metadata and deliberately discards tool inputs and command text.

use chrono::Utc;
use serde_json::{json, Map, Value};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

const HOOK_PATH: &str = "/_agentacle/claude-hook";
/// Path used while the product was called RuntimeDeck. Hooks carrying it are
/// still ours: the next sync replaces them with the current path.
const LEGACY_HOOK_PATH: &str = "/_runtimedeck/claude-hook";
const HOOK_EVENTS: &[(&str, Option<&str>)] = &[
    ("PermissionRequest", Some("*")),
    ("Notification", Some("permission_prompt")),
    ("UserPromptSubmit", None),
    ("PostToolUse", Some("*")),
    ("PostToolUseFailure", Some("*")),
    ("Stop", None),
    ("StopFailure", None),
    ("SessionEnd", None),
];

pub fn endpoint_from_gateway_address(address: &str) -> Option<String> {
    let address = address.trim();
    (!address.is_empty()).then(|| {
        format!(
            "http://{address}{HOOK_PATH}?token={}",
            crate::gateway_integration::gateway_key()
        )
    })
}

pub fn sync(enabled: bool, endpoint: Option<&str>) -> Result<(), String> {
    let path = default_settings_path();
    sync_at_path(&path, enabled, endpoint)
}

fn sync_at_path(path: &Path, enabled: bool, endpoint: Option<&str>) -> Result<(), String> {
    sync_at_path_with_backup(path, enabled, endpoint, None)
}

fn sync_at_path_with_backup(
    path: &Path,
    enabled: bool,
    endpoint: Option<&str>,
    backup_base: Option<&Path>,
) -> Result<(), String> {
    let mut settings = read_settings_or_empty(path)?;
    let before = settings.clone();
    remove_managed_hooks(&mut settings)?;
    if enabled {
        let endpoint = endpoint
            .filter(|value| value.starts_with("http://127.0.0.1:"))
            .ok_or_else(|| "Claude monitor hook requires a loopback Gateway address".to_string())?;
        add_managed_hooks(&mut settings, endpoint)?;
    }
    if settings == before {
        return Ok(());
    }

    backup_settings(path, backup_base)?;
    if !path.exists() && settings.as_object().is_some_and(Map::is_empty) {
        return Ok(());
    }
    write_settings(path, &settings)
}

fn add_managed_hooks(settings: &mut Value, endpoint: &str) -> Result<(), String> {
    let root = settings
        .as_object_mut()
        .ok_or_else(|| "Claude settings root must be a JSON object".to_string())?;
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| "Claude settings hooks must be a JSON object".to_string())?;

    for (event, matcher) in HOOK_EVENTS {
        let groups = hooks
            .entry((*event).to_string())
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()
            .ok_or_else(|| format!("Claude {event} hooks must be an array"))?;
        let mut group = json!({
            "hooks": [{
                "type": "http",
                "url": endpoint,
                "timeout": 1
            }]
        });
        if let Some(matcher) = matcher {
            group
                .as_object_mut()
                .expect("hook group is an object")
                .insert("matcher".into(), Value::String((*matcher).into()));
        }
        groups.push(group);
    }
    Ok(())
}

fn remove_managed_hooks(settings: &mut Value) -> Result<(), String> {
    let root = settings
        .as_object_mut()
        .ok_or_else(|| "Claude settings root must be a JSON object".to_string())?;
    let Some(hooks_value) = root.get_mut("hooks") else {
        return Ok(());
    };
    let hooks = hooks_value
        .as_object_mut()
        .ok_or_else(|| "Claude settings hooks must be a JSON object".to_string())?;
    let event_names = hooks.keys().cloned().collect::<Vec<_>>();
    for event_name in event_names {
        let Some(groups) = hooks.get_mut(&event_name).and_then(Value::as_array_mut) else {
            continue;
        };
        for group in groups.iter_mut() {
            if let Some(handlers) = group.get_mut("hooks").and_then(Value::as_array_mut) {
                handlers.retain(|handler| !is_managed_handler(handler));
            }
        }
        groups.retain(|group| {
            group
                .get("hooks")
                .and_then(Value::as_array)
                .is_none_or(|handlers| !handlers.is_empty())
        });
        if groups.is_empty() {
            hooks.remove(&event_name);
        }
    }
    if hooks.is_empty() {
        root.remove("hooks");
    }
    Ok(())
}

fn is_managed_handler(handler: &Value) -> bool {
    handler.get("type").and_then(Value::as_str) == Some("http")
        && handler
            .get("url")
            .and_then(Value::as_str)
            .is_some_and(|url| {
                // Compare without the query: it carries the gateway token.
                let endpoint = url.split('?').next().unwrap_or(url);
                endpoint.starts_with("http://127.0.0.1:")
                    && (endpoint.ends_with(HOOK_PATH) || endpoint.ends_with(LEGACY_HOOK_PATH))
            })
}

fn read_settings_or_empty(path: &Path) -> Result<Value, String> {
    if !path.exists() {
        return Ok(Value::Object(Map::new()));
    }
    let raw = fs::read_to_string(path)
        .map_err(|error| format!("cannot read Claude settings: {error}"))?;
    if raw.trim().is_empty() {
        return Ok(Value::Object(Map::new()));
    }
    let raw = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let value: Value = serde_json::from_str(raw)
        .map_err(|error| format!("invalid Claude settings JSON: {error}"))?;
    if !value.is_object() {
        return Err("Claude settings root must be a JSON object".into());
    }
    Ok(value)
}

fn write_settings(path: &Path, settings: &Value) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "Claude settings path has no parent".to_string())?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("cannot create Claude settings directory: {error}"))?;
    let mut content = serde_json::to_vec_pretty(settings)
        .map_err(|error| format!("cannot serialize Claude settings: {error}"))?;
    let has_utf8_bom = path.exists()
        && fs::read(path)
            .map_err(|error| format!("cannot read existing Claude settings: {error}"))?
            .starts_with(b"\xef\xbb\xbf");
    if has_utf8_bom {
        content.splice(0..0, b"\xef\xbb\xbf".iter().copied());
    }
    let mut temp = tempfile::NamedTempFile::new_in(parent)
        .map_err(|error| format!("cannot create temporary Claude settings: {error}"))?;
    temp.write_all(&content)
        .map_err(|error| format!("cannot write temporary Claude settings: {error}"))?;
    temp.flush()
        .map_err(|error| format!("cannot flush temporary Claude settings: {error}"))?;
    let temp = temp.into_temp_path();
    if path.exists() {
        fs::remove_file(path)
            .map_err(|error| format!("cannot replace Claude settings: {error}"))?;
    }
    temp.persist(path)
        .map(|_| ())
        .map_err(|error| format!("cannot persist Claude settings: {}", error.error))
}

fn backup_settings(path: &Path, backup_base: Option<&Path>) -> Result<PathBuf, String> {
    let base = match backup_base {
        Some(base) => base.to_path_buf(),
        None => dirs::home_dir()
            .ok_or_else(|| "home directory not found".to_string())?
            .join(".agentacle")
            .join("backups")
            .join("claude-monitor-hook"),
    };
    let root = base.join(format!(
        "{}-{}",
        Utc::now().format("%Y%m%d%H%M%S%.3f"),
        std::process::id()
    ));
    fs::create_dir_all(&root).map_err(|error| format!("cannot create backup: {error}"))?;
    let backup = root.join("settings.json");
    if path.exists() {
        fs::copy(path, &backup)
            .map_err(|error| format!("cannot backup Claude settings: {error}"))?;
    } else {
        fs::write(root.join("settings.json.missing"), b"missing")
            .map_err(|error| format!("cannot write backup marker: {error}"))?;
    }
    Ok(backup)
}

fn default_settings_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".claude")
        .join("settings.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_and_removes_only_agentacle_hooks() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("settings.json");
        fs::write(
            &path,
            r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"keep"}]}]},"other":true}"#,
        )
        .unwrap();

        let backups = temp.path().join("backups");
        sync_at_path_with_backup(
            &path,
            true,
            Some("http://127.0.0.1:8788/_agentacle/claude-hook"),
            Some(&backups),
        )
        .unwrap();
        let enabled = read_settings_or_empty(&path).unwrap();
        assert!(enabled.pointer("/hooks/PermissionRequest").is_some());
        assert_eq!(
            enabled
                .pointer("/hooks/Stop/0/hooks/0/command")
                .and_then(Value::as_str),
            Some("keep")
        );

        sync_at_path_with_backup(&path, false, None, Some(&backups)).unwrap();
        let disabled = read_settings_or_empty(&path).unwrap();
        assert!(disabled.pointer("/hooks/PermissionRequest").is_none());
        assert_eq!(
            disabled
                .pointer("/hooks/Stop/0/hooks/0/command")
                .and_then(Value::as_str),
            Some("keep")
        );
        assert_eq!(disabled.get("other").and_then(Value::as_bool), Some(true));
    }

    #[test]
    fn replaces_hooks_installed_under_the_old_name() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("settings.json");
        fs::write(
            &path,
            r#"{"hooks":{"Stop":[{"hooks":[{"type":"http","url":"http://127.0.0.1:8788/_runtimedeck/claude-hook?token=old"}]}]}}"#,
        )
        .unwrap();

        sync_at_path(
            &path,
            true,
            Some("http://127.0.0.1:8788/_agentacle/claude-hook?token=new"),
        )
        .unwrap();
        let raw = fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("_runtimedeck"));
        assert!(raw.contains("/_agentacle/claude-hook?token=new"));
    }

    #[test]
    fn accepts_and_preserves_utf8_bom() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("settings.json");
        fs::write(&path, b"\xef\xbb\xbf{\"other\":true}").unwrap();

        sync_at_path(
            &path,
            true,
            Some("http://127.0.0.1:8788/_agentacle/claude-hook"),
        )
        .unwrap();
        assert!(fs::read(&path).unwrap().starts_with(b"\xef\xbb\xbf"));
        assert!(read_settings_or_empty(&path)
            .unwrap()
            .pointer("/hooks/PermissionRequest")
            .is_some());

        sync_at_path(&path, false, None).unwrap();
        let written = fs::read(&path).unwrap();
        assert!(written.starts_with(b"\xef\xbb\xbf"));
        assert_eq!(
            read_settings_or_empty(&path)
                .unwrap()
                .get("other")
                .and_then(Value::as_bool),
            Some(true)
        );
    }
}
