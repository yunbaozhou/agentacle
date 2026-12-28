//! Read providers out of a CC Switch installation so they can be imported
//! instead of re-entered.
//!
//! CC Switch keeps its providers in `~/.cc-switch/cc-switch.db`, one row per
//! (provider, app) with the app's native settings as JSON in
//! `settings_config`. Versions before the database kept the same settings in
//! `~/.cc-switch/config.json`. This module only reads: the database is
//! opened read-only and nothing in the CC Switch directory is ever written.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};
use serde_json::Value;

/// A CC Switch provider that maps onto an Agentacle provider instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CcSwitchProvider {
    /// CC Switch's provider id (unique per app).
    pub id: String,
    /// Agentacle agent this provider belongs to (`claude` or `codex`).
    pub agent_id: &'static str,
    pub name: String,
    pub base_url: String,
    pub api_key: String,
    /// Header the key is sent in.
    pub auth_header: &'static str,
    /// `true` when the endpoint speaks the Anthropic Messages API.
    pub anthropic_protocol: bool,
    /// Model names the provider was configured with, primary first.
    pub models: Vec<String>,
    /// Whether CC Switch has this provider selected for its app.
    pub is_current: bool,
}

/// Result of reading a CC Switch database.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CcSwitchProviders {
    pub importable: Vec<CcSwitchProvider>,
    /// Rows that cannot be imported: apps Agentacle does not manage, and
    /// providers with no endpoint or key (for example "official login").
    pub skipped: usize,
}

/// Every file a CC Switch installation may keep its providers in, most
/// likely first. `homes` is the user's home directory plus any other
/// directory CC Switch may have treated as home (it has followed `$HOME`
/// on Windows). Databases come before the older JSON files.
pub fn candidate_paths(homes: &[PathBuf]) -> Vec<PathBuf> {
    let in_each = |file: &str| {
        homes
            .iter()
            .map(|home| home.join(".cc-switch").join(file))
            .collect::<Vec<_>>()
    };
    let mut paths = in_each("cc-switch.db");
    paths.extend(in_each("config.json"));
    paths.dedup();
    paths
}

/// Read the first of `paths` that exists, returning which one it was.
/// `Ok(None)` means CC Switch keeps nothing in any of them.
pub fn read_first(paths: &[PathBuf]) -> Result<Option<(PathBuf, CcSwitchProviders)>, String> {
    for path in paths {
        if let Some(providers) = read_providers(path)? {
            return Ok(Some((path.clone(), providers)));
        }
    }
    Ok(None)
}

/// Providers from the JSON file CC Switch used before it had a database:
/// one object per app, each with a `providers` map and the `current` id.
fn read_legacy_config(file: &Path) -> Result<CcSwitchProviders, String> {
    let raw = std::fs::read_to_string(file)
        .map_err(|err| format!("cannot read the CC Switch config: {err}"))?;
    let config: Value = serde_json::from_str(raw.trim_start_matches('\u{feff}'))
        .map_err(|err| format!("unexpected CC Switch config layout: {err}"))?;
    let apps = config
        .as_object()
        .ok_or("unexpected CC Switch config layout: not an object")?;
    let mut providers = CcSwitchProviders::default();
    for (app_type, manager) in apps {
        let Some(entries) = manager.get("providers").and_then(Value::as_object) else {
            continue;
        };
        let current = manager.get("current").and_then(Value::as_str);
        for (id, entry) in entries {
            let name = entry
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let settings = entry
                .get("settingsConfig")
                .map(Value::to_string)
                .unwrap_or_default();
            match parse_provider(id, app_type, name, &settings, current == Some(id.as_str())) {
                Some(provider) => providers.importable.push(provider),
                None => providers.skipped += 1,
            }
        }
    }
    Ok(providers)
}

