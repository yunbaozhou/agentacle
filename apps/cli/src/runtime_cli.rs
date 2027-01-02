//! V2 CLI: runtime management + the `agt claude` launcher.
//!
//! `agt claude [-- <args>]` starts a loopback Gateway, points the
//! official Claude CLI at it via `ANTHROPIC_BASE_URL`, and runs Claude as a child
//! process. The Gateway injects the real provider key + model, so the user never
//! touches BaseURL / env / config themselves.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::launch::{control_only_gateway, AgentCommand, SessionInfo, SessionLink};
use agentacle_core::options::RuntimeOptions;
use agentacle_core::{
    NewRequestLog, ProtocolType, ProviderStore, Result as CoreResult, Runtime, RuntimeStore,
    SecretStore, TokenUsage,
};
use agentacle_gateway::{
    Gateway, GuardrailPolicy, RequestLogSink, RequestOutcome, RuntimeResolver, RuntimeTarget,
    TargetProtocol, UsageSource,
};
use agentacle_secret_store::ResilientSecretStore;
use agentacle_store::SqliteStore;
use anyhow::{anyhow, Context, Result};
use unicode_width::UnicodeWidthStr;

#[derive(Debug, serde::Deserialize)]
#[serde(default)]
#[serde(rename_all = "camelCase")]
struct CodexCompatStateForRestore {
    enabled: bool,
    auth_json_path: PathBuf,
    config_toml_path: PathBuf,
    previous_auth_json_existed: bool,
    previous_auth_values: BTreeMap<String, Option<serde_json::Value>>,
    previous_config_toml_existed: bool,
    previous_model_provider: Option<String>,
    previous_provider_section: Option<toml::Value>,
    managed_session_provider: Option<toml::Value>,
    previous_model: Option<Option<String>>,
}

impl Default for CodexCompatStateForRestore {
    fn default() -> Self {
        Self {
            enabled: false,
            auth_json_path: default_codex_auth_json_path(),
            config_toml_path: default_codex_config_toml_path(),
            previous_auth_json_existed: false,
            previous_auth_values: BTreeMap::new(),
            previous_config_toml_existed: false,
            previous_model_provider: None,
            previous_provider_section: None,
            managed_session_provider: None,
            previous_model: Some(None),
        }
    }
}

const CLAUDE_AGENT_ID: &str = "claude";
const CLAUDE_AGENT_NAME: &str = "Claude Code";
const CLAUDE_AGENT_COMMAND: &str = "claude";
const CODEX_AGENT_ID: &str = "codex";
const CODEX_AGENT_NAME: &str = "Codex CLI";
const CODEX_AGENT_COMMAND: &str = "codex";
const GEMINI_AGENT_ID: &str = "gemini";
const GEMINI_AGENT_NAME: &str = "Gemini CLI";
const GEMINI_AGENT_COMMAND: &str = "gemini";

/// Claude's per-tier model override env vars, keyed by the role name stored in
/// `Runtime::role_models`. Claude Code reads each of these to pick the model for
/// a given tier; injecting different values here is what makes the four-role
/// mapping actually take effect. Future agents (Codex/Gemini) get their own
/// table 鈥?the role set is intentionally per-agent.
const CLAUDE_ROLES: &[(&str, &str)] = &[
    ("sonnet", "ANTHROPIC_DEFAULT_SONNET_MODEL"),
    ("opus", "ANTHROPIC_DEFAULT_OPUS_MODEL"),
    ("haiku", "ANTHROPIC_DEFAULT_HAIKU_MODEL"),
    ("fable", "ANTHROPIC_DEFAULT_FABLE_MODEL"),
];

/// The role whose model also drives `ANTHROPIC_MODEL` (the primary selection)
/// and the single-model gateway fallback.
const PRIMARY_ROLE: &str = "sonnet";
const CODEX_PRIMARY_ROLE: &str = "default";
const GEMINI_PRIMARY_ROLE: &str = "default";

type Store = SqliteStore<ResilientSecretStore>;

fn preferences_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Ok(explicit) = std::env::var("AGENTACLE_PREFERENCES_PATH") {
        let path = PathBuf::from(explicit);
        if !path.as_os_str().is_empty() {
            paths.push(path);
        }
    }
    if let Some(base) = dirs::data_dir() {
        paths.push(base.join("Agentacle").join("preferences.json"));
        // Read-only fallbacks for an install that has not been migrated yet.
        paths.push(base.join("RuntimeDeck").join("preferences.json"));
        paths.push(base.join("AgentHub").join("preferences.json"));
    }
    paths
}

/// The desktop app's preferences, if it has written any.
pub(crate) fn preferences_json() -> Option<serde_json::Value> {
    preferences_paths()
        .into_iter()
        .find_map(|path| std::fs::read_to_string(path).ok())
        .and_then(|raw| serde_json::from_str(&raw).ok())
}

/// Runtime options from the desktop app's preferences (defaults if absent).
pub(crate) fn runtime_options() -> RuntimeOptions {
    preferences_json()
        .map(|json| RuntimeOptions::from_preferences(&json))
        .unwrap_or_default()
}

/// Apply the user's privacy and guardrail settings to a session gateway.
fn configure_gateway(gateway: Gateway) -> Gateway {
    gateway
        .record_prompt_text(runtime_options().record_prompt_text)
        // Limits are re-read while the session runs, so tightening or
        // lifting one in the app takes effect without restarting the agent.
        .policy(Arc::new(GuardrailPolicy::live(
            || runtime_options().guardrails,
            StoreUsage,
        )))
}

/// Guardrail accounting against the shared request log.
struct StoreUsage;

impl UsageSource for StoreUsage {
    fn tokens_since(
        &self,
        since: chrono::DateTime<chrono::Utc>,
        project_id: Option<&str>,
    ) -> Option<i64> {
        cached_store().ok()?.tokens_since(since, project_id).ok()
    }
}

fn agent_uses_agentacle(agent_id: &str) -> bool {
    preferences_paths()
        .into_iter()
        .find_map(|path| std::fs::read_to_string(path).ok())
        .map(|raw| agent_uses_agentacle_from_json(agent_id, &raw))
        .unwrap_or(true)
}

fn agent_uses_agentacle_from_json(agent_id: &str, raw: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(raw)
        .ok()
        .and_then(|json| {
            json.get("agentLaunchModes")
                .and_then(|modes| modes.get(agent_id))
                .and_then(|mode| mode.as_str())
                .map(|mode| mode != "official")
        })
        .unwrap_or(true)
}

fn db_path() -> CoreResult<PathBuf> {
    let base = dirs::data_dir()
        .ok_or_else(|| agentacle_core::AgentacleError::Io("data dir not found".into()))?;
    Ok(base.join("Agentacle").join("agentacle_v2.sqlite3"))
}

/// Carry over data left by an earlier name of the product (RuntimeDeck,
/// AgentHub). Shared with the desktop app; see `agentacle_core::legacy`.
pub fn migrate_legacy_data() {
    agentacle_core::legacy::migrate(&agentacle_core::legacy::Roots {
        data_dir: dirs::data_dir(),
        data_local_dir: dirs::data_local_dir(),
        home_dir: dirs::home_dir(),
    });
}

pub fn open_store() -> Result<Store> {
    migrate_legacy_data();
    let secret = ResilientSecretStore::with_defaults().map_err(|e| anyhow!("secret store: {e}"))?;
    SqliteStore::open(&db_path().map_err(|e| anyhow!(e))?, secret)
        .map_err(|e| anyhow!("open store: {e}"))
}

/// Cached store for the gateway resolver hot path. Avoids re-running migrations
/// and re-opening a SQLite connection on every gateway request.
fn cached_store() -> Result<Store> {
    static STORE: std::sync::OnceLock<Store> = std::sync::OnceLock::new();
    if let Some(s) = STORE.get() {
        return Ok(s.clone());
    }
    let store = open_store()?;
    let _ = STORE.set(store.clone());
    Ok(store)
}

/// `agt claude list` 鈥?list runtimes for the agent, marking the default.
///
/// Renders an aligned table with the runtime name, the human-readable provider
/// name, and the primary (sonnet) model. Claude runtimes may map each tier
/// (sonnet/opus/haiku/fable) to a different model; the table shows the primary
/// model and appends `+N` when extra per-role overrides are configured, so a
/// bare name never hides a non-trivial mapping.
pub async fn list_runtimes() -> Result<()> {
    list_agent_runtimes(CLAUDE_AGENT_ID, PRIMARY_ROLE).await
}

