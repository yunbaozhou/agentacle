//! Agentacle-managed Codex CLI hooks for the desktop monitor.
//!
//! Unlike Claude (which supports HTTP hooks), Codex only supports `"type":
//! "command"` hooks.  We install a self-contained PowerShell one-liner that
//! reads the JSON payload from stdin and POSTs it to the loopback Gateway.

use chrono::Utc;
use serde_json::{json, Map, Value};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

const HOOK_PATH: &str = "/_agentacle/codex-hook";
/// Path used while the product was called RuntimeDeck. Hooks carrying it are
/// still ours: the next sync replaces them with the current path.
const LEGACY_HOOK_PATH: &str = "/_runtimedeck/codex-hook";

/// Events to install and their matchers.
///
/// | Event              | Matcher            | Rationale                       |
/// |--------------------|--------------------|---------------------------------|
/// | SessionStart       | startup\|resume    | Session lifecycle begin         |
/// | UserPromptSubmit   | —                  | User sent a prompt → Running    |
/// | PreToolUse         | .*                 | Tool about to run → Running     |
/// | PostToolUse        | .*                 | Tool finished → Running         |
/// | PermissionRequest  | .*                 | Waiting for user → Amber        |
/// | SessionEnd         | —                  | Session lifecycle end → Green   |
const HOOK_EVENTS: &[(&str, Option<&str>)] = &[
    ("SessionStart", Some("startup|resume")),
    ("UserPromptSubmit", None),
    ("PreToolUse", Some(".*")),
    ("PostToolUse", Some(".*")),
    ("PermissionRequest", Some(".*")),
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
    let path = default_hooks_path();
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
    let mut config = read_hooks_or_empty(path)?;
    let before = config.clone();
    remove_managed_hooks(&mut config)?;
    if enabled {
        let endpoint = endpoint
            .filter(|value| value.starts_with("http://127.0.0.1:"))
            .ok_or_else(|| "Codex monitor hook requires a loopback Gateway address".to_string())?;
        add_managed_hooks(&mut config, endpoint)?;
    }
    if config == before {
        return Ok(());
    }

    backup_hooks(path, backup_base)?;
    if !path.exists() && config.as_object().is_some_and(Map::is_empty) {
        return Ok(());
    }
    write_hooks(path, &config)
}

/// Build the inline command that reads the hook's stdin JSON and POSTs it.
///
/// Codex runs hook commands through the platform shell, so the command has
/// to be written for it: PowerShell on Windows, `curl` everywhere else. Both
/// give up after one second and never fail the hook.
fn build_command(endpoint: &str) -> String {
    build_command_for(endpoint, cfg!(windows))
}

fn build_command_for(endpoint: &str, windows: bool) -> String {
    if windows {
        format!(
            "powershell -NoProfile -ExecutionPolicy Bypass -Command \
             \"$b=$input|Out-String;\
             try{{Invoke-RestMethod '{endpoint}' -Method POST -Body $b \
             -ContentType 'application/json' -TimeoutSec 1 2>$null|Out-Null}}\
             catch{{}}\""
        )
    } else {
        format!(
            "curl -s -m 1 -X POST -H 'Content-Type: application/json' \
             --data-binary @- '{endpoint}' >/dev/null 2>&1 || true"
        )
    }
}