/// Read every provider in one CC Switch file (database or legacy JSON).
/// Returns `Ok(None)` when the file does not exist.
pub fn read_providers(database: &Path) -> Result<Option<CcSwitchProviders>, String> {
    if !database.is_file() {
        return Ok(None);
    }
    if database.extension().is_some_and(|ext| ext == "json") {
        return read_legacy_config(database).map(Some);
    }
    let connection = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|err| format!("cannot open the CC Switch database: {err}"))?;
    let mut statement = connection
        .prepare(
            "SELECT id, app_type, name, settings_config, is_current
             FROM providers ORDER BY app_type, sort_index, name",
        )
        .map_err(|err| format!("unexpected CC Switch database layout: {err}"))?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, bool>(4).unwrap_or(false),
            ))
        })
        .map_err(|err| format!("cannot read CC Switch providers: {err}"))?;

    let mut providers = CcSwitchProviders::default();
    for row in rows {
        let (id, app_type, name, settings, is_current) =
            row.map_err(|err| format!("cannot read CC Switch providers: {err}"))?;
        match parse_provider(&id, &app_type, &name, &settings, is_current) {
            Some(provider) => providers.importable.push(provider),
            None => providers.skipped += 1,
        }
    }
    Ok(Some(providers))
}

/// Turn one CC Switch row into a provider, or `None` if it has nothing to
/// import (unsupported app, no endpoint, no key).
pub fn parse_provider(
    id: &str,
    app_type: &str,
    name: &str,
    settings_config: &str,
    is_current: bool,
) -> Option<CcSwitchProvider> {
    let settings: Value = serde_json::from_str(settings_config).ok()?;
    let parsed = match app_type {
        "claude" => parse_claude(&settings),
        "codex" => parse_codex(&settings),
        _ => None,
    }?;
    let name = name.trim();
    (!name.is_empty()).then(|| CcSwitchProvider {
        id: id.to_string(),
        name: name.to_string(),
        is_current,
        ..parsed
    })
}