pub async fn list_codex_runtimes() -> Result<()> {
    list_agent_runtimes(CODEX_AGENT_ID, CODEX_PRIMARY_ROLE).await
}

pub async fn list_gemini_runtimes() -> Result<()> {
    list_agent_runtimes(GEMINI_AGENT_ID, GEMINI_PRIMARY_ROLE).await
}

async fn list_agent_runtimes(agent_id: &str, primary_role: &str) -> Result<()> {
    if !agent_uses_agentacle(agent_id) {
        prepare_official_direct(agent_id)?;
        print_official_direct_info(agent_id);
        return Ok(());
    }
    let store = open_store()?;
    let runtimes = selectable_agent_runtimes(&store, agent_id).await?;
    if runtimes.is_empty() {
        println!("No runtimes configured. Open Agentacle to create one.");
        return Ok(());
    }
    let rows = resolve_runtime_rows(&store, &runtimes, primary_role).await;
    // `list` is non-interactive, but we still number the rows so the user can
    // cross-reference a runtime by its index with `pick`/`set`'s arrow picker.
    print_runtime_table(&rows, true);
    Ok(())
}

/// One row of resolved runtime display data: default marker, runtime name,
/// human-readable provider name, and the primary model cell. Built from bare
/// `Runtime` records + store lookups by [`resolve_runtime_rows`].
struct RuntimeRow {
    marker: String,
    name: String,
    provider: String,
    model: String,
}

/// Resolve each runtime into display rows. The provider name comes from
/// `ProviderInstance::name`; the model cell is the primary (sonnet) tier's
/// model with a `+N` hint when extra per-role overrides are configured, so a
/// bare name never hides a non-trivial tier mapping. Lookups degrade to "?"
/// rather than aborting the whole listing on a dangling FK.
async fn resolve_runtime_rows(
    store: &Store,
    runtimes: &[Runtime],
    primary_role: &str,
) -> Vec<RuntimeRow> {
    let mut rows: Vec<RuntimeRow> = Vec::with_capacity(runtimes.len());
    for r in runtimes {
        let marker = if r.is_default { "*" } else { " " };

        let provider = store
            .get_instance(&r.provider_instance_id)
            .await
            .ok()
            .map(|inst| inst.name)
            .unwrap_or_else(|| "?".to_string());

        // The single-model fallback, used when no per-role override is set.
        let fallback_model = match &r.model_id {
            Some(mid) => store
                .get_model(mid)
                .await
                .ok()
                .map(|m| m.model_name)
                .unwrap_or_else(|| "?".to_string()),
            None => "?".to_string(),
        };

        let primary_model = r
            .role_models
            .get(primary_role)
            .map(|v| v.trim())
            .filter(|v| !v.is_empty())
            .map(|v| v.to_string())
            .unwrap_or_else(|| fallback_model.clone());

        // Count the extra tiers (beyond primary) that carry a non-empty
        // override, so a `+N` hint can flag non-trivial mappings.
        let extra_roles = r
            .role_models
            .iter()
            .filter(|(role, v)| {
                !agentacle_gateway::is_route(role)
                    && role.as_str() != primary_role
                    && !v.trim().is_empty()
            })
            .count();
        let model = if extra_roles > 0 {
            format!("{primary_model} +{extra_roles}")
        } else {
            primary_model
        };

        rows.push(RuntimeRow {
            marker: marker.to_string(),
            name: r.name.clone(),
            provider,
            model,
        });
    }
    rows
}

/// Display width of a string in terminal columns. Counts CJK / wide
/// characters as 2 columns (what `chars().count()` gets wrong, causing
/// column misalignment when runtime/provider names contain non-ASCII).
fn disp_width(s: &str) -> usize {
    s.width()
}

fn pad(s: &str, w: usize) -> String {
    let display = disp_width(s);
    if display >= w {
        s.to_string()
    } else {
        format!("{s}{}", " ".repeat(w - display))
    }
}

fn header_cells(numbered: bool) -> Vec<String> {
    if numbered {
        vec![
            "#".into(),
            String::new(),
            "NAME".into(),
            "PROVIDER".into(),
            "MODEL".into(),
        ]
    } else {
        vec![
            String::new(),
            "NAME".into(),
            "PROVIDER".into(),
            "MODEL".into(),
        ]
    }
}

fn row_cells(r: &RuntimeRow, index: usize, numbered: bool) -> Vec<String> {
    if numbered {
        vec![
            (index + 1).to_string(),
            r.marker.clone(),
            r.name.clone(),
            r.provider.clone(),
            r.model.clone(),
        ]
    } else {
        vec![
            r.marker.clone(),
            r.name.clone(),
            r.provider.clone(),
            r.model.clone(),
        ]
    }
}

/// Column widths sized to the widest cell in each column. When `numbered` is
/// set, a leading `#` index column is included (used by the interactive
/// `pick`/`set` pickers so the user selects by number).
fn col_widths(rows: &[RuntimeRow], numbered: bool) -> Vec<usize> {
    let mut widths = header_cells(numbered)
        .iter()
        .map(|h| disp_width(h))
        .collect::<Vec<_>>();
    for (i, r) in rows.iter().enumerate() {
        for (c, cell) in row_cells(r, i, numbered).iter().enumerate() {
            widths[c] = widths[c].max(disp_width(cell));
        }
    }
    widths
}

fn render_line(cells: &[String], widths: &[usize]) -> String {
    let mut s = String::new();
    for (c, (cell, w)) in cells.iter().zip(widths.iter()).enumerate() {
        if c > 0 {
            s.push_str("  ");
        }
        s.push_str(&pad(cell, *w));
    }
    s.trim_end().to_string()
}

fn sep_line(widths: &[usize]) -> String {
    let mut s = String::new();
    for (c, w) in widths.iter().enumerate() {
        if c > 0 {
            s.push_str("  ");
        }
        s.push_str(&"-".repeat(*w));
    }
    s
}

/// Print the runtime table. When `numbered` is true, each row is prefixed with
/// its 1-based index — used by interactive pickers that then ask for a number.
fn print_runtime_table(rows: &[RuntimeRow], numbered: bool) {
    let widths = col_widths(rows, numbered);
    println!("{}", render_line(&header_cells(numbered), &widths));
    println!("{}", sep_line(&widths));
    for (i, r) in rows.iter().enumerate() {
        println!("{}", render_line(&row_cells(r, i, numbered), &widths));
    }
}

/// Interactive runtime picker rendered as an aligned, numbered list the user
/// navigates with the arrow keys (`inquire::Select`). Each option string is the
/// pre-aligned table row (index + marker + name + provider + model), so the
/// selection list stays column-aligned instead of relying on the picker's own
/// formatting. Returns the chosen 0-based index.
fn prompt_runtime_select(rows: &[RuntimeRow], prompt: &str) -> Result<usize> {
    let widths = col_widths(rows, true);
    println!("{}", render_line(&header_cells(true), &widths));
    println!("{}", sep_line(&widths));
    let options: Vec<String> = rows
        .iter()
        .enumerate()
        .map(|(i, r)| render_line(&row_cells(r, i, true), &widths))
        .collect();
    let ans = inquire::Select::new(prompt, options.clone())
        .with_help_message("↑↓ 移动, Enter 确认")
        .prompt()
        .context("selection cancelled")?;
    options
        .iter()
        .position(|o| *o == ans)
        .ok_or_else(|| anyhow!("selected runtime no longer matches a row"))
}

/// `agt claude pick [name]` 鈥?temporarily select a runtime for the next
/// `agt claude` invocation. Does NOT launch Claude.
///
/// Because a child process cannot modify the parent shell's environment, the
/// chosen runtime ID is persisted to a temp file (`~/.agentacle/.pick_runtime`).
/// `launch_claude()` reads and deletes this file on its next invocation.
pub async fn pick_runtime(name: Option<String>) -> Result<()> {
    pick_agent_runtime(CLAUDE_AGENT_ID, PRIMARY_ROLE, name).await
}

pub async fn pick_codex_runtime(name: Option<String>) -> Result<()> {
    pick_agent_runtime(CODEX_AGENT_ID, CODEX_PRIMARY_ROLE, name).await
}

pub async fn pick_gemini_runtime(name: Option<String>) -> Result<()> {
    pick_agent_runtime(GEMINI_AGENT_ID, GEMINI_PRIMARY_ROLE, name).await
}