fn add_managed_hooks(config: &mut Value, endpoint: &str) -> Result<(), String> {
    let root = config
        .as_object_mut()
        .ok_or_else(|| "Codex hooks.json root must be a JSON object".to_string())?;
    let hooks = root
        .entry("hooks")
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| "Codex hooks.json \"hooks\" must be a JSON object".to_string())?;

    let command = build_command(endpoint);

    for (event, matcher) in HOOK_EVENTS {
        let groups = hooks
            .entry((*event).to_string())
            .or_insert_with(|| Value::Array(Vec::new()))
            .as_array_mut()
            .ok_or_else(|| format!("Codex {event} hooks must be an array"))?;
        let mut group = json!({
            "hooks": [{
                "type": "command",
                "command": command,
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

fn remove_managed_hooks(config: &mut Value) -> Result<(), String> {
    let root = config
        .as_object_mut()
        .ok_or_else(|| "Codex hooks.json root must be a JSON object".to_string())?;
    let Some(hooks_value) = root.get_mut("hooks") else {
        return Ok(());
    };
    let hooks = hooks_value
        .as_object_mut()
        .ok_or_else(|| "Codex hooks.json \"hooks\" must be a JSON object".to_string())?;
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

/// A handler is Agentacle-managed if it is a `"type": "command"` whose
/// command string contains the Gateway hook path (so we never touch the
/// user's own hooks).
fn is_managed_handler(handler: &Value) -> bool {
    handler.get("type").and_then(Value::as_str) == Some("command")
        && handler
            .get("command")
            .and_then(Value::as_str)
            .is_some_and(|cmd| cmd.contains(HOOK_PATH) || cmd.contains(LEGACY_HOOK_PATH))
}

fn read_hooks_or_empty(path: &Path) -> Result<Value, String> {
    if !path.exists() {
        return Ok(json!({"hooks": {}}));
    }
    let raw = fs::read_to_string(path)
        .map_err(|error| format!("cannot read Codex hooks.json: {error}"))?;
    if raw.trim().is_empty() {
        return Ok(json!({"hooks": {}}));
    }
    let raw = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let value: Value =
        serde_json::from_str(raw).map_err(|error| format!("invalid Codex hooks.json: {error}"))?;
    if !value.is_object() {
        return Err("Codex hooks.json root must be a JSON object".into());
    }
    Ok(value)
}

fn write_hooks(path: &Path, config: &Value) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "Codex hooks path has no parent".to_string())?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("cannot create Codex hooks directory: {error}"))?;
    let mut content = serde_json::to_vec_pretty(config)
        .map_err(|error| format!("cannot serialize Codex hooks: {error}"))?;
    let has_utf8_bom = path.exists()
        && fs::read(path)
            .map_err(|error| format!("cannot read existing Codex hooks.json: {error}"))?
            .starts_with(b"\xef\xbb\xbf");
    if has_utf8_bom {
        content.splice(0..0, b"\xef\xbb\xbf".iter().copied());
    }
    let mut temp = tempfile::NamedTempFile::new_in(parent)
        .map_err(|error| format!("cannot create temporary Codex hooks: {error}"))?;
    temp.write_all(&content)
        .map_err(|error| format!("cannot write temporary Codex hooks: {error}"))?;
    temp.flush()
        .map_err(|error| format!("cannot flush temporary Codex hooks: {error}"))?;
    let temp = temp.into_temp_path();
    if path.exists() {
        fs::remove_file(path).map_err(|error| format!("cannot replace Codex hooks: {error}"))?;
    }
    temp.persist(path)
        .map(|_| ())
        .map_err(|error| format!("cannot persist Codex hooks: {}", error.error))
}

fn backup_hooks(path: &Path, backup_base: Option<&Path>) -> Result<PathBuf, String> {
    let base = match backup_base {
        Some(base) => base.to_path_buf(),
        None => dirs::home_dir()
            .ok_or_else(|| "home directory not found".to_string())?
            .join(".agentacle")
            .join("backups")
            .join("codex-monitor-hook"),
    };
    let root = base.join(format!(
        "{}-{}",
        Utc::now().format("%Y%m%d%H%M%S%.3f"),
        std::process::id()
    ));
    fs::create_dir_all(&root).map_err(|error| format!("cannot create backup: {error}"))?;
    let backup = root.join("hooks.json");
    if path.exists() {
        fs::copy(path, &backup).map_err(|error| format!("cannot backup Codex hooks: {error}"))?;
    } else {
        fs::write(root.join("hooks.json.missing"), b"missing")
            .map_err(|error| format!("cannot write backup marker: {error}"))?;
    }
    Ok(backup)
}

fn default_hooks_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".codex")
        .join("hooks.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_and_removes_only_agentacle_hooks() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("hooks.json");
        // Pre-existing user hook (SessionStart PowerShell script)
        fs::write(
            &path,
            r#"{"hooks":{"SessionStart":[{"hooks":[{"type":"command","command":"powershell -File keep.ps1","timeout":10}]}]}}"#,
        )
        .unwrap();

        let backups = temp.path().join("backups");
        sync_at_path_with_backup(
            &path,
            true,
            Some("http://127.0.0.1:8788/_agentacle/codex-hook"),
            Some(&backups),
        )
        .unwrap();
        let enabled = read_hooks_or_empty(&path).unwrap();

        // Agentacle hooks added for monitored events
        assert!(enabled.pointer("/hooks/PreToolUse").is_some());
        assert!(enabled.pointer("/hooks/PostToolUse").is_some());
        assert!(enabled.pointer("/hooks/PermissionRequest").is_some());
        assert!(enabled.pointer("/hooks/SessionEnd").is_some());
        assert!(enabled.pointer("/hooks/UserPromptSubmit").is_some());

        // User's pre-existing hook preserved
        let session_start = enabled
            .pointer("/hooks/SessionStart")
            .unwrap()
            .as_array()
            .unwrap();
        assert!(
            session_start.iter().any(|group| {
                group
                    .pointer("/hooks/0/command")
                    .and_then(Value::as_str)
                    .is_some_and(|cmd| cmd.contains("keep.ps1"))
            }),
            "user's pre-existing SessionStart hook must be preserved"
        );

        // Disable — removes only Agentacle hooks
        sync_at_path_with_backup(&path, false, None, Some(&backups)).unwrap();
        let disabled = read_hooks_or_empty(&path).unwrap();
        assert!(disabled.pointer("/hooks/PreToolUse").is_none());
        assert!(disabled.pointer("/hooks/SessionEnd").is_none());

        // User hook still there
        let session_start = disabled
            .pointer("/hooks/SessionStart")
            .unwrap()
            .as_array()
            .unwrap();
        assert!(session_start.iter().any(|group| {
            group
                .pointer("/hooks/0/command")
                .and_then(Value::as_str)
                .is_some_and(|cmd| cmd.contains("keep.ps1"))
        }));
    }

    #[test]
    fn is_managed_handler_identifies_agentacle_commands() {
        let managed = json!({
            "type": "command",
            "command": "powershell -Command \"Invoke-RestMethod 'http://127.0.0.1:8788/_agentacle/codex-hook'\""
        });
        assert!(is_managed_handler(&managed));

        // Installed before the rename: still ours, so a sync replaces it.
        let legacy = json!({
            "type": "command",
            "command": "powershell -Command \"Invoke-RestMethod 'http://127.0.0.1:8788/_runtimedeck/codex-hook?token=t'\""
        });
        assert!(is_managed_handler(&legacy));

        let user_hook = json!({
            "type": "command",
            "command": "powershell -File my-hook.ps1"
        });
        assert!(!is_managed_handler(&user_hook));
    }

    #[test]
    fn hook_command_matches_the_platform_shell() {
        let endpoint = "http://127.0.0.1:8788/_agentacle/codex-hook?token=agt-x";
        let windows = build_command_for(endpoint, true);
        assert!(windows.starts_with("powershell "));
        assert!(windows.contains(endpoint));

        let unix = build_command_for(endpoint, false);
        assert!(unix.starts_with("curl "));
        assert!(unix.contains("--data-binary @-"));
        assert!(unix.contains(endpoint));
        assert!(unix.ends_with("|| true"));

        // Both stay recognisable as ours so they can be removed again.
        for command in [windows, unix] {
            assert!(is_managed_handler(
                &json!({"type": "command", "command": command})
            ));
        }
    }

    #[test]
    fn creates_hooks_json_when_missing() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("hooks.json");
        assert!(!path.exists());

        sync_at_path(
            &path,
            true,
            Some("http://127.0.0.1:8788/_agentacle/codex-hook"),
        )
        .unwrap();
        assert!(path.exists());
        let config = read_hooks_or_empty(&path).unwrap();
        assert!(config.pointer("/hooks/SessionStart").is_some());
    }

    #[test]
    fn accepts_and_preserves_utf8_bom() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("hooks.json");
        fs::write(
            &path,
            b"\xef\xbb\xbf{\"hooks\":{\"SessionStart\":[{\"hooks\":[{\"type\":\"command\",\"command\":\"keep.ps1\"}]}]}}",
        )
        .unwrap();

        sync_at_path(
            &path,
            true,
            Some("http://127.0.0.1:8788/_agentacle/codex-hook"),
        )
        .unwrap();
        assert!(fs::read(&path).unwrap().starts_with(b"\xef\xbb\xbf"));
        assert!(read_hooks_or_empty(&path)
            .unwrap()
            .pointer("/hooks/PreToolUse")
            .is_some());

        sync_at_path(&path, false, None).unwrap();
        let written = fs::read(&path).unwrap();
        assert!(written.starts_with(b"\xef\xbb\xbf"));
        assert!(read_hooks_or_empty(&path)
            .unwrap()
            .pointer("/hooks/PreToolUse")
            .is_none());
    }
}