fn non_empty(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

/// Claude Code providers are an `env` map in Claude's own settings format.
fn parse_claude(settings: &Value) -> Option<CcSwitchProvider> {
    let env = settings.get("env")?;
    let base_url = non_empty(env.get("ANTHROPIC_BASE_URL"))?;
    // Claude Code sends ANTHROPIC_AUTH_TOKEN as a bearer token and
    // ANTHROPIC_API_KEY in `x-api-key`; keep whichever the provider used.
    let (api_key, auth_header) = match non_empty(env.get("ANTHROPIC_AUTH_TOKEN")) {
        Some(token) => (token, "Authorization"),
        None => (non_empty(env.get("ANTHROPIC_API_KEY"))?, "x-api-key"),
    };
    let mut models = Vec::new();
    for key in [
        "ANTHROPIC_MODEL",
        "ANTHROPIC_DEFAULT_SONNET_MODEL",
        "ANTHROPIC_DEFAULT_OPUS_MODEL",
        "ANTHROPIC_DEFAULT_HAIKU_MODEL",
        "ANTHROPIC_SMALL_FAST_MODEL",
    ] {
        if let Some(model) = non_empty(env.get(key)) {
            if !models.contains(&model) {
                models.push(model);
            }
        }
    }
    Some(CcSwitchProvider {
        id: String::new(),
        agent_id: "claude",
        name: String::new(),
        base_url,
        api_key,
        auth_header,
        anthropic_protocol: true,
        models,
        is_current: false,
    })
}

/// Codex providers are an `auth` object plus the text of `config.toml`.
fn parse_codex(settings: &Value) -> Option<CcSwitchProvider> {
    let api_key = non_empty(settings.pointer("/auth/OPENAI_API_KEY"))?;
    let config: toml::Value = settings.get("config")?.as_str()?.parse().ok()?;
    // The active provider's section wins; a top-level key is the fallback.
    let active = |key: &str| {
        config
            .get("model_provider")
            .and_then(toml::Value::as_str)
            .and_then(|provider| {
                config
                    .get("model_providers")?
                    .get(provider)?
                    .get(key)?
                    .as_str()
            })
            .or_else(|| config.get(key)?.as_str())
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string)
    };
    let base_url = active("base_url")?;
    Some(CcSwitchProvider {
        id: String::new(),
        agent_id: "codex",
        name: String::new(),
        base_url,
        api_key,
        auth_header: "Authorization",
        anthropic_protocol: false,
        models: active("model").into_iter().collect(),
        is_current: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn claude_settings() -> String {
        json!({"env": {
            "ANTHROPIC_BASE_URL": "https://api.deepseek.com/anthropic",
            "ANTHROPIC_AUTH_TOKEN": "sk-deepseek",
            "ANTHROPIC_MODEL": "deepseek-chat",
            "ANTHROPIC_DEFAULT_HAIKU_MODEL": "deepseek-chat",
            "ANTHROPIC_DEFAULT_OPUS_MODEL": "deepseek-reasoner"
        }})
        .to_string()
    }

    fn codex_settings() -> String {
        json!({
            "auth": {"OPENAI_API_KEY": "sk-relay"},
            "config": "model_provider = \"relay\"\nmodel = \"gpt-5.1-codex\"\n\n[model_providers.relay]\nname = \"relay\"\nbase_url = \"https://relay.example/v1\"\nwire_api = \"responses\"\n\n[model_providers.unused]\nbase_url = \"https://unused.example/v1\"\n"
        })
        .to_string()
    }

    #[test]
    fn claude_provider_keeps_its_endpoint_key_carrier_and_models() {
        let provider =
            parse_provider("p1", "claude", " DeepSeek ", &claude_settings(), true).unwrap();
        assert_eq!(provider.agent_id, "claude");
        assert_eq!(provider.name, "DeepSeek");
        assert_eq!(provider.base_url, "https://api.deepseek.com/anthropic");
        assert_eq!(provider.api_key, "sk-deepseek");
        assert_eq!(provider.auth_header, "Authorization");
        assert!(provider.anthropic_protocol && provider.is_current);
        // Deduplicated, primary model first.
        assert_eq!(provider.models, ["deepseek-chat", "deepseek-reasoner"]);

        let api_key_style = json!({"env": {
            "ANTHROPIC_BASE_URL": "https://gw.example",
            "ANTHROPIC_AUTH_TOKEN": "",
            "ANTHROPIC_API_KEY": "sk-x"
        }})
        .to_string();
        let provider = parse_provider("p2", "claude", "Gateway", &api_key_style, false).unwrap();
        assert_eq!(
            (provider.api_key.as_str(), provider.auth_header),
            ("sk-x", "x-api-key")
        );
        assert!(provider.models.is_empty());
    }

    #[test]
    fn codex_provider_reads_the_active_section_of_its_toml() {
        let provider = parse_provider("c1", "codex", "Relay", &codex_settings(), false).unwrap();
        assert_eq!(provider.agent_id, "codex");
        assert_eq!(provider.base_url, "https://relay.example/v1");
        assert_eq!(provider.api_key, "sk-relay");
        assert!(!provider.anthropic_protocol);
        assert_eq!(provider.models, ["gpt-5.1-codex"]);
    }

    #[test]
    fn rows_without_an_endpoint_or_key_or_for_other_apps_are_not_importable() {
        // Official login: no endpoint, no key.
        assert!(parse_provider("o", "claude", "Claude Official", r#"{"env":{}}"#, true).is_none());
        // Endpoint but no key.
        let keyless = json!({"env": {"ANTHROPIC_BASE_URL": "https://gw.example"}}).to_string();
        assert!(parse_provider("k", "claude", "Keyless", &keyless, false).is_none());
        // An app Agentacle does not manage, and malformed settings.
        assert!(parse_provider("g", "gemini", "Gemini", &claude_settings(), false).is_none());
        assert!(parse_provider("b", "claude", "Broken", "not json", false).is_none());
        assert!(parse_provider("n", "claude", "  ", &claude_settings(), false).is_none());
    }

    #[test]
    fn reads_a_cc_switch_database_without_modifying_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cc-switch.db");
        assert_eq!(read_providers(&path).unwrap(), None);

        // The columns CC Switch creates (database/schema.rs).
        let connection = Connection::open(&path).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE providers (
                    id TEXT NOT NULL, app_type TEXT NOT NULL, name TEXT NOT NULL,
                    settings_config TEXT NOT NULL, website_url TEXT, category TEXT,
                    created_at INTEGER, sort_index INTEGER, notes TEXT, icon TEXT,
                    icon_color TEXT, meta TEXT NOT NULL DEFAULT '{}',
                    is_current BOOLEAN NOT NULL DEFAULT 0,
                    in_failover_queue BOOLEAN NOT NULL DEFAULT 0,
                    PRIMARY KEY (id, app_type));",
            )
            .unwrap();
        for (id, app, name, settings, current) in [
            ("p1", "claude", "DeepSeek", claude_settings(), 1),
            (
                "p0",
                "claude",
                "Claude Official",
                r#"{"env":{}}"#.to_string(),
                0,
            ),
            ("c1", "codex", "Relay", codex_settings(), 1),
            ("g1", "gemini", "Google", r#"{"env":{}}"#.to_string(), 1),
        ] {
            connection
                .execute(
                    "INSERT INTO providers (id, app_type, name, settings_config, is_current)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    rusqlite::params![id, app, name, settings, current],
                )
                .unwrap();
        }
        drop(connection);
        let before = std::fs::read(&path).unwrap();

        let providers = read_providers(&path).unwrap().unwrap();
        let names: Vec<_> = providers
            .importable
            .iter()
            .map(|provider| {
                (
                    provider.agent_id,
                    provider.name.as_str(),
                    provider.is_current,
                )
            })
            .collect();
        assert_eq!(
            names,
            [("claude", "DeepSeek", true), ("codex", "Relay", true)]
        );
        assert_eq!(providers.skipped, 2);
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn reads_the_json_config_of_versions_without_a_database() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join(".cc-switch");
        std::fs::create_dir_all(&dir).unwrap();
        let claude: Value = serde_json::from_str(&claude_settings()).unwrap();
        let config = serde_json::json!({
            "version": 2,
            "claude": {
                "current": "p1",
                "providers": {
                    "p1": {"id": "p1", "name": "DeepSeek", "settingsConfig": claude},
                    "p2": {"id": "p2", "name": "Official", "settingsConfig": {"env": {}}}
                }
            },
            "gemini": {"current": "", "providers": {"g": {"name": "G", "settingsConfig": {}}}},
            "mcp": {"claude": {"servers": {}}}
        });
        std::fs::write(dir.join("config.json"), config.to_string()).unwrap();

        let paths = candidate_paths(&[home.path().to_path_buf()]);
        // The database is looked for first and is not there.
        assert!(paths[0].ends_with("cc-switch.db"));
        let (found, providers) = read_first(&paths).unwrap().unwrap();
        assert!(found.ends_with("config.json"));
        assert_eq!(providers.importable.len(), 1);
        assert_eq!(providers.importable[0].name, "DeepSeek");
        assert!(providers.importable[0].is_current);
        // The official login and the app Agentacle does not manage.
        assert_eq!(providers.skipped, 2);
    }

    #[test]
    fn nothing_is_found_when_cc_switch_is_not_installed() {
        let home = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let paths = candidate_paths(&[home.path().to_path_buf(), other.path().to_path_buf()]);
        assert_eq!(paths.len(), 4);
        assert_eq!(read_first(&paths).unwrap(), None);
    }

    #[test]
    fn a_database_that_is_not_cc_switch_is_reported_not_guessed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cc-switch.db");
        Connection::open(&path)
            .unwrap()
            .execute_batch("CREATE TABLE other (x TEXT);")
            .unwrap();
        assert!(read_providers(&path).unwrap_err().contains("layout"));
    }
}