async fn pick_agent_runtime(
    agent_id: &str,
    primary_role: &str,
    name: Option<String>,
) -> Result<()> {
    if !agent_uses_agentacle(agent_id) {
        prepare_official_direct(agent_id)?;
        print_official_direct_info(agent_id);
        println!(
            "Agentacle takeover is off for this agent, so there is no Agentacle provider to pick."
        );
        return Ok(());
    }
    let store = open_store()?;
    let runtimes = selectable_agent_runtimes(&store, agent_id).await?;
    if runtimes.is_empty() {
        println!("No runtimes configured. Open Agentacle to create one.");
        return Ok(());
    }
    let rows = resolve_runtime_rows(&store, &runtimes, primary_role).await;
    let chosen = match name {
        Some(ref n) => match runtimes.iter().position(|r| r.name.eq_ignore_ascii_case(n)) {
            Some(i) => runtimes[i].clone(),
            None => {
                println!("Runtime '{}' not found. Available runtimes:", n);
                print_runtime_table(&rows, true);
                return Err(anyhow!("runtime '{}' not found", n));
            }
        },
        None => {
            let i = prompt_runtime_select(&rows, "Pick a runtime (this session only):")?;
            runtimes[i].clone()
        }
    };
    // Write the chosen runtime ID to a temp file so the next wrapper launch
    // can pick it up.
    let pick_file = agent_pick_runtime_file(agent_id);
    if let Some(parent) = pick_file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::write(&pick_file, &chosen.id)
        .map_err(|e| anyhow!("failed to write temp runtime file: {e}"))?;

    println!(
        "Picked runtime for this session: {} (next `agt {agent_id}` will use it)",
        chosen.name
    );
    Ok(())
}

fn agent_pick_runtime_file(agent_id: &str) -> PathBuf {
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".into());
    PathBuf::from(home)
        .join(".agentacle")
        .join(format!(".pick_runtime_{agent_id}"))
}

/// `agt claude set [name]` 鈥?persistently set the default runtime.
/// If no name given, shows interactive picker. Writes to the database.
pub async fn set_default_runtime(name: Option<String>) -> Result<()> {
    set_agent_default_runtime(CLAUDE_AGENT_ID, PRIMARY_ROLE, name).await
}

pub async fn set_codex_default_runtime(name: Option<String>) -> Result<()> {
    set_agent_default_runtime(CODEX_AGENT_ID, CODEX_PRIMARY_ROLE, name).await
}

pub async fn set_gemini_default_runtime(name: Option<String>) -> Result<()> {
    set_agent_default_runtime(GEMINI_AGENT_ID, GEMINI_PRIMARY_ROLE, name).await
}

async fn set_agent_default_runtime(
    agent_id: &str,
    primary_role: &str,
    name: Option<String>,
) -> Result<()> {
    if !agent_uses_agentacle(agent_id) {
        prepare_official_direct(agent_id)?;
        print_official_direct_info(agent_id);
        println!("Agentacle takeover is off for this agent, so the official CLI keeps its own default model.");
        return Ok(());
    }
    let store = open_store()?;
    let runtimes = selectable_agent_runtimes(&store, agent_id).await?;
    if runtimes.is_empty() {
        println!("No runtimes configured. Open Agentacle to create one.");
        return Ok(());
    }
    let rows = resolve_runtime_rows(&store, &runtimes, primary_role).await;
    let chosen = match name {
        Some(ref n) => match runtimes.iter().position(|r| r.name.eq_ignore_ascii_case(n)) {
            Some(i) => runtimes[i].clone(),
            None => {
                println!("Runtime '{}' not found. Available runtimes:", n);
                print_runtime_table(&rows, true);
                return Err(anyhow!("runtime '{}' not found", n));
            }
        },
        None => {
            let i = prompt_runtime_select(&rows, "Set default runtime:")?;
            runtimes[i].clone()
        }
    };
    store
        .set_default_runtime(&chosen.id)
        .await
        .map_err(|e| anyhow!(e))?;
    println!("Default runtime set to: {}", chosen.name);
    Ok(())
}

async fn selectable_agent_runtimes(store: &Store, agent_id: &str) -> Result<Vec<Runtime>> {
    let runtimes = store
        .list_runtimes(agent_id)
        .await
        .map_err(|e| anyhow!(e))?;
    let mut filtered = Vec::with_capacity(runtimes.len());
    for runtime in runtimes {
        if runtime.agent_id != agent_id || !runtime.enabled {
            continue;
        }
        let Ok(instance) = store.get_instance(&runtime.provider_instance_id).await else {
            continue;
        };
        if !instance.serves_agent(agent_id) || !instance.enabled {
            continue;
        }
        if let Some(model_id) = runtime.model_id.as_deref() {
            let Ok(model) = store.get_model(model_id).await else {
                continue;
            };
            if model.provider_instance_id != runtime.provider_instance_id || !model.enabled {
                continue;
            }
        }
        filtered.push(runtime);
    }
    Ok(filtered)
}

/// `agt claude [-- <args>]` 鈥?launch the official Claude CLI through
/// the local Gateway using the default runtime.
///
/// If a prior `agt claude pick` wrote a temp runtime ID, that runtime is used
/// (and the temp file is deleted after reading 鈥?one-shot semantics).
fn print_official_direct_info(agent_id: &str) {
    let (agent_name, command_name) = agent_meta(agent_id);
    println!("{agent_name} takeover is off.");
    println!("Agentacle will not inject a provider, API key, base URL, or model.");
    match official_model_summary(agent_id) {
        Some(summary) => println!("{summary}"),
        None => {
            println!("Official model: managed by the official `{command_name}` CLI configuration.")
        }
    }
}

fn prepare_official_direct(agent_id: &str) -> Result<()> {
    if agent_id == CODEX_AGENT_ID {
        restore_codex_plugin_compat_if_managed()?;
    }
    Ok(())
}

fn agent_meta(agent_id: &str) -> (&'static str, &str) {
    match agent_id {
        CLAUDE_AGENT_ID => (CLAUDE_AGENT_NAME, CLAUDE_AGENT_COMMAND),
        CODEX_AGENT_ID => (CODEX_AGENT_NAME, CODEX_AGENT_COMMAND),
        GEMINI_AGENT_ID => (GEMINI_AGENT_NAME, GEMINI_AGENT_COMMAND),
        _ => ("Agent", agent_id),
    }
}

fn official_model_summary(agent_id: &str) -> Option<String> {
    match agent_id {
        CODEX_AGENT_ID => codex_official_model_summary(),
        CLAUDE_AGENT_ID => std::env::var("ANTHROPIC_MODEL")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(|model| format!("Official model: {model}")),
        GEMINI_AGENT_ID => std::env::var("GEMINI_MODEL")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(|model| format!("Official model: {model}")),
        _ => None,
    }
}

fn codex_official_model_summary() -> Option<String> {
    let path = codex_official_config_path()?;
    let raw = std::fs::read_to_string(path).ok()?;
    let model = simple_toml_string_value(&raw, "model");
    let provider = simple_toml_string_value(&raw, "model_provider");
    match (model, provider) {
        (Some(model), Some(provider)) => Some(format!(
            "Official model: {model}\nOfficial provider: {provider}"
        )),
        (Some(model), None) => Some(format!("Official model: {model}")),
        (None, Some(provider)) => Some(format!("Official provider: {provider}")),
        (None, None) => None,
    }
}

fn codex_official_config_path() -> Option<PathBuf> {
    if let Ok(home) = std::env::var("CODEX_HOME") {
        let path = PathBuf::from(home);
        if !path.as_os_str().is_empty() {
            return Some(path.join("config.toml"));
        }
    }
    if let Ok(home) = std::env::var("USERPROFILE") {
        let path = PathBuf::from(home);
        if !path.as_os_str().is_empty() {
            return Some(path.join(".codex").join("config.toml"));
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let path = PathBuf::from(home);
        if !path.as_os_str().is_empty() {
            return Some(path.join(".codex").join("config.toml"));
        }
    }
    dirs::home_dir().map(|home| home.join(".codex").join("config.toml"))
}

fn simple_toml_string_value(raw: &str, key: &str) -> Option<String> {
    for line in raw.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.starts_with('[') {
            break;
        }
        let Some((left, right)) = line.split_once('=') else {
            continue;
        };
        if left.trim() != key {
            continue;
        }
        return parse_toml_string_literal(right.trim());
    }
    None
}

fn parse_toml_string_literal(value: &str) -> Option<String> {
    let value = value.trim();
    if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
        let inner = &value[1..value.len() - 1];
        return Some(
            inner
                .replace("\\\"", "\"")
                .replace("\\\\", "\\")
                .replace("\\n", "\n")
                .replace("\\r", "\r")
                .replace("\\t", "\t"),
        );
    }
    (!value.is_empty()).then(|| value.to_string())
}

pub async fn launch_claude(verbose: bool, passthrough: Vec<String>) -> Result<()> {
    if !agent_uses_agentacle(CLAUDE_AGENT_ID) {
        return launch_official_direct(
            CLAUDE_AGENT_ID,
            CLAUDE_AGENT_NAME,
            CLAUDE_AGENT_COMMAND,
            verbose,
            passthrough,
        )
        .await;
    }
    let store = open_store()?;
    let runtimes = selectable_agent_runtimes(&store, CLAUDE_AGENT_ID).await?;
    if runtimes.is_empty() {
        return Err(anyhow!(
            "No runtimes configured. Open Agentacle to create one first."
        ));
    }

    // Check for a temp pick file first (written by `agt claude pick`).
    let runtime = select_launch_plan(&store, CLAUDE_AGENT_ID, &runtimes)?;

    launch_claude_with_runtime(runtime, verbose, passthrough).await
}

pub async fn launch_codex(verbose: bool, passthrough: Vec<String>) -> Result<()> {
    if !agent_uses_agentacle(CODEX_AGENT_ID) {
        return launch_official_direct(
            CODEX_AGENT_ID,
            CODEX_AGENT_NAME,
            CODEX_AGENT_COMMAND,
            verbose,
            passthrough,
        )
        .await;
    }
    let store = open_store()?;
    let runtimes = selectable_agent_runtimes(&store, CODEX_AGENT_ID).await?;
    if runtimes.is_empty() {
        return Err(anyhow!(
            "No Codex runtimes configured. Open Agentacle to create one first."
        ));
    }

    let runtime = select_launch_plan(&store, CODEX_AGENT_ID, &runtimes)?;

    launch_codex_with_runtime(runtime, verbose, passthrough).await
}

pub async fn launch_gemini(verbose: bool, passthrough: Vec<String>) -> Result<()> {
    if !agent_uses_agentacle(GEMINI_AGENT_ID) {
        return launch_official_direct(
            GEMINI_AGENT_ID,
            GEMINI_AGENT_NAME,
            GEMINI_AGENT_COMMAND,
            verbose,
            passthrough,
        )
        .await;
    }
    let store = open_store()?;
    let runtimes = selectable_agent_runtimes(&store, GEMINI_AGENT_ID).await?;
    if runtimes.is_empty() {
        return Err(anyhow!(
            "No Gemini runtimes configured. Open Agentacle to create one first."
        ));
    }

    let runtime = select_launch_plan(&store, GEMINI_AGENT_ID, &runtimes)?;

    launch_gemini_with_runtime(runtime, verbose, passthrough).await
}

/// Read the pick runtime temp file and delete it (one-shot read).
/// Returns `Some(runtime_id)` if the file existed and was readable.
fn select_launch_plan(store: &Store, agent: &str, plans: &[Runtime]) -> Result<Runtime> {
    let choice = if let Ok(id) = std::env::var("AGT_RUNTIME_ID") {
        Some(id)
    } else if let Some(id) = read_and_clear_agent_pick_file(agent) {
        Some(id)
    } else if let Some((project, _, _)) = current_project_context() {
        store.project_plan(&project, agent)?
    } else {
        None
    };
    // An unavailable pinned plan must not silently send a project to another provider.
    if let Some(id) = choice {
        return plans.iter().find(|p| p.id == id).cloned().ok_or_else(|| {
            anyhow!("Selected runtime unavailable. Update the project plan in Agentacle.")
        });
    }
    plans
        .iter()
        .find(|p| p.is_default)
        .or_else(|| plans.first())
        .cloned()
        .ok_or_else(|| anyhow!("No runtime available"))
}

fn read_and_clear_agent_pick_file(agent_id: &str) -> Option<String> {
    let path = agent_pick_runtime_file(agent_id);
    let id = std::fs::read_to_string(&path).ok()?;
    let id = id.trim().to_string();
    if id.is_empty() {
        return None;
    }
    let _ = std::fs::remove_file(&path);
    Some(id)
}

async fn launch_official_direct(
    agent_id: &str,
    agent_name: &str,
    command_name: &str,
    verbose: bool,
    passthrough: Vec<String>,
) -> Result<()> {
    let _ = read_and_clear_agent_pick_file(agent_id);
    prepare_official_direct(agent_id)?;
    if verbose {
        eprintln!(
            "[agt] {agent_name} launch mode is official direct; Agentacle injection is skipped"
        );
    }
    let resolved = agentacle_takeover::resolve_official(command_name);
    let path = resolved.as_ref().ok_or_else(|| {
        anyhow!("'{command_name}' not found on PATH. Install the official {agent_name} first.")
    })?;
    if verbose {
        eprintln!("[agt] launching official {agent_id}: {}", path.display());
    }
    let mut command = AgentCommand::new(path, &passthrough);
    for key in [
        "ANTHROPIC_BASE_URL",
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
        "ANTHROPIC_MODEL",
        "OPENAI_BASE_URL",
        "OPENAI_API_BASE",
        "OPENAI_API_KEY",
        "OPENAI_MODEL",
        "BASE_URL",
        "MODEL",
        "GEMINI_API_BASE",
        "GOOGLE_GEMINI_BASE_URL",
        "GEMINI_API_KEY",
        "GEMINI_MODEL",
    ] {
        command.env_remove(key);
    }

    // Nothing is proxied in this mode. A gateway is only started when the
    // terminal bridge is on, purely to serve the session control routes.
    let mut session = SessionLink::prepare(agent_id, &passthrough);
    // Only a bridged session needs an identity the session center can list.
    let terminal = session
        .is_bridged()
        .then(agentacle_core::terminal::TerminalSession::register);
    if let Some(terminal) = &terminal {
        let project = current_project_context();
        match session.secure(control_only_gateway()).serve(0).await {
            Ok((addr, _handle)) => session.publish(
                addr.port(),
                SessionInfo {
                    agent_id,
                    agent_name,
                    session_id: &terminal.id,
                    runtime_name: None,
                    project: project.as_ref(),
                },
            ),
            Err(err) => {
                if verbose {
                    eprintln!("[agt] session control unavailable: {err}");
                }
            }
        }
    }
    session
        .run(command_name, command)
        .await?
        .propagate(terminal)
}

fn restore_codex_plugin_compat_if_managed() -> Result<()> {
    let Some(state_path) = codex_plugin_compat_state_path() else {
        return Ok(());
    };
    if !state_path.exists() {
        return Ok(());
    }
    let raw = std::fs::read_to_string(&state_path)
        .with_context(|| format!("reading {}", state_path.display()))?;
    let state: CodexCompatStateForRestore =
        serde_json::from_str(&raw).context("parsing Codex plugin compatibility state")?;
    let auth_path = if state.auth_json_path.as_os_str().is_empty() {
        default_codex_auth_json_path()
    } else {
        state.auth_json_path.clone()
    };
    let config_path = if state.config_toml_path.as_os_str().is_empty() {
        default_codex_config_toml_path()
    } else {
        state.config_toml_path.clone()
    };
    if !state.enabled && !codex_config_looks_managed(&config_path) {
        return Ok(());
    }

    backup_codex_official_configs(&auth_path, &config_path)?;
    restore_codex_auth_json(&auth_path, &state)?;
    restore_codex_config_toml(&config_path, &state)?;

    let disabled = serde_json::json!({
        "enabled": false,
        "authJsonPath": auth_path,
        "configTomlPath": config_path,
        "previousAuthJsonExisted": state.previous_auth_json_existed,
        "previousAuthValues": state.previous_auth_values,
        "previousConfigTomlExisted": state.previous_config_toml_existed,
        "previousModelProvider": state.previous_model_provider,
        "previousProviderSection": state.previous_provider_section,
        "previousModel": state.previous_model,
        "lastSyncedAt": chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        "lastBackupPath": serde_json::Value::Null,
        "gatewayRequestCountBaseline": serde_json::Value::Null
    });
    if let Some(parent) = state_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&state_path, serde_json::to_vec_pretty(&disabled)?)?;
    Ok(())
}

fn codex_plugin_compat_state_path() -> Option<PathBuf> {
    dirs::data_dir().map(|base| base.join("Agentacle").join("codex-plugin-compat.json"))
}

fn default_codex_auth_json_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".codex")
        .join("auth.json")
}

fn default_codex_config_toml_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".codex")
        .join("config.toml")
}

fn codex_config_looks_managed(path: &Path) -> bool {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return false;
    };
    let Ok(config) = toml::from_str::<toml::Value>(&raw) else {
        return false;
    };
    let Some(root) = config.as_table() else {
        return false;
    };
    ["agentacle", "runtimedeck"].iter().any(|&provider| {
        root.get("model_provider").and_then(|v| v.as_str()) == Some(provider)
            || root
                .get("model_providers")
                .and_then(|v| v.get(provider))
                .is_some()
    })
}

fn backup_codex_official_configs(auth_path: &Path, config_path: &Path) -> Result<()> {
    let backup_root = dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".agentacle")
        .join("backups")
        .join("codex-plugin-compat-cli")
        .join(format!(
            "{}-{}",
            chrono::Utc::now().format("%Y%m%d%H%M%S%.3f"),
            std::process::id()
        ));
    std::fs::create_dir_all(&backup_root)?;
    backup_optional_file(auth_path, &backup_root.join("auth.json"))?;
    backup_optional_file(config_path, &backup_root.join("config.toml"))?;
    Ok(())
}

fn backup_optional_file(source: &Path, dest: &Path) -> Result<()> {
    if source.exists() {
        std::fs::copy(source, dest)
            .with_context(|| format!("backing up {} to {}", source.display(), dest.display()))?;
    } else {
        std::fs::write(dest.with_extension("missing"), b"missing")?;
    }
    Ok(())
}

fn restore_codex_auth_json(path: &Path, state: &CodexCompatStateForRestore) -> Result<()> {
    if !path.exists() && !state.previous_auth_json_existed {
        return Ok(());
    }
    let mut auth = if path.exists() {
        let raw = std::fs::read_to_string(path)?;
        if raw.trim().is_empty() {
            serde_json::Value::Object(Default::default())
        } else {
            serde_json::from_str(&raw)?
        }
    } else {
        serde_json::Value::Object(Default::default())
    };
    let root = auth
        .as_object_mut()
        .ok_or_else(|| anyhow!("Codex auth.json root must be an object"))?;
    for key in ["auth_mode", "OPENAI_API_KEY"] {
        match state.previous_auth_values.get(key) {
            Some(Some(value)) => {
                root.insert(key.to_string(), value.clone());
            }
            _ => {
                root.remove(key);
            }
        }
    }
    if !state.previous_auth_json_existed && root.is_empty() {
        let _ = std::fs::remove_file(path);
    } else {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, serde_json::to_vec_pretty(&auth)?)?;
    }
    Ok(())
}

fn restore_codex_config_toml(path: &Path, state: &CodexCompatStateForRestore) -> Result<()> {
    if !path.exists() && !state.previous_config_toml_existed {
        return Ok(());
    }
    let mut config = if path.exists() {
        let raw = std::fs::read_to_string(path)?;
        if raw.trim().is_empty() {
            toml::Value::Table(Default::default())
        } else {
            toml::from_str(&raw)?
        }
    } else {
        toml::Value::Table(Default::default())
    };
    let root = config
        .as_table_mut()
        .ok_or_else(|| anyhow!("Codex config.toml root must be a table"))?;
    let legacy = root.get("model_provider").and_then(|v| v.as_str()) == Some("runtimedeck");
    match &state.previous_model_provider {
        Some(provider) => {
            root.insert(
                "model_provider".to_string(),
                toml::Value::String(provider.clone()),
            );
        }
        None => {
            root.remove("model_provider");
        }
    }
    match &state.previous_model {
        Some(Some(model)) => {
            root.insert("model".to_string(), toml::Value::String(model.clone()));
        }
        _ => {
            root.remove("model");
        }
    }
    if let Some(providers) = root
        .get_mut("model_providers")
        .and_then(|v| v.as_table_mut())
    {
        // The official launcher may run before the desktop upgrade.
        let (provider, session) = if legacy {
            ("runtimedeck", "runtimedeck_gateway")
        } else {
            ("agentacle", "agentacle_gateway")
        };
        if let Some(managed) = &state.managed_session_provider {
            if providers.get(session) == Some(managed) {
                providers.remove(session);
            }
        }
        match &state.previous_provider_section {
            Some(section) => {
                providers.insert(provider.to_string(), section.clone());
            }
            None => {
                providers.remove(provider);
            }
        }
        if providers.is_empty() && state.previous_provider_section.is_none() {
            root.remove("model_providers");
        }
    }
    if !state.previous_config_toml_existed && root.is_empty() {
        let _ = std::fs::remove_file(path);
    } else {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, toml::to_string_pretty(&config)?)?;
    }
    Ok(())
}

// Apply only to the in-memory launch plan. The resolver reloads the plan on every request.
async fn apply_chat_model(store: &Store, runtime: &mut Runtime, id: &str) -> Result<()> {
    let model = store
        .get_model(id)
        .await
        .map_err(|_| anyhow!("Selected runtime unavailable"))?;
    override_chat_model(runtime, model)
}

fn override_chat_model(runtime: &mut Runtime, model: agentacle_core::Model) -> Result<()> {
    if !runtime.enabled
        || !model.enabled
        || model.provider_instance_id != runtime.provider_instance_id
        || model.model_name.trim().is_empty()
    {
        return Err(anyhow!("Selected runtime unavailable: invalid model"));
    }
    runtime.model_id = Some(model.id);
    runtime.role_models.clear();
    Ok(())
}

async fn launch_chat_model(store: &Store, runtime: &mut Runtime) -> Result<Option<String>> {
    let id = std::env::var("AGT_CHAT_MODEL_ID").ok();
    if let Some(id) = &id {
        apply_chat_model(store, runtime, id).await?;
    }
    Ok(id)
}

async fn launch_claude_with_runtime(
    mut runtime: Runtime,
    verbose: bool,
    passthrough: Vec<String>,
) -> Result<()> {
    let store = open_store()?;
    let chat_model = launch_chat_model(&store, &mut runtime).await?;

    let fallback_model = match &runtime.model_id {
        Some(mid) => {
            store
                .get_model(mid)
                .await
                .map_err(|e| anyhow!("resolve runtime model: {e}"))?
                .model_name
        }
        None => String::new(),
    };

    let role_model = |role: &str| -> String {
        runtime
            .role_models
            .get(role)
            .filter(|v| !v.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| fallback_model.clone())
    };
    let primary_model = role_model(PRIMARY_ROLE);

    // Resolve human-readable names once at launch for the log sink.
    let provider_name = store
        .get_instance(&runtime.provider_instance_id)
        .await
        .ok()
        .map(|inst| inst.name);
    let project = current_project_context();
    let terminal = agentacle_core::terminal::TerminalSession::register();

    let mut session = SessionLink::prepare(CLAUDE_AGENT_ID, &passthrough);
    let log_sink: Arc<dyn RequestLogSink> = Arc::new(CliLogSink {
        binder: session.binder(),
        noted: Default::default(),
        agent_id: CLAUDE_AGENT_ID.to_string(),
        agent_name: CLAUDE_AGENT_NAME.to_string(),
        session_id: terminal.id.clone(),
        runtime_id: runtime.id.clone(),
        runtime_name: runtime.name.clone(),
        provider_instance_id: runtime.provider_instance_id.clone(),
        provider_name,
        model_id: runtime.model_id.clone(),
        project_id: project.as_ref().map(|project| project.0.clone()),
        project_name: project.as_ref().map(|project| project.1.clone()),
        project_path: project.as_ref().map(|project| project.2.clone()),
    });

    let resolver: Arc<dyn RuntimeResolver> = Arc::new(CliRuntimeResolver {
        agent_id: CLAUDE_AGENT_ID.to_string(),
        runtime_id: runtime.id.clone(),
        primary_role: PRIMARY_ROLE.to_string(),
        chat_model,
    });
    let (addr, _handle) = session
        .secure(configure_gateway(Gateway::new(resolver).log_sink(log_sink)))
        .serve(0)
        .await
        .map_err(|e| anyhow!("failed to start gateway: {e}"))?;
    session.publish(
        addr.port(),
        SessionInfo {
            agent_id: CLAUDE_AGENT_ID,
            agent_name: CLAUDE_AGENT_NAME,
            session_id: &terminal.id,
            runtime_name: Some(&runtime.name),
            project: project.as_ref(),
        },
    );
    let base_url = format!("http://{addr}");
    if verbose {
        eprintln!("[agt] runtime '{}' → gateway {base_url}", runtime.name);
    }

    let claude_bin = agentacle_takeover::resolve_official(CLAUDE_AGENT_COMMAND);
    if verbose {
        if let Some(path) = &claude_bin {
            eprintln!("[agt] launching official claude: {}", path.display());
        }
    }
    let path = claude_bin.unwrap_or_else(|| PathBuf::from(CLAUDE_AGENT_COMMAND));
    let mut command = AgentCommand::new(&path, &passthrough).spawn_scripts_directly();
    // The agent presents this session's gateway token: the gateway refuses
    // anything else, and swaps in the real provider key upstream. It goes in
    // as the auth token only. Claude Code asks the user to approve every
    // `ANTHROPIC_API_KEY` it has not seen before, and this one is new on
    // every launch; a key of the user's own must not reach the gateway either.
    command
        .env_remove("AGT_CHAT_MODEL_ID")
        .env("ANTHROPIC_BASE_URL", &base_url)
        .env("ANTHROPIC_AUTH_TOKEN", session.token())
        .env_remove("ANTHROPIC_API_KEY")
        .env("ANTHROPIC_MODEL", &primary_model);
    for (role, env_key) in CLAUDE_ROLES {
        let model = role_model(role);
        if verbose {
            eprintln!("[agt]   {env_key} = {model}");
        }
        command.env(env_key, model);
    }

    session
        .run(CLAUDE_AGENT_COMMAND, command)
        .await?
        .propagate(terminal)
}

/// `agt codex` / `agt gemini` 鈥?transparently launch the official CLI with the
/// caller's arguments, resolving the real binary via the takeover crate so we
/// never re-invoke our own shim.
///
/// `agt gemini` transparently launches the official CLI with the caller's
/// arguments. Codex has its own Gateway-backed launcher above.
async fn launch_codex_with_runtime(
    mut runtime: Runtime,
    verbose: bool,
    passthrough: Vec<String>,
) -> Result<()> {
    let store = open_store()?;
    let chat_model = launch_chat_model(&store, &mut runtime).await?;
    let fallback_model = match &runtime.model_id {
        Some(mid) => {
            store
                .get_model(mid)
                .await
                .map_err(|e| anyhow!("resolve runtime model: {e}"))?
                .model_name
        }
        None => String::new(),
    };
    let primary_model = runtime
        .role_models
        .get(CODEX_PRIMARY_ROLE)
        .filter(|v| !v.trim().is_empty())
        .cloned()
        .unwrap_or(fallback_model);
    let provider_name = store
        .get_instance(&runtime.provider_instance_id)
        .await
        .ok()
        .map(|inst| inst.name);
    let project = current_project_context();
    let terminal = agentacle_core::terminal::TerminalSession::register();

    let mut session = SessionLink::prepare(CODEX_AGENT_ID, &passthrough);
    let log_sink: Arc<dyn RequestLogSink> = Arc::new(CliLogSink {
        binder: session.binder(),
        noted: Default::default(),
        agent_id: CODEX_AGENT_ID.to_string(),
        agent_name: CODEX_AGENT_NAME.to_string(),
        session_id: terminal.id.clone(),
        runtime_id: runtime.id.clone(),
        runtime_name: runtime.name.clone(),
        provider_instance_id: runtime.provider_instance_id.clone(),
        provider_name,
        model_id: runtime.model_id.clone(),
        project_id: project.as_ref().map(|project| project.0.clone()),
        project_name: project.as_ref().map(|project| project.1.clone()),
        project_path: project.as_ref().map(|project| project.2.clone()),
    });
    let resolver: Arc<dyn RuntimeResolver> = Arc::new(CliRuntimeResolver {
        agent_id: CODEX_AGENT_ID.to_string(),
        runtime_id: runtime.id.clone(),
        primary_role: CODEX_PRIMARY_ROLE.to_string(),
        chat_model,
    });
    let (addr, _handle) = session
        .secure(configure_gateway(Gateway::new(resolver).log_sink(log_sink)))
        .serve(0)
        .await
        .map_err(|e| anyhow!("failed to start gateway: {e}"))?;
    session.publish(
        addr.port(),
        SessionInfo {
            agent_id: CODEX_AGENT_ID,
            agent_name: CODEX_AGENT_NAME,
            session_id: &terminal.id,
            runtime_name: Some(&runtime.name),
            project: project.as_ref(),
        },
    );
    let base_url = format!("http://{addr}/v1");
    if verbose {
        eprintln!("[agt] Codex runtime '{}' gateway {base_url}", runtime.name);
    }

    let resolved = agentacle_takeover::resolve_official(CODEX_AGENT_COMMAND);
    let path = resolved.as_ref().ok_or_else(|| {
        anyhow!("'{CODEX_AGENT_COMMAND}' not found on PATH. Install the official Codex CLI first.")
    })?;
    let mut command = AgentCommand::new(
        path,
        codex_gateway_config_args(&base_url, &primary_model)
            .into_iter()
            .chain(passthrough.iter().cloned()),
    );
    command
        .env_remove("AGT_CHAT_MODEL_ID")
        .env("OPENAI_BASE_URL", &base_url)
        .env("BASE_URL", &base_url)
        .env("OPENAI_API_KEY", session.token());
    if !primary_model.trim().is_empty() {
        command
            .env("OPENAI_MODEL", &primary_model)
            .env("MODEL", &primary_model);
    }
    if verbose {
        eprintln!("[agt] launching official codex: {}", path.display());
        if !primary_model.trim().is_empty() {
            eprintln!("[agt]   OPENAI_MODEL = {primary_model}");
        }
    }

    session
        .run(CODEX_AGENT_COMMAND, command)
        .await?
        .propagate(terminal)
}

async fn launch_gemini_with_runtime(
    runtime: Runtime,
    verbose: bool,
    passthrough: Vec<String>,
) -> Result<()> {
    let store = open_store()?;
    let fallback_model = match &runtime.model_id {
        Some(mid) => {
            store
                .get_model(mid)
                .await
                .map_err(|e| anyhow!("resolve runtime model: {e}"))?
                .model_name
        }
        None => String::new(),
    };
    let primary_model = runtime
        .role_models
        .get(GEMINI_PRIMARY_ROLE)
        .filter(|v| !v.trim().is_empty())
        .cloned()
        .unwrap_or(fallback_model);
    let provider_name = store
        .get_instance(&runtime.provider_instance_id)
        .await
        .ok()
        .map(|inst| inst.name);
    let project = current_project_context();
    let terminal = agentacle_core::terminal::TerminalSession::register();

    let mut session = SessionLink::prepare(GEMINI_AGENT_ID, &passthrough);
    let log_sink: Arc<dyn RequestLogSink> = Arc::new(CliLogSink {
        binder: session.binder(),
        noted: Default::default(),
        agent_id: GEMINI_AGENT_ID.to_string(),
        agent_name: GEMINI_AGENT_NAME.to_string(),
        session_id: terminal.id.clone(),
        runtime_id: runtime.id.clone(),
        runtime_name: runtime.name.clone(),
        provider_instance_id: runtime.provider_instance_id.clone(),
        provider_name,
        model_id: runtime.model_id.clone(),
        project_id: project.as_ref().map(|project| project.0.clone()),
        project_name: project.as_ref().map(|project| project.1.clone()),
        project_path: project.as_ref().map(|project| project.2.clone()),
    });
    let resolver: Arc<dyn RuntimeResolver> = Arc::new(CliRuntimeResolver {
        agent_id: GEMINI_AGENT_ID.to_string(),
        runtime_id: runtime.id.clone(),
        primary_role: GEMINI_PRIMARY_ROLE.to_string(),
        chat_model: None,
    });
    let (addr, _handle) = session
        .secure(configure_gateway(Gateway::new(resolver).log_sink(log_sink)))
        .serve(0)
        .await
        .map_err(|e| anyhow!("failed to start gateway: {e}"))?;
    session.publish(
        addr.port(),
        SessionInfo {
            agent_id: GEMINI_AGENT_ID,
            agent_name: GEMINI_AGENT_NAME,
            session_id: &terminal.id,
            runtime_name: Some(&runtime.name),
            project: project.as_ref(),
        },
    );
    // Gemini CLI appends /v1beta/models/{model}:generateContent itself,
    // so we pass just the root URL without any suffix.
    let base_url = format!("http://{addr}");
    if verbose {
        eprintln!("[agt] Gemini runtime '{}' gateway {base_url}", runtime.name);
    }

    // ── Patch ~/.gemini/settings.json: force selectedType = "gateway" ──────
    // Gemini CLI's auth resolution: selectedType || (env.BASE_URL ? gateway : api-key)
    // If selectedType is hardcoded to "gemini-api-key" (from a previous login),
    // our GOOGLE_GEMINI_BASE_URL env var gets ignored. Patch it temporarily.
    let gemini_settings_path = dirs::home_dir().map(|h| h.join(".gemini").join("settings.json"));
    let settings_backup: Option<(PathBuf, String)> = if let Some(ref path) = gemini_settings_path {
        match std::fs::read_to_string(path) {
            Ok(original) => {
                match serde_json::from_str::<serde_json::Value>(&original) {
                    Ok(mut json) => {
                        let current = json
                            .pointer("/security/auth/selectedType")
                            .and_then(|v| v.as_str());
                        if current != Some("gateway") {
                            // Inject the gateway type using proper Object access
                            if !json.is_object() {
                                json = serde_json::json!({});
                            }
                            let obj = json.as_object_mut().unwrap();
                            let security = obj
                                .entry("security")
                                .or_insert_with(|| serde_json::json!({}));
                            if !security.is_object() {
                                *security = serde_json::json!({});
                            }
                            let sec_obj = security.as_object_mut().unwrap();
                            let auth = sec_obj
                                .entry("auth")
                                .or_insert_with(|| serde_json::json!({}));
                            if !auth.is_object() {
                                *auth = serde_json::json!({});
                            }
                            auth.as_object_mut()
                                .unwrap()
                                .insert("selectedType".into(), serde_json::json!("gateway"));
                            if std::fs::write(
                                path,
                                serde_json::to_string_pretty(&json).unwrap_or_default(),
                            )
                            .is_ok()
                            {
                                Some((path.clone(), original))
                            } else {
                                None
                            }
                        } else {
                            // Already set to gateway, no patch needed
                            None
                        }
                    }
                    Err(_) => None,
                }
            }
            Err(_) => None, // settings.json doesn't exist or unreadable — that's fine
        }
    } else {
        None
    };

    let resolved = agentacle_takeover::resolve_official(GEMINI_AGENT_COMMAND);
    let path = resolved.as_ref().ok_or_else(|| {
        anyhow!(
            "'{GEMINI_AGENT_COMMAND}' not found on PATH. Install the official Gemini CLI first."
        )
    })?;
    let mut command = AgentCommand::new(path, &passthrough);
    command
        .env("GOOGLE_GEMINI_BASE_URL", &base_url)
        .env("GEMINI_API_KEY", session.token());
    if !primary_model.trim().is_empty() {
        command.env("GEMINI_MODEL", &primary_model);
    }
    if verbose {
        eprintln!("[agt] launching official gemini: {}", path.display());
        if !primary_model.trim().is_empty() {
            eprintln!("[agt]   GEMINI_MODEL = {primary_model}");
        }
        if settings_backup.is_some() {
            eprintln!("[agt]   patched ~/.gemini/settings.json → selectedType=gateway");
        }
    }

    let outcome = session.run(GEMINI_AGENT_COMMAND, command).await;

    // ── Restore ~/.gemini/settings.json (on every exit path) ───────────────
    if let Some((ref p, ref original)) = settings_backup {
        let _ = std::fs::write(p, original);
    }

    outcome?.propagate(terminal)
}

fn codex_gateway_config_args(base_url: &str, model: &str) -> Vec<String> {
    let mut args = vec![
        "-c".to_string(),
        "model_provider=\"agentacle_gateway\"".to_string(),
        "-c".to_string(),
        "model_providers.agentacle_gateway.name=\"Agentacle Gateway\"".to_string(),
        "-c".to_string(),
        format!(
            "model_providers.agentacle_gateway.base_url={}",
            toml_basic_string(base_url)
        ),
        "-c".to_string(),
        "model_providers.agentacle_gateway.wire_api=\"responses\"".to_string(),
        // The CLI has a per-launch gateway key. Do not inherit desktop login
        // requirements when the same provider is registered in config.toml.
        "-c".to_string(),
        "model_providers.agentacle_gateway.requires_openai_auth=false".to_string(),
        "-c".to_string(),
        "model_providers.agentacle_gateway.env_key=\"OPENAI_API_KEY\"".to_string(),
    ];
    if !model.trim().is_empty() {
        args.push("-c".to_string());
        args.push(format!("model={}", toml_basic_string(model.trim())));
    }
    args
}

fn toml_basic_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Agentacle-launched agents inherit the caller's working directory. This
/// is the reliable project boundary for CLI sessions and avoids asking the
/// agent to echo repository paths in every request.
fn current_project_context() -> Option<(String, String, String)> {
    let path = std::env::current_dir().ok()?;
    let path = agentacle_core::find_project_root(&path);
    let name = path.file_name()?.to_string_lossy().trim().to_string();
    if name.is_empty() {
        return None;
    }
    let path = path.to_string_lossy().to_string();
    Some((path.clone(), name, path))
}

/// Records each proxied request to the store's `request_logs` table.
/// Runtime metadata is captured once at launch (the CLI gateway is ephemeral
/// and serves a single runtime for its entire lifetime).
struct CliLogSink {
    /// Told which conversation each request belongs to.
    binder: crate::launch::SessionBinder,
    /// The conversation last recorded as served through the gateway.
    noted: std::sync::Mutex<Option<String>>,
    agent_id: String,
    agent_name: String,
    session_id: String,
    runtime_id: String,
    runtime_name: String,
    provider_instance_id: String,
    provider_name: Option<String>,
    model_id: Option<String>,
    project_id: Option<String>,
    project_name: Option<String>,
    project_path: Option<String>,
}

impl CliLogSink {
    fn observe(&self, outcome: &RequestOutcome) {
        let Some(id) = outcome.agent_session_id.as_deref() else {
            return;
        };
        self.binder.observe(id);
        // Also record, once per conversation, that it runs through
        // Agentacle, so the session center continues it the same way.
        let Ok(mut noted) = self.noted.lock() else {
            return;
        };
        if noted.as_deref() != Some(id) {
            if let Ok(store) = open_store() {
                let _ = store.note_gateway_conversation(&self.agent_id, id);
            }
            *noted = Some(id.to_string());
        }
    }

    fn build_log(&self, outcome: &RequestOutcome) -> NewRequestLog {
        let conversation_id = outcome
            .conversation_id
            .clone()
            .unwrap_or_else(|| self.session_id.clone());
        let conversation_name = outcome
            .conversation_name
            .clone()
            .unwrap_or_else(|| format!("{} conversation", self.agent_name));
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
            .unwrap_or_else(|| format!("{} - {}", self.agent_name, self.runtime_name));

        NewRequestLog {
            project_id: outcome
                .project_id
                .clone()
                .or_else(|| self.project_id.clone()),
            project_name: outcome
                .project_name
                .clone()
                .or_else(|| self.project_name.clone()),
            project_path: outcome
                .project_path
                .clone()
                .or_else(|| self.project_path.clone()),
            session_id: Some(self.session_id.clone()),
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
            agent_id: Some(self.agent_id.clone()),
            agent_name: Some(self.agent_name.clone()),
            runtime_id: Some(self.runtime_id.clone()),
            runtime_name: Some(self.runtime_name.clone()),
            provider_instance_id: Some(self.provider_instance_id.clone()),
            provider_name: self.provider_name.clone(),
            model_id: self.model_id.clone(),
            model_name: outcome.model_name.clone(),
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
        }
    }
}

#[async_trait::async_trait]
impl RequestLogSink for CliLogSink {
    async fn record(&self, outcome: RequestOutcome) {
        self.observe(&outcome);
        let store = match open_store() {
            Ok(s) => s,
            Err(_) => return,
        };
        let _ = store.record_request_log(&self.build_log(&outcome));
    }

    async fn record_with_id(&self, outcome: RequestOutcome) -> Option<String> {
        self.observe(&outcome);
        let store = open_store().ok()?;
        store.record_request_log(&self.build_log(&outcome)).ok()
    }

    async fn update_tokens(&self, log_id: &str, usage: TokenUsage) {
        if let Ok(store) = open_store() {
            let _ = store.update_request_log_tokens(log_id, &usage);
        }
    }
}

/// Resolves the active runtime from the V2 store on each request.
struct CliRuntimeResolver {
    agent_id: String,
    runtime_id: String,
    primary_role: String,
    chat_model: Option<String>,
}

#[async_trait::async_trait]
impl RuntimeResolver for CliRuntimeResolver {
    async fn resolve(
        &self,
        _agent_id: &str,
        incoming_model: Option<&str>,
    ) -> Option<RuntimeTarget> {
        let store = cached_store().ok()?;
        let runtimes = store.list_runtimes(&self.agent_id).await.ok()?;
        let mut active = runtimes.into_iter().find(|r| r.id == self.runtime_id)?;
        if let Some(id) = &self.chat_model {
            apply_chat_model(&store, &mut active, id).await.ok()?;
        }
        let target = resolve_target(&store, &active, incoming_model, &self.primary_role).await?;
        // A deletion between validation and resolution must not fall back to the incoming model.
        if self.chat_model.is_some() && target.model_name.is_none() {
            return None;
        }
        Some(target)
    }
}

async fn resolve_target(
    store: &Store,
    runtime: &Runtime,
    incoming_model: Option<&str>,
    primary_role: &str,
) -> Option<RuntimeTarget> {
    let instance = store
        .get_instance(&runtime.provider_instance_id)
        .await
        .ok()?;
    // Route by role: classify the incoming model against the runtime's
    // per-role model map, falling back to the primary role and then to the
    // legacy single model_id.
    let role = agentacle_gateway::resolve_role(incoming_model, &runtime.role_models, primary_role);
    let model_name: Option<String> = match runtime
        .role_models
        .get(&role)
        .filter(|v| !v.trim().is_empty())
        .cloned()
        .or_else(|| {
            runtime
                .role_models
                .get(primary_role)
                .filter(|v| !v.trim().is_empty())
                .cloned()
        }) {
        Some(m) => Some(m),
        None => match &runtime.model_id {
            Some(mid) => store.get_model(mid).await.ok().map(|m| m.model_name),
            None => None,
        },
    };
    let api_key = store
        .secret_store_ref()
        .get_secret(&instance.key_ref)
        .await
        .ok();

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
            runtime_id: runtime.id.clone(),
            runtime_name: runtime.name.clone(),
            provider_instance_id: runtime.provider_instance_id.clone(),
            provider_name: instance.name.clone(),
        },
        base_url: instance.base_url.clone(),
        protocol: match instance.protocol_type {
            ProtocolType::Anthropic => TargetProtocol::Anthropic,
            ProtocolType::OpenaiCompatible => TargetProtocol::OpenAiCompatible,
        },
        auth_header: instance.auth_header,
        api_key,
        model_name,
        routes: agentacle_gateway::ModelRoutes::load(store, runtime).await,
        extra_headers: Vec::new(),
        supports_responses_api,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_model_is_scoped_to_enabled_provider_models_and_overrides_roles() {
        let mut plan: Runtime = serde_json::from_value(serde_json::json!({
            "id":"plan", "agentId":"claude", "name":"Plan", "providerInstanceId":"a",
            "modelId":"old", "roleModels":{"sonnet":"old"}, "isDefault":true, "enabled":true,
            "createdAt":"2026-01-01T00:00:00Z", "updatedAt":"2026-01-01T00:00:00Z"
        }))
        .unwrap();
        let mut model = agentacle_core::Model {
            id: "new".into(),
            provider_instance_id: "b".into(),
            display_name: "New".into(),
            model_name: "new-model".into(),
            capability_tags: vec![],
            context_window: None,
            support_stream: true,
            support_tool: true,
            support_vision: false,
            enabled: true,
        };
        assert!(override_chat_model(&mut plan, model.clone()).is_err());
        model.provider_instance_id = "a".into();
        model.enabled = false;
        assert!(override_chat_model(&mut plan, model.clone()).is_err());
        assert_eq!(plan.model_id.as_deref(), Some("old"));
        assert_eq!(plan.role_models["sonnet"], "old");
        model.enabled = true;
        override_chat_model(&mut plan, model).unwrap();
        assert_eq!(plan.model_id.as_deref(), Some("new"));
        assert!(plan.role_models.is_empty());
    }

    #[test]
    fn codex_official_restore_only_removes_owned_session_provider() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        let config = "[model_providers.agentacle_gateway]\nbase_url = 'http://127.0.0.1:8788/v1'";
        std::fs::write(&path, config).unwrap();
        let mut state: CodexCompatStateForRestore =
            serde_json::from_str(r#"{"previousConfigTomlExisted":true}"#).unwrap();
        restore_codex_config_toml(&path, &state).unwrap();
        let original = toml::from_str::<toml::Value>(config).unwrap();
        assert_eq!(
            toml::from_str::<toml::Value>(&std::fs::read_to_string(&path).unwrap()).unwrap(),
            original
        );
        state.managed_session_provider =
            Some(original["model_providers"]["agentacle_gateway"].clone());
        restore_codex_config_toml(&path, &state).unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().trim().is_empty());
    }

    #[test]
    fn codex_gateway_config_overrides_user_provider_without_secrets() {
        let args = codex_gateway_config_args("http://127.0.0.1:12345/v1", "gpt-test");
        assert_eq!(args[0], "-c");
        assert!(args.contains(&"model_provider=\"agentacle_gateway\"".to_string()));
        assert!(args.contains(
            &"model_providers.agentacle_gateway.base_url=\"http://127.0.0.1:12345/v1\"".to_string()
        ));
        assert!(args
            .contains(&"model_providers.agentacle_gateway.env_key=\"OPENAI_API_KEY\"".to_string()));
        assert!(args
            .contains(&"model_providers.agentacle_gateway.requires_openai_auth=false".to_string()));
        assert!(
            args.contains(&"model_providers.agentacle_gateway.wire_api=\"responses\"".to_string())
        );
        assert!(args.contains(&"model=\"gpt-test\"".to_string()));
        assert!(!args.join(" ").contains("runtimedeck-gateway"));
    }

    #[test]
    fn toml_basic_string_escapes_windows_paths() {
        assert_eq!(
            toml_basic_string("C:\\Users\\Test\\\"quoted\""),
            "\"C:\\\\Users\\\\Test\\\\\\\"quoted\\\"\""
        );
    }

    #[test]
    fn agent_launch_mode_defaults_to_agentacle() {
        assert!(agent_uses_agentacle_from_json("codex", "{}"));
        assert!(agent_uses_agentacle_from_json(
            "codex",
            r#"{"agentLaunchModes":{"claude":"official"}}"#
        ));
    }

    #[test]
    fn agent_launch_mode_respects_official_direct() {
        assert!(!agent_uses_agentacle_from_json(
            "codex",
            r#"{"agentLaunchModes":{"codex":"official"}}"#
        ));
        assert!(agent_uses_agentacle_from_json(
            "codex",
            r#"{"agentLaunchModes":{"codex":"agentacle"}}"#
        ));
    }

    #[test]
    fn agent_launch_mode_treats_only_target_agent_as_official() {
        assert!(agent_uses_agentacle_from_json(
            "claude",
            r#"{"agentLaunchModes":{"codex":"official"}}"#
        ));
        assert!(!agent_uses_agentacle_from_json(
            "codex",
            r#"{"agentLaunchModes":{"claude":"agentacle","codex":"official"}}"#
        ));
    }

    #[test]
    fn simple_toml_string_value_reads_codex_official_model_settings() {
        let raw = r#"
            model = "gpt-5"
            model_provider = "openai"
            unrelated = "deepseek"
        "#;

        assert_eq!(
            simple_toml_string_value(raw, "model").as_deref(),
            Some("gpt-5")
        );
        assert_eq!(
            simple_toml_string_value(raw, "model_provider").as_deref(),
            Some("openai")
        );
        assert_eq!(simple_toml_string_value(raw, "missing"), None);
    }

    #[test]
    fn simple_toml_string_value_handles_basic_escapes() {
        let raw = r#"model = "gpt-5 \"thinking\"""#;

        assert_eq!(
            simple_toml_string_value(raw, "model").as_deref(),
            Some("gpt-5 \"thinking\"")
        );
    }

    #[test]
    fn simple_toml_string_value_ignores_profile_models() {
        let raw = r#"
            [profiles.work]
            model = "deepseek-chat"
            model_provider = "deepseek"
        "#;

        assert_eq!(simple_toml_string_value(raw, "model"), None);
        assert_eq!(simple_toml_string_value(raw, "model_provider"), None);
    }

    #[test]
    fn resolve_skips_shim_dir() {
        // The shim dir must never be returned as the official binary. We can't
        // assert the positive case portably (no guaranteed `claude` on PATH in
        // CI), but we can assert that whatever is returned is not inside the
        // shim directory. `same_dir`/`resolve_official` now live in the takeover
        // crate; the same invariants are covered by its own tests.
        if let (Some(found), Ok(shim)) = (
            agentacle_takeover::resolve_official(CLAUDE_AGENT_COMMAND),
            agentacle_takeover::shim_dir(),
        ) {
            let parent = found.parent().unwrap();
            assert!(!agentacle_takeover::same_dir(parent, &shim));
        }
    }
}
