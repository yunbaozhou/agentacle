//! V2 SQLite store: agents, provider templates/instances, models, runtimes.
//!
//! Schema follows `docs/new_product/02-sqlite-ddl.md`. Mirrors the patterns in
//! `agentacle_account_store` (rusqlite + `Arc<Mutex<Connection>>`, hand-written
//! row mapping). Secrets are kept in the injected [`SecretStore`]; only a
//! `key_ref` is persisted on a provider instance.

pub mod cc_switch;
mod usage;

use agentacle_core::{
    ActivityLog, ActivityUsageChildRow, ActivityUsageRow, Agent, AgentacleError, FilterOptions,
    Model, ModelDiscoveryType, NewActivityLog, NewModel, NewProviderInstance, NewRequestLog,
    NewRuntime, PresetModel, ProtocolType, ProviderInstance, ProviderStore, ProviderTemplate,
    ProviderUsageRow, RequestLog, ResponsesApiSupport, Result, Runtime, RuntimeStore, SecretStore,
    TimeGranularity, TimeRange, TokenUsage, TrendPoint, UpdateProviderInstance, UpdateRuntime,
    UsageFilters, UsagePrice, UsageSummary,
};
use async_trait::async_trait;
use chrono::{DateTime, Duration, FixedOffset, NaiveDate, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use uuid::Uuid;

#[derive(Debug, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RequestScope {
    pub project_id: Option<String>,
    pub agent_id: Option<String>,
    pub session_id: Option<String>,
    pub runtime_id: Option<String>,
    pub provider_instance_id: Option<String>,
}

impl RequestScope {
    fn filters(&self) -> impl Iterator<Item = (&'static str, &String)> {
        [
            ("project_id = ?", &self.project_id),
            ("agent_id = ?", &self.agent_id),
            ("session_id = ?", &self.session_id),
            ("runtime_id = ?", &self.runtime_id),
            ("provider_instance_id = ?", &self.provider_instance_id),
        ]
        .into_iter()
        .filter_map(|(key, val)| val.as_ref().map(|v| (key, v)))
    }
}

/// Schema version this build reads and writes (see `migrate`).
const SCHEMA_VERSION: i64 = 4;

/// The database file is shared by the desktop app and every running `agt`
/// session, all writing request logs at once.
///
/// - WAL lets readers (analytics, the monitor) proceed while a writer holds
///   the database, instead of failing with `SQLITE_BUSY`.
/// - The busy timeout makes two simultaneous writers queue briefly instead of
///   one of them dropping its log row.
/// - `synchronous = NORMAL` is the recommended pairing with WAL: still safe
///   against corruption, without an fsync on every request log.
fn configure_shared_database(connection: &Connection) -> Result<()> {
    connection
        .busy_timeout(std::time::Duration::from_secs(5))
        .map_err(storage_err)?;
    // `journal_mode` reports the resulting mode as a row.
    connection
        .query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))
        .map_err(storage_err)?;
    connection
        .pragma_update(None, "synchronous", "NORMAL")
        .map_err(storage_err)
}

#[derive(Clone)]
pub struct SqliteStore<S: SecretStore + Clone + 'static> {
    connection: Arc<Mutex<Connection>>,
    secret_store: S,
}

impl<S: SecretStore + Clone + 'static> SqliteStore<S> {
    pub fn open(path: &Path, secret_store: S) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| AgentacleError::Io(err.to_string()))?;
        }
        let connection = Connection::open(path).map_err(storage_err)?;
        configure_shared_database(&connection)?;
        let store = Self {
            connection: Arc::new(Mutex::new(connection)),
            secret_store,
        };
        store.migrate()?;
        Ok(store)
    }

    pub fn in_memory(secret_store: S) -> Result<Self> {
        let connection = Connection::open_in_memory().map_err(storage_err)?;
        let store = Self {
            connection: Arc::new(Mutex::new(connection)),
            secret_store,
        };
        store.migrate()?;
        Ok(store)
    }

    /// Returns a reference to the embedded secret store.
    pub fn secret_store_ref(&self) -> &S {
        &self.secret_store
    }

    pub fn project_plan(&self, project: &str, agent: &str) -> Result<Option<String>> {
        let connection = self.connection.lock().map_err(lock_err)?;
        connection
            .query_row(
                "SELECT runtime_id FROM project_plans WHERE project_id=?1 AND agent_id=?2",
                params![project, agent],
                |r| r.get(0),
            )
            .optional()
            .map_err(storage_err)
    }

    pub fn set_project_plan(&self, project: &str, agent: &str, plan: Option<&str>) -> Result<()> {
        let connection = self.connection.lock().map_err(lock_err)?;
        if let Some(id) = plan {
            connection.execute(
                "INSERT INTO project_plans(project_id, agent_id, runtime_id) VALUES (?1, ?2, ?3)
                 ON CONFLICT(project_id, agent_id) DO UPDATE SET runtime_id=excluded.runtime_id",
                params![project, agent, id],
            ).map_err(storage_err)?;
        } else {
            connection
                .execute(
                    "DELETE FROM project_plans WHERE project_id=?1 AND agent_id=?2",
                    params![project, agent],
                )
                .map_err(storage_err)?;
        }
        Ok(())
    }

    /// Bring the schema up to [`SCHEMA_VERSION`].
    ///
    /// The version is stored in SQLite's `user_version`. A database at the
    /// current version is opened without touching the schema at all, which
    /// matters because `agt` opens the store on every agent launch.
    fn migrate(&self) -> Result<()> {
        let version = self.schema_version()?;
        if version < SCHEMA_VERSION {
            // Versions 1 and 2 are the schema as it stood before versioned
            // steps existed (2 added usage prices and the request trace
            // columns). That migration probes for every table and column it
            // needs, so it is safe on a fresh database and on one last
            // opened by any older build.
            if version < 2 {
                self.migrate_baseline()?;
            }
            let connection = self.connection.lock().map_err(lock_err)?;
            // 3: which agent conversations have been served through a
            // Agentacle gateway (see `note_gateway_conversation`).
            if version < 3 {
                connection
                    .execute_batch(
                        "CREATE TABLE IF NOT EXISTS gateway_conversations (
                           agent_id TEXT NOT NULL,
                           session_id TEXT NOT NULL,
                           last_seen TEXT NOT NULL,
                           PRIMARY KEY (agent_id, session_id)
                         );",
                    )
                    .map_err(storage_err)?;
            }
            if version < 4 {
                // NULL preserves the original singleton assignment without
                // rewriting IDs, model rows, or credential references.
                let tx = rusqlite::Transaction::new_unchecked(
                    &connection,
                    rusqlite::TransactionBehavior::Immediate,
                )
                .map_err(storage_err)?;
                let exists: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM pragma_table_info('provider_instances') WHERE name='agent_ids_json')",
                    [], |row| row.get(0),
                ).map_err(storage_err)?;
                if !exists {
                    tx.execute_batch(
                        "ALTER TABLE provider_instances ADD COLUMN agent_ids_json TEXT;",
                    )
                    .map_err(storage_err)?;
                }
                tx.commit().map_err(storage_err)?;
            }
            connection
                .pragma_update(None, "user_version", SCHEMA_VERSION)
                .map_err(storage_err)?;
        }
        // A temp view belongs to the connection, not the file, so it is
        // installed on every open.
        let connection = self.connection.lock().map_err(lock_err)?;
        usage::install_view(&connection)
    }

    fn schema_version(&self) -> Result<i64> {
        let connection = self.connection.lock().map_err(lock_err)?;
        connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(storage_err)
    }

    fn migrate_baseline(&self) -> Result<()> {
        let connection = self.connection.lock().map_err(lock_err)?;
        connection
            .execute_batch(
                "
                CREATE TABLE IF NOT EXISTS project_plans (
                  project_id TEXT NOT NULL,
                  agent_id TEXT NOT NULL,
                  runtime_id TEXT NOT NULL,
                  PRIMARY KEY (project_id, agent_id)
                );
                CREATE TABLE IF NOT EXISTS usage_prices (
                  provider_instance_id TEXT NOT NULL,
                  model_name TEXT NOT NULL DEFAULT '',
                  currency TEXT NOT NULL,
                  input_per_million REAL NOT NULL,
                  cache_read_per_million REAL NOT NULL,
                  cache_write_per_million REAL NOT NULL,
                  output_per_million REAL NOT NULL,
                  effective_from TEXT NOT NULL,
                  PRIMARY KEY (provider_instance_id, model_name, effective_from)
                );
                CREATE TABLE IF NOT EXISTS agents (
                  id TEXT PRIMARY KEY,
                  name TEXT NOT NULL,
                  command TEXT NOT NULL,
                  protocol_type TEXT NOT NULL,
                  base_url_env TEXT NOT NULL,
                  api_key_env TEXT,
                  enabled INTEGER NOT NULL DEFAULT 1,
                  created_at TEXT NOT NULL,
                  updated_at TEXT NOT NULL
                );
                CREATE UNIQUE INDEX IF NOT EXISTS ux_agents_name ON agents(name);

                CREATE TABLE IF NOT EXISTS template_versions (
                  template_type TEXT PRIMARY KEY,
                  version INTEGER NOT NULL,
                  updated_at TEXT NOT NULL
                );

                CREATE TABLE IF NOT EXISTS agent_provider_templates (
                  id TEXT PRIMARY KEY,
                  agent_id TEXT NOT NULL,
                  name TEXT NOT NULL,
                  logo TEXT,
                  website TEXT,
                  provider_type TEXT NOT NULL,
                  protocol_type TEXT NOT NULL,
                  default_base_url TEXT NOT NULL,
                  auth_type TEXT NOT NULL,
                  auth_header TEXT NOT NULL,
                  model_discovery_type TEXT NOT NULL,
                  model_discovery_path TEXT,
                  preset_models_json TEXT,
                  enabled INTEGER NOT NULL DEFAULT 1,
                  version INTEGER NOT NULL DEFAULT 1,
                  created_at TEXT NOT NULL,
                  updated_at TEXT NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_agent_provider_templates_agent
                  ON agent_provider_templates(agent_id);

                CREATE TABLE IF NOT EXISTS provider_instances (
                  id TEXT PRIMARY KEY,
                  agent_id TEXT NOT NULL,
                  template_id TEXT,
                  name TEXT NOT NULL,
                  remark TEXT,
                  base_url TEXT NOT NULL,
                  protocol_type TEXT NOT NULL,
                  auth_type TEXT NOT NULL,
                  auth_header TEXT NOT NULL,
                  key_ref TEXT NOT NULL,
                  headers_ref TEXT,
                  enabled INTEGER NOT NULL DEFAULT 1,
                  created_at TEXT NOT NULL,
                  updated_at TEXT NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_provider_instances_agent
                  ON provider_instances(agent_id);

                CREATE TABLE IF NOT EXISTS models (
                  id TEXT PRIMARY KEY,
                  provider_instance_id TEXT NOT NULL,
                  display_name TEXT NOT NULL,
                  model_name TEXT NOT NULL,
                  capability_tags TEXT,
                  context_window INTEGER,
                  support_stream INTEGER DEFAULT 1,
                  support_tool INTEGER DEFAULT 1,
                  support_vision INTEGER DEFAULT 0,
                  enabled INTEGER NOT NULL DEFAULT 1,
                  created_at TEXT NOT NULL,
                  updated_at TEXT NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_models_provider
                  ON models(provider_instance_id);

                CREATE TABLE IF NOT EXISTS runtimes (
                  id TEXT PRIMARY KEY,
                  agent_id TEXT NOT NULL,
                  name TEXT NOT NULL,
                  provider_instance_id TEXT NOT NULL,
                  model_id TEXT,
                  is_default INTEGER NOT NULL DEFAULT 0,
                  enabled INTEGER NOT NULL DEFAULT 1,
                  created_at TEXT NOT NULL,
                  updated_at TEXT NOT NULL
                );
                CREATE UNIQUE INDEX IF NOT EXISTS ux_runtime_default
                  ON runtimes(agent_id) WHERE is_default = 1;

                CREATE TABLE IF NOT EXISTS sessions (
                  id TEXT PRIMARY KEY,
                  agent_id TEXT NOT NULL,
                  runtime_id TEXT NOT NULL,
                  local_port INTEGER NOT NULL,
                  pid INTEGER,
                  status TEXT NOT NULL,
                  started_at TEXT NOT NULL,
                  ended_at TEXT
                );

                CREATE TABLE IF NOT EXISTS request_logs (
                  id TEXT PRIMARY KEY,
                  project_id TEXT,
                  project_name TEXT,
                  project_path TEXT,
                  session_id TEXT,
                  conversation_id TEXT,
                  conversation_name TEXT,
                  turn_id TEXT,
                  turn_index INTEGER,
                  turn_name TEXT,
                  activity_id TEXT,
                  activity_type TEXT,
                  activity_name TEXT,
                  correlation_id TEXT,
                  agent_id TEXT,
                  agent_name TEXT,
                  runtime_id TEXT,
                  runtime_name TEXT,
                  provider_instance_id TEXT,
                  provider_name TEXT,
                  model_id TEXT,
                  model_name TEXT,
                  request_path TEXT,
                  status_code INTEGER,
                  duration_ms INTEGER,
                  error_message TEXT,
                  input_tokens INTEGER,
                  output_tokens INTEGER,
                  cache_creation_input_tokens INTEGER,
                  cache_read_input_tokens INTEGER,
                  cache_creation_count INTEGER,
                  cache_hit_count INTEGER,
                  cache_source TEXT,
                  local_cache_eligible_tokens INTEGER,
                  local_cache_reused_tokens INTEGER,
                  local_cache_new_tokens INTEGER,
                  local_cache_hit_count INTEGER,
                  local_cache_source TEXT,
                  message_input_tokens INTEGER,
                  tool_definition_input_tokens INTEGER,
                  tool_result_input_tokens INTEGER,
                  other_input_tokens INTEGER,
                  input_breakdown_source TEXT,
                  created_at TEXT NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_request_logs_created
                  ON request_logs(created_at);

                CREATE TABLE IF NOT EXISTS activity_logs (
                  id TEXT PRIMARY KEY,
                  action TEXT NOT NULL,
                  target_type TEXT NOT NULL,
                  target_id TEXT,
                  target_name TEXT,
                  detail TEXT,
                  created_at TEXT NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_activity_logs_created
                  ON activity_logs(created_at);
                ",
            )
            .map_err(storage_err)?;

        // Incremental migration: add the per-role model map column to runtimes.
        // The schema above is pure CREATE-IF-NOT-EXISTS, so brand-new and
        // existing databases both reach here without the column. Probe and add
        // it idempotently, then backfill legacy rows from their single model_id
        // so old runtimes keep behaving exactly as before.
        let has_role_models = connection
            .prepare("PRAGMA table_info(runtimes)")
            .and_then(|mut stmt| {
                let cols = stmt
                    .query_map([], |row| row.get::<_, String>(1))?
                    .collect::<rusqlite::Result<Vec<String>>>()?;
                Ok(cols.iter().any(|c| c == "role_models_json"))
            })
            .map_err(storage_err)?;
        if !has_role_models {
            connection
                .execute("ALTER TABLE runtimes ADD COLUMN role_models_json TEXT", [])
                .map_err(storage_err)?;
            // Backfill: map each legacy runtime's model_id → its model_name and
            // assign that to all four Claude roles. Rows whose model_id no longer
            // resolves are left NULL (treated as an empty map = wrapper falls
            // back to model_id at launch time).
            connection
                .execute(
                    "UPDATE runtimes
                       SET role_models_json = (
                         SELECT json_object(
                                  'sonnet', m.model_name,
                                  'opus',   m.model_name,
                                  'haiku',  m.model_name,
                                  'fable',  m.model_name)
                         FROM models m WHERE m.id = runtimes.model_id)
                     WHERE role_models_json IS NULL",
                    [],
                )
                .map_err(storage_err)?;
        }

        // Incremental migration: make model_id nullable so runtimes can be
        // created without a model (API proxy providers that only need an
        // address + key, no specific model).  SQLite doesn't support ALTER
        // COLUMN DROP NOT NULL, so we recreate the table.
        let model_id_notnull: bool = connection
            .prepare("PRAGMA table_info(runtimes)")
            .and_then(|mut stmt| {
                let rows = stmt
                    .query_map([], |row| {
                        Ok((row.get::<_, String>(1)?, row.get::<_, i64>(3)?))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                Ok(rows
                    .iter()
                    .any(|(name, notnull)| name == "model_id" && *notnull != 0))
            })
            .unwrap_or(false);
        if model_id_notnull {
            connection
                .execute_batch(
                    "CREATE TABLE runtimes_v2 (
                    id TEXT PRIMARY KEY,
                    agent_id TEXT NOT NULL,
                    name TEXT NOT NULL,
                    provider_instance_id TEXT NOT NULL,
                    model_id TEXT,
                    is_default INTEGER NOT NULL DEFAULT 0,
                    enabled INTEGER NOT NULL DEFAULT 1,
                    created_at TEXT NOT NULL,
                    updated_at TEXT NOT NULL,
                    role_models_json TEXT
                );
                INSERT INTO runtimes_v2 SELECT
                    id, agent_id, name, provider_instance_id, model_id,
                    is_default, enabled, created_at, updated_at, role_models_json
                FROM runtimes;
                DROP TABLE runtimes;
                ALTER TABLE runtimes_v2 RENAME TO runtimes;
                CREATE UNIQUE INDEX IF NOT EXISTS ux_runtime_default
                    ON runtimes(agent_id) WHERE is_default = 1;",
                )
                .map_err(storage_err)?;
        }

        // Incremental migration: add the optional extra-headers secret reference.
        // Like `key_ref`, the value lives in the secret store; the row only holds
        // the reference. Nullable — legacy instances and instances without extra
        // headers have `None`.
        let has_headers_ref = connection
            .prepare("PRAGMA table_info(provider_instances)")
            .and_then(|mut stmt| {
                let cols = stmt
                    .query_map([], |row| row.get::<_, String>(1))?
                    .collect::<rusqlite::Result<Vec<String>>>()?;
                Ok(cols.iter().any(|c| c == "headers_ref"))
            })
            .map_err(storage_err)?;
        if !has_headers_ref {
            connection
                .execute(
                    "ALTER TABLE provider_instances ADD COLUMN headers_ref TEXT",
                    [],
                )
                .map_err(storage_err)?;
        }

        // Incremental migration: add the optional website URL to templates.
        let has_website = connection
            .prepare("PRAGMA table_info(agent_provider_templates)")
            .and_then(|mut stmt| {
                let cols = stmt
                    .query_map([], |row| row.get::<_, String>(1))?
                    .collect::<rusqlite::Result<Vec<String>>>()?;
                Ok(cols.iter().any(|c| c == "website"))
            })
            .map_err(storage_err)?;
        if !has_website {
            connection
                .execute(
                    "ALTER TABLE agent_provider_templates ADD COLUMN website TEXT",
                    [],
                )
                .map_err(storage_err)?;
        }

        // Incremental migration: add Responses API support declaration to templates.
        // Nullable — legacy templates and templates without explicit declaration
        // fall back to auto-detection (URL heuristic).
        let has_template_responses_api = connection
            .prepare("PRAGMA table_info(agent_provider_templates)")
            .and_then(|mut stmt| {
                let cols = stmt
                    .query_map([], |row| row.get::<_, String>(1))?
                    .collect::<rusqlite::Result<Vec<String>>>()?;
                Ok(cols.iter().any(|c| c == "responses_api"))
            })
            .map_err(storage_err)?;
        if !has_template_responses_api {
            connection
                .execute(
                    "ALTER TABLE agent_provider_templates ADD COLUMN responses_api TEXT",
                    [],
                )
                .map_err(storage_err)?;
        }

        // Incremental migration: add Responses API support override to instances.
        // Nullable — most instances inherit from template or auto-detect.
        let has_instance_responses_api = connection
            .prepare("PRAGMA table_info(provider_instances)")
            .and_then(|mut stmt| {
                let cols = stmt
                    .query_map([], |row| row.get::<_, String>(1))?
                    .collect::<rusqlite::Result<Vec<String>>>()?;
                Ok(cols.iter().any(|c| c == "responses_api"))
            })
            .map_err(storage_err)?;
        if !has_instance_responses_api {
            connection
                .execute(
                    "ALTER TABLE provider_instances ADD COLUMN responses_api TEXT",
                    [],
                )
                .map_err(storage_err)?;
        }

        // Backfill: copy responses_api from template to instances where NULL.
        // Runs once after migration; ensures the hot path never needs a
        // template lookup to resolve Responses API support.
        let _ = connection.execute(
            "UPDATE provider_instances
               SET responses_api = (
                   SELECT t.responses_api
                     FROM agent_provider_templates t
                    WHERE t.id = provider_instances.template_id
               )
             WHERE responses_api IS NULL
               AND template_id IS NOT NULL
               AND (SELECT t.responses_api
                      FROM agent_provider_templates t
                     WHERE t.id = provider_instances.template_id) IS NOT NULL",
            [],
        );

        // Incremental migration: collapse legacy duplicate (instance, model_name)
        // rows, then enforce uniqueness going forward. Early builds inserted
        // models without a uniqueness guard, so an instance could accumulate
        // several rows sharing one model_name. set_models keys off model_name
        // and used to fold those into a single in-memory entry, making the
        // duplicates undeletable (deleting the name removed only the survivor;
        // the rest stayed, and no error surfaced because runtimes typically
        // referenced a different duplicate than the survivor). The helper keeps
        // a runtime-referenced row per group so cleanup never orphans a runtime.
        self.dedup_model_rows(&connection)?;
        connection
            .execute(
                "CREATE UNIQUE INDEX IF NOT EXISTS ux_models_instance_name
                 ON models(provider_instance_id, model_name)",
                [],
            )
            .map_err(storage_err)?;

        // Incremental migration: add denormalized name columns to request_logs
        // so each log record is self-contained (readable even if referenced
        // entities are later deleted or renamed). Backfill from current data.
        let has_req_names = connection
            .prepare("PRAGMA table_info(request_logs)")
            .and_then(|mut stmt| {
                let cols = stmt
                    .query_map([], |row| row.get::<_, String>(1))?
                    .collect::<rusqlite::Result<Vec<String>>>()?;
                Ok(cols.iter().any(|c| c == "agent_name"))
            })
            .map_err(storage_err)?;
        if !has_req_names {
            for col in &["agent_name", "runtime_name", "provider_name", "model_name"] {
                connection
                    .execute(
                        &format!("ALTER TABLE request_logs ADD COLUMN {} TEXT", col),
                        [],
                    )
                    .map_err(storage_err)?;
            }
            // Best-effort backfill from current entity tables.
            let _ = connection.execute(
                "UPDATE request_logs
                   SET runtime_name = (SELECT r.name FROM runtimes r WHERE r.id = request_logs.runtime_id),
                       provider_name = (SELECT p.name FROM provider_instances p WHERE p.id = request_logs.provider_instance_id),
                       model_name = COALESCE(
                         (SELECT m.display_name FROM models m WHERE m.id = request_logs.model_id),
                         (SELECT m.model_name FROM models m WHERE m.id = request_logs.model_id))
                 WHERE runtime_name IS NULL",
                [],
            );
        }

        // Incremental migration: add token usage columns to request_logs.
        // All nullable — error responses and OpenAI-compatible providers
        // (which lack cache fields) will have NULLs.
        let token_cols: HashSet<String> = connection
            .prepare("PRAGMA table_info(request_logs)")
            .and_then(|mut stmt| {
                let cols = stmt
                    .query_map([], |row| row.get::<_, String>(1))?
                    .collect::<rusqlite::Result<Vec<String>>>()?;
                Ok(cols.into_iter().collect())
            })
            .map_err(storage_err)?;
        for col in [
            "input_tokens",
            "output_tokens",
            "cache_creation_input_tokens",
            "cache_read_input_tokens",
        ] {
            if !token_cols.contains(col) {
                connection
                    .execute(
                        &format!("ALTER TABLE request_logs ADD COLUMN {col} INTEGER"),
                        [],
                    )
                    .map_err(storage_err)?;
            }
        }

        // Incremental migration: add cache event counts and metric source.
        // Token columns tell "how many tokens"; count columns tell "how many
        // requests created cache or hit cache", and source records where the
        // upstream usage metadata came from.
        let cache_metric_cols: HashSet<String> = connection
            .prepare("PRAGMA table_info(request_logs)")
            .and_then(|mut stmt| {
                stmt.query_map([], |row| row.get::<_, String>(1))?
                    .collect::<rusqlite::Result<HashSet<String>>>()
            })
            .map_err(storage_err)?;
        for (col, ty) in [
            ("usage_source", "TEXT"),
            ("trace_json", "TEXT"),
            ("session_id", "TEXT"),
            ("agent_id", "TEXT"),
            ("runtime_id", "TEXT"),
            ("provider_instance_id", "TEXT"),
            ("model_id", "TEXT"),
            ("request_path", "TEXT"),
            ("status_code", "INTEGER"),
            ("duration_ms", "INTEGER"),
            ("error_message", "TEXT"),
            ("project_id", "TEXT"),
            ("project_name", "TEXT"),
            ("project_path", "TEXT"),
            ("conversation_id", "TEXT"),
            ("conversation_name", "TEXT"),
            ("turn_id", "TEXT"),
            ("turn_index", "INTEGER"),
            ("turn_name", "TEXT"),
            ("activity_id", "TEXT"),
            ("activity_type", "TEXT"),
            ("activity_name", "TEXT"),
            ("correlation_id", "TEXT"),
            ("cache_creation_count", "INTEGER"),
            ("cache_hit_count", "INTEGER"),
            ("cache_source", "TEXT"),
            ("local_cache_eligible_tokens", "INTEGER"),
            ("local_cache_reused_tokens", "INTEGER"),
            ("local_cache_new_tokens", "INTEGER"),
            ("local_cache_hit_count", "INTEGER"),
            ("local_cache_source", "TEXT"),
            ("message_input_tokens", "INTEGER"),
            ("tool_definition_input_tokens", "INTEGER"),
            ("tool_result_input_tokens", "INTEGER"),
            ("other_input_tokens", "INTEGER"),
            ("input_breakdown_source", "TEXT"),
        ] {
            if !cache_metric_cols.contains(col) {
                connection
                    .execute(
                        &format!("ALTER TABLE request_logs ADD COLUMN {col} {ty}"),
                        [],
                    )
                    .map_err(storage_err)?;
            }
        }
        connection
            .execute(
                "CREATE INDEX IF NOT EXISTS idx_request_logs_project ON request_logs(project_id)",
                [],
            )
            .map_err(storage_err)?;
        // Older gateway builds synthesized cache metrics from an in-memory
        // request fingerprint when providers did not report cache usage. That
        // made ordinary input tokens appear as cache creation tokens and almost
        // never produced hits for real conversations. Clear only those synthetic
        // rows; provider-reported cache metrics remain intact.
        connection
            .execute(
                "UPDATE request_logs
                   SET cache_creation_input_tokens = NULL,
                       cache_read_input_tokens = NULL,
                       cache_creation_count = NULL,
                       cache_hit_count = NULL,
                       cache_source = NULL
                 WHERE cache_source = 'gateway'",
                [],
            )
            .map_err(storage_err)?;
        connection
            .execute(
                "CREATE INDEX IF NOT EXISTS idx_request_logs_activity
                 ON request_logs(activity_id)",
                [],
            )
            .map_err(storage_err)?;
        connection
            .execute(
                "CREATE INDEX IF NOT EXISTS idx_request_logs_conversation
                 ON request_logs(conversation_id)",
                [],
            )
            .map_err(storage_err)?;
        connection
            .execute(
                "CREATE INDEX IF NOT EXISTS idx_request_logs_turn ON request_logs(turn_id)",
                [],
            )
            .map_err(storage_err)?;

        Ok(())
    }

    /// Remove duplicate `(provider_instance_id, model_name)` rows, keeping one
    /// survivor per group so the `ux_models_instance_name` unique index can be
    /// created. The survivor is a row whose `id` a runtime references (so
    /// cleanup never orphans a `runtimes.model_id`); otherwise the oldest by
    /// `created_at`. Any runtime pointing at a doomed duplicate is reassigned
    /// to the survivor first. Idempotent — a clean DB is a no-op.
    fn dedup_model_rows(&self, connection: &Connection) -> Result<()> {
        // Fast path: nothing to do if no group has > 1 row.
        let dup_groups: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM (
                   SELECT 1 FROM models
                   GROUP BY provider_instance_id, model_name
                   HAVING COUNT(*) > 1
                 )",
                [],
                |row| row.get(0),
            )
            .map_err(storage_err)?;
        if dup_groups == 0 {
            return Ok(());
        }

        // Every model_id some runtime references (across all instances — model
        // ids are globally unique UUIDs).
        let referenced: HashSet<String> = {
            let mut stmt = connection
                .prepare("SELECT DISTINCT model_id FROM runtimes WHERE model_id IS NOT NULL")
                .map_err(storage_err)?;
            let rows = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(storage_err)?;
            rows.filter_map(|r| r.ok()).collect()
        };

        // (id, instance_id, model_name, created_at) for every model row.
        let mut rows: Vec<(String, String, String, String)> = Vec::new();
        {
            let mut stmt = connection
                .prepare("SELECT id, provider_instance_id, model_name, created_at FROM models")
                .map_err(storage_err)?;
            let queried = stmt
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                    ))
                })
                .map_err(storage_err)?;
            for r in queried {
                if let Ok(row) = r {
                    rows.push(row);
                }
            }
        }

        // Sort so each group's survivor lands first: referenced rows before
        // non-referenced, then oldest first. `entry().or_insert_*` keeps the
        // first seen per (instance, name) key.
        rows.sort_by(|a, b| {
            let a_ref = referenced.contains(&a.0);
            let b_ref = referenced.contains(&b.0);
            b_ref.cmp(&a_ref).then_with(|| a.3.cmp(&b.3))
        });

        let mut survivor: HashMap<(String, String), String> = HashMap::new();
        for r in &rows {
            let key = (r.1.clone(), r.2.clone());
            survivor.entry(key).or_insert_with(|| r.0.clone());
        }

        // Doomed rows → their group's survivor (for runtime reassignment).
        let mut doomed: Vec<(String, String)> = Vec::new();
        for r in &rows {
            let key = (r.1.clone(), r.2.clone());
            let surv = survivor.get(&key).expect("every group has a survivor");
            if &r.0 != surv {
                doomed.push((r.0.clone(), surv.clone()));
            }
        }
        if doomed.is_empty() {
            return Ok(());
        }

        // `connection` is a `&Connection` (borrowed from the lock guard in
        // migrate), so use explicit BEGIN/COMMIT — `Connection::transaction`
        // needs `&mut`.
        connection.execute("BEGIN", []).map_err(storage_err)?;
        let outcome: Result<()> = {
            let mut reassign = connection
                .prepare("UPDATE runtimes SET model_id = ?2 WHERE model_id = ?1")
                .map_err(storage_err)?;
            let mut delete = connection
                .prepare("DELETE FROM models WHERE id = ?1")
                .map_err(storage_err)?;
            for (doomed_id, surv_id) in &doomed {
                reassign
                    .execute(params![doomed_id, surv_id])
                    .map_err(storage_err)?;
                delete.execute(params![doomed_id]).map_err(storage_err)?;
            }
            Ok(())
        };
        match outcome {
            Ok(()) => {
                connection.execute("COMMIT", []).map_err(storage_err)?;
                Ok(())
            }
            Err(err) => {
                let _ = connection.execute("ROLLBACK", []);
                Err(err)
            }
        }
    }

    // ── Agents ──────────────────────────────────────────────────────────

    /// Fetch a model by (provider_instance_id, model_name). Used after an
    /// `ON CONFLICT` upsert, where the persisted `id` may be the pre-existing
    /// row's id rather than the freshly generated one.
    async fn get_model_by_name(
        &self,
        provider_instance_id: &str,
        model_name: &str,
    ) -> Result<Model> {
        let connection = self.connection.lock().map_err(lock_err)?;
        connection
            .query_row(
                "SELECT id, provider_instance_id, display_name, model_name, capability_tags,
                        context_window, support_stream, support_tool, support_vision, enabled
                 FROM models
                 WHERE provider_instance_id = ?1 AND model_name = ?2",
                params![provider_instance_id, model_name],
                row_to_model,
            )
            .map_err(|err| not_found_or(err, "model", model_name))
    }

    /// Insert an agent if its id does not already exist (idempotent seed).
    pub fn upsert_agent(&self, agent: &Agent) -> Result<()> {
        let connection = self.connection.lock().map_err(lock_err)?;
        let now = Utc::now().to_rfc3339();
        connection
            .execute(
                "INSERT INTO agents
                   (id, name, command, protocol_type, base_url_env, api_key_env, enabled, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)
                 ON CONFLICT(id) DO UPDATE SET
                   name = excluded.name,
                   command = excluded.command,
                   protocol_type = excluded.protocol_type,
                   base_url_env = excluded.base_url_env,
                   api_key_env = excluded.api_key_env,
                   enabled = excluded.enabled,
                   updated_at = excluded.updated_at",
                params![
                    &agent.id,
                    &agent.name,
                    &agent.command,
                    agent.protocol_type.as_str(),
                    &agent.base_url_env,
                    &agent.api_key_env,
                    agent.enabled as i64,
                    &now,
                ],
            )
            .map_err(storage_err)?;
        Ok(())
    }

    // ── Template persistence (used by the template crate) ───────────────

    pub fn template_version(&self, template_type: &str) -> Result<Option<i64>> {
        let connection = self.connection.lock().map_err(lock_err)?;
        connection
            .query_row(
                "SELECT version FROM template_versions WHERE template_type = ?1",
                params![template_type],
                |row| row.get::<_, i64>(0),
            )
            .optional()
            .map_err(storage_err)
    }

    pub fn set_template_version(&self, template_type: &str, version: i64) -> Result<()> {
        let connection = self.connection.lock().map_err(lock_err)?;
        let now = Utc::now().to_rfc3339();
        connection
            .execute(
                "INSERT INTO template_versions (template_type, version, updated_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(template_type) DO UPDATE SET
                   version = excluded.version, updated_at = excluded.updated_at",
                params![template_type, version, &now],
            )
            .map_err(storage_err)?;
        Ok(())
    }

    /// Upsert a template by id. User instances are never touched (原则: 升级模板不影响用户配置).
    pub fn upsert_template(&self, template: &ProviderTemplate) -> Result<()> {
        let connection = self.connection.lock().map_err(lock_err)?;
        let now = Utc::now().to_rfc3339();
        let preset_json = serde_json::to_string(&template.preset_models).map_err(json_err)?;
        let responses_api_str = template.responses_api.map(|r| r.as_str().to_string());
        connection
            .execute(
                "INSERT INTO agent_provider_templates
                   (id, agent_id, name, logo, website, provider_type, protocol_type, default_base_url,
                    auth_type, auth_header, model_discovery_type, model_discovery_path,
                    preset_models_json, enabled, version, responses_api, created_at, updated_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?17)
                 ON CONFLICT(id) DO UPDATE SET
                   agent_id = excluded.agent_id,
                   name = excluded.name,
                   logo = excluded.logo,
                   website = excluded.website,
                   provider_type = excluded.provider_type,
                   protocol_type = excluded.protocol_type,
                   default_base_url = excluded.default_base_url,
                   auth_type = excluded.auth_type,
                   auth_header = excluded.auth_header,
                   model_discovery_type = excluded.model_discovery_type,
                   model_discovery_path = excluded.model_discovery_path,
                   preset_models_json = excluded.preset_models_json,
                   enabled = excluded.enabled,
                   version = excluded.version,
                   responses_api = excluded.responses_api,
                   updated_at = excluded.updated_at",
                params![
                    &template.id,
                    &template.agent_id,
                    &template.name,
                    &template.logo,
                    &template.website,
                    &template.provider_type,
                    template.protocol_type.as_str(),
                    &template.default_base_url,
                    &template.auth_type,
                    &template.auth_header,
                    template.model_discovery_type.as_str(),
                    &template.model_discovery_path,
                    &preset_json,
                    template.enabled as i64,
                    template.version,
                    &responses_api_str,
                    &now,
                ],
            )
            .map_err(storage_err)?;
        Ok(())
    }

    // ── Request logs (Gateway observability) ────────────────────────────

    /// Append a request log row. Returns the generated log id (needed for
    /// two-phase streaming logs where tokens are filled in later via
    /// [`update_request_log_tokens`]).
    pub fn record_request_log(&self, log: &NewRequestLog) -> Result<String> {
        let connection = self.connection.lock().map_err(lock_err)?;
        let id = Uuid::new_v4().to_string();
        let now = Utc::now().to_rfc3339();
        connection
            .execute(
                "INSERT INTO request_logs
                   (id, project_id, project_name, project_path,
                    session_id, conversation_id, conversation_name,
                    turn_id, turn_index, turn_name,
                    activity_id, activity_type, activity_name, correlation_id,
                    agent_id, agent_name, runtime_id, runtime_name,
                    provider_instance_id, provider_name, model_id, model_name,
                    request_path, status_code, duration_ms, error_message,
                    input_tokens, output_tokens, cache_creation_input_tokens,
                    cache_read_input_tokens, cache_creation_count, cache_hit_count,
                    cache_source, local_cache_eligible_tokens, local_cache_reused_tokens,
                    local_cache_new_tokens, local_cache_hit_count, local_cache_source,
                    message_input_tokens, tool_definition_input_tokens,
                    tool_result_input_tokens, other_input_tokens, input_breakdown_source,
                    created_at, usage_source, trace_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28, ?29, ?30, ?31, ?32, ?33, ?34, ?35, ?36, ?37, ?38, ?39, ?40, ?41, ?42, ?43, ?44, ?45, ?46)",
                params![
                    &id,
                    &log.project_id,
                    &log.project_name,
                    &log.project_path,
                    &log.session_id,
                    &log.conversation_id,
                    &log.conversation_name,
                    &log.turn_id,
                    &log.turn_index,
                    &log.turn_name,
                    &log.activity_id,
                    &log.activity_type,
                    &log.activity_name,
                    &log.correlation_id,
                    &log.agent_id,
                    &log.agent_name,
                    &log.runtime_id,
                    &log.runtime_name,
                    &log.provider_instance_id,
                    &log.provider_name,
                    &log.model_id,
                    &log.model_name,
                    &log.request_path,
                    &log.status_code,
                    &log.duration_ms,
                    &log.error_message,
                    &log.input_tokens,
                    &log.output_tokens,
                    &log.cache_creation_input_tokens,
                    &log.cache_read_input_tokens,
                    &log.cache_creation_count,
                    &log.cache_hit_count,
                    &log.cache_source,
                    &log.local_cache_eligible_tokens,
                    &log.local_cache_reused_tokens,
                    &log.local_cache_new_tokens,
                    &log.local_cache_hit_count,
                    &log.local_cache_source,
                    &log.message_input_tokens,
                    &log.tool_definition_input_tokens,
                    &log.tool_result_input_tokens,
                    &log.other_input_tokens,
                    &log.input_breakdown_source,
                    &now,
                    log.usage_source.as_deref().unwrap_or("missing"),
                    log.trace.as_ref().map(serde_json::to_string).transpose().map_err(storage_err)?,
                ],
            )
            .map_err(storage_err)?;
        Ok(id)
    }

    /// Phase 2 of two-phase streaming log: fill in token counts after the
    /// stream has completed. No-op if `id` does not exist.
    pub fn update_request_log_tokens(&self, id: &str, usage: &TokenUsage) -> Result<()> {
        let connection = self.connection.lock().map_err(lock_err)?;
        connection
            .execute(
                "UPDATE request_logs
                    SET input_tokens = ?1,
                        output_tokens = ?2,
                        cache_creation_input_tokens = ?3,
                        cache_read_input_tokens = ?4,
                        cache_creation_count = ?5,
                        cache_hit_count = ?6,
                        cache_source = ?7,
                        local_cache_eligible_tokens = ?8,
                        local_cache_reused_tokens = ?9,
                        local_cache_new_tokens = ?10,
                        local_cache_hit_count = ?11,
                        local_cache_source = ?12,
                        message_input_tokens = ?13,
                        tool_definition_input_tokens = ?14,
                        tool_result_input_tokens = ?15,
                        other_input_tokens = ?16,
                        input_breakdown_source = ?17, usage_source = ?19,
                        trace_json = COALESCE(?20, trace_json)
                  WHERE id = ?18",
                params![
                    &usage.input_tokens,
                    &usage.output_tokens,
                    &usage.cache_creation_input_tokens,
                    &usage.cache_read_input_tokens,
                    &usage.cache_creation_count,
                    &usage.cache_hit_count,
                    &usage.cache_source,
                    &usage.local_cache_eligible_tokens,
                    &usage.local_cache_reused_tokens,
                    &usage.local_cache_new_tokens,
                    &usage.local_cache_hit_count,
                    &usage.local_cache_source,
                    &usage.message_input_tokens,
                    &usage.tool_definition_input_tokens,
                    &usage.tool_result_input_tokens,
                    &usage.other_input_tokens,
                    &usage.input_breakdown_source,
                    id,
                    usage.usage_source.as_deref().unwrap_or("missing"),
                    usage
                        .trace
                        .as_ref()
                        .map(serde_json::to_string)
                        .transpose()
                        .map_err(storage_err)?,
                ],
            )
            .map_err(storage_err)?;
        Ok(())
    }

    /// Convert a local YYYY-MM-DD date range to UTC ISO boundaries,
    /// accounting for the user's timezone offset (minutes from JS `getTimezoneOffset()`).
    /// Returns `(start_utc, end_utc)` where the SQL clause should be
    /// `created_at >= start AND created_at < end`.
    fn date_range_to_utc(
        date_start: Option<&str>,
        date_end: Option<&str>,
        tz_offset_minutes: Option<i32>,
    ) -> (Option<String>, Option<String>) {
        let boundary = |value: &str, is_end: bool| {
            let date = NaiveDate::parse_from_str(value, "%Y-%m-%d").ok()?;
            let date = if is_end { date.succ_opt()? } else { date };
            Some(midnight_utc(date, tz_offset_minutes).to_rfc3339())
        };
        (
            date_start.and_then(|s| boundary(s, false)),
            date_end.and_then(|s| boundary(s, true)),
        )
    }

    /// List request logs (newest first) with pagination and optional filters.
    pub fn list_request_logs(
        &self,
        limit: i64,
        offset: i64,
        date_start: Option<&str>,
        date_end: Option<&str>,
        status: Option<&str>,
        tz_offset_minutes: Option<i32>,
    ) -> Result<Vec<RequestLog>> {
        self.list_scoped_requests(
            limit,
            offset,
            date_start,
            date_end,
            status,
            tz_offset_minutes,
            &RequestScope::default(),
        )
    }

    const REQUEST_COLUMNS: &'static str = "SELECT id, project_id, project_name, project_path,
                    session_id, conversation_id, conversation_name,
                    turn_id, turn_index, turn_name,
                    activity_id, activity_type, activity_name, correlation_id,
                    agent_id, agent_name, runtime_id, runtime_name,
                    provider_instance_id, provider_name, model_id, model_name,
                    request_path, status_code, duration_ms, error_message,
                    input_tokens, output_tokens, cache_creation_input_tokens,
                    cache_read_input_tokens, cache_creation_count, cache_hit_count,
                    cache_source, local_cache_eligible_tokens, local_cache_reused_tokens,
                    local_cache_new_tokens, local_cache_hit_count, local_cache_source,
                    message_input_tokens, tool_definition_input_tokens,
                    tool_result_input_tokens, other_input_tokens, input_breakdown_source,
                    created_at, usage_source, estimated_input_tokens, estimated_output_tokens,
                    currency, amount, trace_json
             FROM priced_requests";

    pub fn conversation_requests(&self, agent: &str, session: &str) -> Result<Vec<RequestLog>> {
        // CLI requests use the launcher ID in session_id. Never include sibling
        // conversations merely because they shared a launcher.
        let connection = self.connection.lock().map_err(lock_err)?;
        let sql = format!(
            "{} WHERE agent_id = ?1 AND
             (CASE WHEN correlation_id GLOB 'thread:*' THEN correlation_id = 'thread:' || ?2
              ELSE conversation_id = ?2 OR (conversation_id IS NULL AND session_id = ?2) END)
             ORDER BY created_at DESC, id DESC",
            Self::REQUEST_COLUMNS
        );
        let mut stmt = connection.prepare(&sql).map_err(storage_err)?;
        let rows = stmt
            .query_map(params![agent, session], row_to_request_log)
            .map_err(storage_err)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage_err)
    }

    pub fn list_scoped_requests(
        &self,
        limit: i64,
        offset: i64,
        date_start: Option<&str>,
        date_end: Option<&str>,
        status: Option<&str>,
        tz_offset_minutes: Option<i32>,
        scope: &RequestScope,
    ) -> Result<Vec<RequestLog>> {
        let connection = self.connection.lock().map_err(lock_err)?;
        let mut sql = String::from(Self::REQUEST_COLUMNS);
        let (start_utc, end_utc) = Self::date_range_to_utc(date_start, date_end, tz_offset_minutes);
        let mut conditions = Vec::new();
        if start_utc.is_some() {
            conditions.push("created_at >= ?");
        }
        if end_utc.is_some() {
            conditions.push("created_at < ?");
        }
        if status.is_some() {
            conditions.push(
                "(CASE WHEN ? = 'success' THEN (status_code IS NOT NULL AND status_code >= 200 AND status_code < 400)
                       WHEN ? = 'error' THEN (status_code IS NULL OR status_code < 200 OR status_code >= 400)
                       ELSE 1 END)",
            );
        }
        conditions.extend(scope.filters().map(|(clause, _)| clause));
        if !conditions.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&conditions.join(" AND "));
        }
        sql.push_str(" ORDER BY created_at DESC, id DESC LIMIT ? OFFSET ?");

        let mut stmt = connection.prepare(&sql).map_err(storage_err)?;

        // Build params in the same order as conditions were added.
        let mut dynamic_params: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();
        if let Some(s) = start_utc {
            dynamic_params.push(Box::new(s));
        }
        if let Some(e) = end_utc {
            dynamic_params.push(Box::new(e));
        }
        if let Some(st) = status {
            dynamic_params.push(Box::new(st.to_string()));
            dynamic_params.push(Box::new(st.to_string()));
        }
        for (_, value) in scope.filters() {
            dynamic_params.push(Box::new(value.clone()));
        }
        dynamic_params.push(Box::new(limit));
        dynamic_params.push(Box::new(offset));

        let params_refs: Vec<&dyn rusqlite::types::ToSql> =
            dynamic_params.iter().map(|p| p.as_ref()).collect();
        let rows = stmt
            .query_map(params_refs.as_slice(), row_to_request_log)
            .map_err(storage_err)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage_err)
    }

    /// Count request logs with optional filters (for pagination).
    pub fn count_request_logs(
        &self,
        date_start: Option<&str>,
        date_end: Option<&str>,
        status: Option<&str>,
        tz_offset_minutes: Option<i32>,
    ) -> Result<i64> {
        self.count_scoped_requests(
            date_start,
            date_end,
            status,
            tz_offset_minutes,
            &RequestScope::default(),
        )
    }

    pub fn count_scoped_requests(
        &self,
        date_start: Option<&str>,
        date_end: Option<&str>,
        status: Option<&str>,
        tz_offset_minutes: Option<i32>,
        scope: &RequestScope,
    ) -> Result<i64> {
        let connection = self.connection.lock().map_err(lock_err)?;
        let mut sql = String::from("SELECT COUNT(*) FROM request_logs");
        let (start_utc, end_utc) = Self::date_range_to_utc(date_start, date_end, tz_offset_minutes);
        let mut conditions = Vec::new();
        if start_utc.is_some() {
            conditions.push("created_at >= ?");
        }
        if end_utc.is_some() {
            conditions.push("created_at < ?");
        }
        if status.is_some() {
            conditions.push(
                "(CASE WHEN ? = 'success' THEN (status_code IS NOT NULL AND status_code >= 200 AND status_code < 400)
                       WHEN ? = 'error' THEN (status_code IS NULL OR status_code < 200 OR status_code >= 400)
                       ELSE 1 END)",
            );
        }
        conditions.extend(scope.filters().map(|(clause, _)| clause));
        if !conditions.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&conditions.join(" AND "));
        }

        let mut stmt = connection.prepare(&sql).map_err(storage_err)?;
        let mut dynamic_params: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();
        if let Some(s) = start_utc {
            dynamic_params.push(Box::new(s));
        }
        if let Some(e) = end_utc {
            dynamic_params.push(Box::new(e));
        }
        if let Some(st) = status {
            dynamic_params.push(Box::new(st.to_string()));
            dynamic_params.push(Box::new(st.to_string()));
        }
        for (_, value) in scope.filters() {
            dynamic_params.push(Box::new(value.clone()));
        }
        let params_refs: Vec<&dyn rusqlite::types::ToSql> =
            dynamic_params.iter().map(|p| p.as_ref()).collect();
        stmt.query_row(params_refs.as_slice(), |row| row.get(0))
            .map_err(storage_err)
    }

    /// Aggregated stats for request logs within a date range (ignores status filter).
    pub fn get_request_log_stats(
        &self,
        date_start: Option<&str>,
        date_end: Option<&str>,
        tz_offset_minutes: Option<i32>,
    ) -> Result<agentacle_core::RequestLogStats> {
        let connection = self.connection.lock().map_err(lock_err)?;
        let mut sql = String::from(
            "SELECT COUNT(*),
                    COALESCE(SUM(CASE WHEN status_code IS NOT NULL AND status_code >= 200 AND status_code < 400 THEN 1 ELSE 0 END), 0),
                    AVG(duration_ms)
             FROM request_logs",
        );
        let (start_utc, end_utc) = Self::date_range_to_utc(date_start, date_end, tz_offset_minutes);
        let mut conditions = Vec::new();
        if start_utc.is_some() {
            conditions.push("created_at >= ?");
        }
        if end_utc.is_some() {
            conditions.push("created_at < ?");
        }
        if !conditions.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&conditions.join(" AND "));
        }

        let mut stmt = connection.prepare(&sql).map_err(storage_err)?;
        let mut dynamic_params: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();
        if let Some(s) = start_utc {
            dynamic_params.push(Box::new(s));
        }
        if let Some(e) = end_utc {
            dynamic_params.push(Box::new(e));
        }
        let params_refs: Vec<&dyn rusqlite::types::ToSql> =
            dynamic_params.iter().map(|p| p.as_ref()).collect();
        stmt.query_row(params_refs.as_slice(), |row| {
            Ok(agentacle_core::RequestLogStats {
                total: row.get(0)?,
                success_count: row.get(1)?,
                avg_latency_ms: row.get(2)?,
            })
        })
        .map_err(storage_err)
    }

    // ── Activity logs (audit trail) ────────────────────────────────────

    /// Append an activity log entry (audit trail for user operations).
    pub fn record_activity_log(&self, log: &NewActivityLog) -> Result<()> {
        let connection = self.connection.lock().map_err(lock_err)?;
        let id = Uuid::new_v4().to_string();
        let now = Utc::now().to_rfc3339();
        connection
            .execute(
                "INSERT INTO activity_logs
                   (id, action, target_type, target_id, target_name, detail, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    &id,
                    &log.action,
                    &log.target_type,
                    &log.target_id,
                    &log.target_name,
                    &log.detail,
                    &now,
                ],
            )
            .map_err(storage_err)?;
        Ok(())
    }

    /// List the most recent activity logs (newest first), with pagination.
    pub fn list_activity_logs(&self, limit: i64, offset: i64) -> Result<Vec<ActivityLog>> {
        let connection = self.connection.lock().map_err(lock_err)?;
        let mut stmt = connection
            .prepare(
                "SELECT id, action, target_type, target_id, target_name, detail, created_at
                 FROM activity_logs ORDER BY created_at DESC LIMIT ?1 OFFSET ?2",
            )
            .map_err(storage_err)?;
        let rows = stmt
            .query_map(params![limit, offset], row_to_activity_log)
            .map_err(storage_err)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage_err)
    }

    /// Count total activity log entries.
    pub fn count_activity_logs(&self) -> Result<i64> {
        let connection = self.connection.lock().map_err(lock_err)?;
        connection
            .query_row("SELECT COUNT(*) FROM activity_logs", [], |row| row.get(0))
            .map_err(storage_err)
    }

    // ── Conversations served through the gateway ──

    /// Remember that an agent conversation (by the id the agent itself uses)
    /// ran through an Agentacle gateway. The session center continues such
    /// a conversation the same way, instead of on the agent's own login,
    /// which may be a different provider, account and bill.
    pub fn note_gateway_conversation(&self, agent_id: &str, session_id: &str) -> Result<()> {
        let connection = self.connection.lock().map_err(lock_err)?;
        connection
            .execute(
                "INSERT INTO gateway_conversations (agent_id, session_id, last_seen)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(agent_id, session_id) DO UPDATE SET last_seen = excluded.last_seen",
                params![agent_id, session_id, Utc::now().to_rfc3339()],
            )
            .map_err(storage_err)?;
        Ok(())
    }

    pub fn gateway_served(&self, agent_id: &str, session_id: &str) -> Result<bool> {
        let connection = self.connection.lock().map_err(lock_err)?;
        connection
            .query_row(
                "SELECT 1 FROM gateway_conversations WHERE agent_id = ?1 AND session_id = ?2",
                params![agent_id, session_id],
                |_| Ok(()),
            )
            .optional()
            .map(|row| row.is_some())
            .map_err(storage_err)
    }

    // ── Guardrail accounting ──────────────────────

    /// Tokens used since `since` (all agents, or one project). Counts
    /// everything the provider processed: fresh input, output, and cached
    /// input in both directions.
    pub fn tokens_since(&self, since: DateTime<Utc>, project_id: Option<&str>) -> Result<i64> {
        let connection = self.connection.lock().map_err(lock_err)?;
        let total = "COALESCE(SUM(COALESCE(input_tokens, 0) + COALESCE(output_tokens, 0)
             + COALESCE(cache_creation_input_tokens, 0) + COALESCE(cache_read_input_tokens, 0)), 0)";
        let since = since.to_rfc3339();
        match project_id {
            Some(project_id) => connection.query_row(
                &format!(
                    "SELECT {total} FROM request_logs WHERE created_at >= ?1 AND project_id = ?2"
                ),
                params![since, project_id],
                |row| row.get(0),
            ),
            None => connection.query_row(
                &format!("SELECT {total} FROM request_logs WHERE created_at >= ?1"),
                params![since],
                |row| row.get(0),
            ),
        }
        .map_err(storage_err)
    }

    // ── Log retention ──────────────────────────────────────────────────

    /// Delete request and activity log rows older than `days` days.
    /// Returns the total number of deleted rows. Best-effort — call and ignore.
    pub fn prune_old_logs(&self, days: i64) -> Result<usize> {
        let cutoff = (Utc::now() - Duration::days(days)).to_rfc3339();
        let connection = self.connection.lock().map_err(lock_err)?;
        let req_deleted = connection
            .execute(
                "DELETE FROM request_logs WHERE created_at < ?1",
                params![&cutoff],
            )
            .map_err(storage_err)?;
        let act_deleted = connection
            .execute(
                "DELETE FROM activity_logs WHERE created_at < ?1",
                params![&cutoff],
            )
            .map_err(storage_err)?;
        Ok(req_deleted + act_deleted)
    }

    // ── Usage analytics ────────────────────────────────────────────────

    /// Fetch distinct dimension values from request_logs for filter dropdowns.
    pub fn get_filter_options(&self) -> Result<FilterOptions> {
        let connection = self.connection.lock().map_err(lock_err)?;
        Ok(FilterOptions {
            agents: distinct_col(&connection, "agent_name")?,
            providers: distinct_col(&connection, "provider_name")?,
            models: distinct_col(&connection, "model_name")?,
            runtimes: distinct_col(&connection, "runtime_name")?,
        })
    }

    /// Aggregated usage summary for KPI cards, respecting dimension filters.
    pub fn get_usage_summary(&self, filters: &UsageFilters) -> Result<UsageSummary> {
        let connection = self.connection.lock().map_err(lock_err)?;
        let (where_sql, where_params) = build_filters_sql(filters);

        let sql = format!(
            "SELECT
               COALESCE(SUM(COALESCE(input_tokens, 0)), 0),
               COALESCE(SUM(COALESCE(output_tokens, 0)), 0),
               COALESCE(SUM(COALESCE(cache_creation_input_tokens, 0)), 0),
               COALESCE(SUM(COALESCE(cache_read_input_tokens, 0)), 0),
               COALESCE(SUM(COALESCE(cache_creation_count, 0)), 0),
               COALESCE(SUM(COALESCE(cache_hit_count, 0)), 0),
               COALESCE(SUM(COALESCE(local_cache_eligible_tokens, 0)), 0),
               COALESCE(SUM(COALESCE(local_cache_reused_tokens, 0)), 0),
               COALESCE(SUM(COALESCE(local_cache_new_tokens, 0)), 0),
               COALESCE(SUM(COALESCE(local_cache_hit_count, 0)), 0),
               COALESCE(SUM(COALESCE(message_input_tokens, 0)), 0),
               COALESCE(SUM(COALESCE(tool_definition_input_tokens, 0)), 0),
               COALESCE(SUM(COALESCE(tool_result_input_tokens, 0)), 0),
               COALESCE(SUM(COALESCE(other_input_tokens, 0)), 0),
               COALESCE(SUM(CASE
                 WHEN cache_read_input_tokens IS NOT NULL OR cache_creation_input_tokens IS NOT NULL
                      THEN COALESCE(input_tokens, 0)+COALESCE(cache_creation_input_tokens,0)+COALESCE(cache_read_input_tokens,0)
                 ELSE 0
               END), 0),
               COUNT(*),
               COUNT(CASE WHEN cache_read_input_tokens IS NOT NULL OR cache_creation_input_tokens IS NOT NULL
                               OR cache_creation_count IS NOT NULL OR cache_hit_count IS NOT NULL THEN 1 END),
               COUNT(local_cache_eligible_tokens),
               COUNT(CASE WHEN usage_source='reported' THEN 1 END),
               COUNT(CASE WHEN usage_source='estimated' THEN 1 END),
               COUNT(cache_creation_input_tokens), COUNT(input_breakdown_source)
             FROM measured_requests {}",
            where_sql
        );

        let (
            ti,
            to,
            tc,
            tr,
            cc,
            hc,
            le,
            lr,
            ln,
            lhc,
            msg,
            tool_def,
            tool_result,
            other,
            cache_ti,
            cnt,
            cache_samples,
            local_samples,
            reported_requests,
            estimated_requests,
            write_samples,
            breakdown_samples,
        ) = connection
            .query_row(
                &sql,
                rusqlite::params_from_iter(where_params.iter()),
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, i64>(4)?,
                        row.get::<_, i64>(5)?,
                        row.get::<_, i64>(6)?,
                        row.get::<_, i64>(7)?,
                        row.get::<_, i64>(8)?,
                        row.get::<_, i64>(9)?,
                        row.get::<_, i64>(10)?,
                        row.get::<_, i64>(11)?,
                        row.get::<_, i64>(12)?,
                        row.get::<_, i64>(13)?,
                        row.get::<_, i64>(14)?,
                        row.get::<_, i64>(15)?,
                        row.get::<_, i64>(16)?,
                        row.get::<_, i64>(17)?,
                        row.get::<_, i64>(18)?,
                        row.get::<_, i64>(19)?,
                        row.get::<_, i64>(20)?,
                        row.get::<_, i64>(21)?,
                    ))
                },
            )
            .map_err(storage_err)?;

        let has_cache_data = cache_samples > 0 || write_samples > 0 || cc > 0 || hc > 0;
        let has_local_cache_data = local_samples > 0;
        let has_input_breakdown_data = breakdown_samples > 0;

        // Provider cache hit rate: cached-read prompt tokens / all prompt-side
        // tokens reported by cache-aware rows in the filtered set. Some
        // providers expose hits without a matching creation token counter, so
        // using only creation+read makes those rows look like a misleading
        // 100% hit rate.
        let total_prompt_side_tokens = cache_ti;
        let cache_hit_rate = if total_prompt_side_tokens > 0 {
            (tr as f64 / total_prompt_side_tokens as f64) * 100.0
        } else {
            0.0
        };
        let total_cache_events = cache_samples;
        let cache_request_hit_rate = if total_cache_events > 0 {
            (hc as f64 / total_cache_events as f64) * 100.0
        } else {
            0.0
        };
        let local_cache_reuse_rate = if le > 0 {
            (lr as f64 / le as f64) * 100.0
        } else {
            0.0
        };
        let local_cache_request_hit_rate = if local_samples > 0 {
            (lhc as f64 / local_samples as f64) * 100.0
        } else {
            0.0
        };

        Ok(UsageSummary {
            reported_requests,
            estimated_requests,
            total_input_tokens: ti,
            total_output_tokens: to,
            total_cache_creation_tokens: tc,
            total_cache_read_tokens: tr,
            total_cache_creation_count: cc,
            total_cache_hit_count: hc,
            total_local_cache_eligible_tokens: le,
            total_local_cache_reused_tokens: lr,
            total_local_cache_new_tokens: ln,
            total_local_cache_hit_count: lhc,
            total_message_input_tokens: msg,
            total_tool_definition_input_tokens: tool_def,
            total_tool_result_input_tokens: tool_result,
            total_other_input_tokens: other,
            total_requests: cnt,
            has_cache_data,
            has_local_cache_data,
            has_input_breakdown_data,
            has_anthropic_data: has_cache_data,
            cache_hit_rate,
            cache_request_hit_rate,
            local_cache_reuse_rate,
            local_cache_request_hit_rate,
        })
    }

    /// Time-series trend data, bucketed by the requested granularity.
    pub fn get_usage_trend(
        &self,
        filters: &UsageFilters,
        granularity: &TimeGranularity,
    ) -> Result<Vec<TrendPoint>> {
        let connection = self.connection.lock().map_err(lock_err)?;
        let (where_sql, where_params) = build_filters_sql(filters);

        // When a timezone offset is provided, shift the UTC `created_at` to
        // local time before bucketing so hourly/daily groups align with the
        // user's calendar day rather than the UTC day.
        let tz_modifier = match filters.tz_offset_minutes {
            offset if system_zone(offset) => "localtime".to_string(),
            Some(offset) if offset != 0 => {
                // offset = UTC − local in minutes (JS convention).
                // SQLite `datetime(x, '+N hours')` shifts x forward by N hours.
                // To go UTC → local: add (−offset / 60) hours.
                let hours = (offset as f64) / -60.0;
                format!("{:+.6} hours", hours)
            }
            _ => String::new(),
        };

        let bucket_expr = if tz_modifier.is_empty() {
            match granularity {
                TimeGranularity::Hourly => "strftime('%Y-%m-%dT%H:00:00Z', created_at)".to_string(),
                TimeGranularity::Daily => "strftime('%Y-%m-%dT00:00:00Z', created_at)".to_string(),
            }
        } else {
            match granularity {
                TimeGranularity::Hourly => format!(
                    "strftime('%Y-%m-%dT%H:00:00', datetime(created_at, '{}'))",
                    tz_modifier
                ),
                TimeGranularity::Daily => format!(
                    "strftime('%Y-%m-%dT00:00:00', datetime(created_at, '{}'))",
                    tz_modifier
                ),
            }
        };

        let sql = format!(
            "SELECT
               {bucket_expr} AS bucket,
               COALESCE(SUM(COALESCE(input_tokens, 0)), 0),
               COALESCE(SUM(COALESCE(output_tokens, 0)), 0),
               COALESCE(SUM(COALESCE(cache_creation_input_tokens, 0)), 0),
               COALESCE(SUM(COALESCE(cache_read_input_tokens, 0)), 0),
               COALESCE(SUM(COALESCE(cache_creation_count, 0)), 0),
               COALESCE(SUM(COALESCE(cache_hit_count, 0)), 0),
               COALESCE(SUM(COALESCE(local_cache_eligible_tokens, 0)), 0),
               COALESCE(SUM(COALESCE(local_cache_reused_tokens, 0)), 0),
               COALESCE(SUM(COALESCE(local_cache_new_tokens, 0)), 0),
               COALESCE(SUM(COALESCE(local_cache_hit_count, 0)), 0),
               COUNT(*),
               COALESCE(SUM(COALESCE(message_input_tokens, 0)), 0),
               COALESCE(SUM(COALESCE(tool_definition_input_tokens, 0)), 0),
               COALESCE(SUM(COALESCE(tool_result_input_tokens, 0)), 0),
               COALESCE(SUM(COALESCE(other_input_tokens, 0)), 0),
                COALESCE(SUM(CASE WHEN cache_read_input_tokens IS NOT NULL
                  OR cache_creation_input_tokens IS NOT NULL
                  THEN COALESCE(input_tokens,0)+COALESCE(cache_creation_input_tokens,0)+COALESCE(cache_read_input_tokens,0) END),0),
                COUNT(local_cache_eligible_tokens)
             FROM measured_requests {where_sql}
             GROUP BY bucket ORDER BY bucket"
        );

        let mut stmt = connection.prepare(&sql).map_err(storage_err)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(where_params.iter()), |row| {
                Ok(TrendPoint {
                    timestamp: row.get(0)?,
                    input_tokens: row.get(1)?,
                    output_tokens: row.get(2)?,
                    cache_creation_tokens: row.get(3)?,
                    cache_read_tokens: row.get(4)?,
                    cache_creation_count: row.get(5)?,
                    cache_hit_count: row.get(6)?,
                    local_cache_eligible_tokens: row.get(7)?,
                    local_cache_reused_tokens: row.get(8)?,
                    local_cache_new_tokens: row.get(9)?,
                    local_cache_hit_count: row.get(10)?,
                    request_count: row.get(11)?,
                    message_input_tokens: row.get(12)?,
                    tool_definition_input_tokens: row.get(13)?,
                    tool_result_input_tokens: row.get(14)?,
                    other_input_tokens: row.get(15)?,
                    cache_prompt_tokens: row.get(16)?,
                    context_sample_count: row.get(17)?,
                })
            })
            .map_err(storage_err)?;

        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage_err)
    }

    /// Per-provider usage totals over a filtered window, for the overview
    /// panel. Grouped by `provider_instance_id` so two instances sharing a
    /// `provider_name` across agents are never merged. Requests without an
    /// instance ID share one unnamed bucket and still count toward the total.
    pub fn get_usage_by_provider(&self, filters: &UsageFilters) -> Result<Vec<ProviderUsageRow>> {
        let connection = self.connection.lock().map_err(lock_err)?;
        let (where_sql, where_params) = build_filters_sql(filters);

        let sql = format!(
            "SELECT
               COALESCE(provider_instance_id, ''),
               COALESCE(MAX(CASE WHEN provider_instance_id <> '' THEN provider_name END), ''),
               COALESCE(MAX(CASE WHEN provider_instance_id <> '' THEN agent_name END), ''),
               COALESCE(SUM(COALESCE(input_tokens, 0) + COALESCE(cache_read_input_tokens, 0) + COALESCE(cache_creation_input_tokens, 0)), 0),
               COALESCE(SUM(COALESCE(output_tokens, 0)), 0),
               COUNT(*)
             FROM measured_requests {where_sql}
             GROUP BY COALESCE(provider_instance_id, '')
             ORDER BY (COALESCE(SUM(COALESCE(input_tokens, 0) + COALESCE(cache_read_input_tokens, 0) + COALESCE(cache_creation_input_tokens, 0)), 0)
                     + COALESCE(SUM(COALESCE(output_tokens, 0)), 0)) DESC"
        );

        let mut stmt = connection.prepare(&sql).map_err(storage_err)?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(where_params.iter()), |row| {
                Ok(ProviderUsageRow {
                    provider_instance_id: row.get(0)?,
                    provider_name: row.get(1)?,
                    agent_name: row.get(2)?,
                    input_tokens: row.get(3)?,
                    output_tokens: row.get(4)?,
                    total_requests: row.get(5)?,
                })
            })
            .map_err(storage_err)?;

        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage_err)
    }
}

/// Collect distinct non-NULL values from a column in request_logs.
fn distinct_col(connection: &Connection, col: &str) -> Result<Vec<String>> {
    // Column name is hardcoded from trusted callers — never user input.
    let sql =
        format!("SELECT DISTINCT {col} FROM request_logs WHERE {col} IS NOT NULL ORDER BY {col}");
    let mut stmt = connection.prepare(&sql).map_err(storage_err)?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(storage_err)?;
    Ok(rows.filter_map(|r| r.ok()).collect())
}

/// Build a WHERE clause + bound params from UsageFilters.
///
/// Time range is always applied. Dimension filters (agent, provider, model,
/// runtime) exclude NULL records when the filter vector is non-empty.
fn build_filters_sql(filters: &UsageFilters) -> (String, Vec<String>) {
    let mut conditions: Vec<String> = Vec::new();
    let mut params: Vec<String> = Vec::new();

    // Time range — always present.
    let (start, end) = time_range_bounds(&filters.time_range, filters.tz_offset_minutes);
    params.push(start);
    params.push(end);
    conditions.push(format!(
        "created_at >= ?{} AND created_at < ?{}",
        params.len() - 1,
        params.len()
    ));

    // Dimension filters — only when non-empty (NULL records excluded).
    for (col, vals) in [
        ("agent_name", &filters.agents),
        ("provider_name", &filters.providers),
        ("model_name", &filters.models),
        ("runtime_name", &filters.runtimes),
    ] {
        if vals.is_empty() {
            continue;
        }
        let placeholders: Vec<String> = vals
            .iter()
            .map(|v| {
                params.push(v.clone());
                format!("?{}", params.len())
            })
            .collect();
        conditions.push(format!("{col} IN ({})", placeholders.join(", ")));
    }

    if conditions.is_empty() {
        (String::new(), params)
    } else {
        (format!("WHERE {}", conditions.join(" AND ")), params)
    }
}

/// Convert a TimeRange preset to (start, end) RFC 3339 bounds.
/// When `tz_offset_minutes` is provided, "today" boundaries are computed in
/// local time; otherwise falls back to UTC midnight (legacy behavior).
fn time_range_bounds(range: &TimeRange, tz_offset_minutes: Option<i32>) -> (String, String) {
    let now = Utc::now();
    let end = now.to_rfc3339();

    // Determine the "local today" date and the day offset for the range start.
    let local_today = if let Some(offset_min) = tz_offset_minutes {
        let offset_secs = offset_min.saturating_mul(60);
        if let Some(tz) = FixedOffset::west_opt(offset_secs) {
            now.with_timezone(&tz).date_naive()
        } else {
            now.date_naive()
        }
    } else {
        now.date_naive()
    };

    let start_date = match range {
        TimeRange::Today => local_today,
        TimeRange::Days7 => local_today - Duration::days(6),
        TimeRange::Days30 => local_today - Duration::days(29),
    };
    (
        midnight_utc(start_date, tz_offset_minutes).to_rfc3339(),
        end,
    )
}

// Desktop callers send the current system offset. Resolve each midnight separately
// so ranges containing a daylight-saving transition include the whole local day.
fn system_zone(offset: Option<i32>) -> bool {
    offset == Some(chrono::Local::now().offset().utc_minus_local() / 60)
}

fn midnight_utc(date: NaiveDate, offset: Option<i32>) -> DateTime<Utc> {
    let midnight = date.and_hms_opt(0, 0, 0).unwrap();
    if system_zone(offset) {
        if let Some(local) = midnight.and_local_timezone(chrono::Local).earliest() {
            return local.with_timezone(&Utc);
        }
    }
    offset
        .and_then(|minutes| FixedOffset::west_opt(minutes.checked_mul(60)?))
        .and_then(|zone| midnight.and_local_timezone(zone).single())
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(|| midnight.and_utc())
}

fn row_to_request_log(row: &rusqlite::Row<'_>) -> rusqlite::Result<RequestLog> {
    let mut cost = agentacle_core::UsageCost::default();
    usage::add_cost(
        &mut cost,
        &row.get::<_, String>(44)?,
        row.get::<_, Option<String>>(47)?.as_deref(),
        row.get(48)?,
        1,
    );
    Ok(RequestLog {
        cost,
        trace: row
            .get::<_, Option<String>>(49)?
            .and_then(|s| serde_json::from_str(&s).ok()),
        id: row.get(0)?,
        project_id: row.get(1)?,
        project_name: row.get(2)?,
        project_path: row.get(3)?,
        session_id: row.get(4)?,
        conversation_id: row.get(5)?,
        conversation_name: row.get(6)?,
        turn_id: row.get(7)?,
        turn_index: row.get(8)?,
        turn_name: row.get(9)?,
        activity_id: row.get(10)?,
        activity_type: row.get(11)?,
        activity_name: row.get(12)?,
        correlation_id: row.get(13)?,
        agent_id: row.get(14)?,
        agent_name: row.get(15)?,
        runtime_id: row.get(16)?,
        runtime_name: row.get(17)?,
        provider_instance_id: row.get(18)?,
        provider_name: row.get(19)?,
        model_id: row.get(20)?,
        model_name: row.get(21)?,
        request_path: row.get(22)?,
        status_code: row.get(23)?,
        duration_ms: row.get(24)?,
        error_message: row.get(25)?,
        input_tokens: row.get(26)?,
        output_tokens: row.get(27)?,
        estimated_input_tokens: row.get(45)?,
        estimated_output_tokens: row.get(46)?,
        cache_creation_input_tokens: row.get(28)?,
        cache_read_input_tokens: row.get(29)?,
        cache_creation_count: row.get(30)?,
        cache_hit_count: row.get(31)?,
        cache_source: row.get(32)?,
        local_cache_eligible_tokens: row.get(33)?,
        local_cache_reused_tokens: row.get(34)?,
        local_cache_new_tokens: row.get(35)?,
        local_cache_hit_count: row.get(36)?,
        local_cache_source: row.get(37)?,
        message_input_tokens: row.get(38)?,
        tool_definition_input_tokens: row.get(39)?,
        tool_result_input_tokens: row.get(40)?,
        other_input_tokens: row.get(41)?,
        input_breakdown_source: row.get(42)?,
        created_at: parse_time(row.get::<_, String>(43)?),
        usage_source: row.get(44)?,
    })
}

fn row_to_activity_log(row: &rusqlite::Row<'_>) -> rusqlite::Result<ActivityLog> {
    Ok(ActivityLog {
        id: row.get(0)?,
        action: row.get(1)?,
        target_type: row.get(2)?,
        target_id: row.get(3)?,
        target_name: row.get(4)?,
        detail: row.get(5)?,
        created_at: parse_time(row.get::<_, String>(6)?),
    })
}

// ── ProviderStore ───────────────────────────────────────────────────────

#[async_trait]
impl<S: SecretStore + Clone + 'static> ProviderStore for SqliteStore<S> {
    async fn list_agents(&self) -> Result<Vec<Agent>> {
        let connection = self.connection.lock().map_err(lock_err)?;
        let mut stmt = connection
            .prepare(
                "SELECT id, name, command, protocol_type, base_url_env, api_key_env, enabled
                 FROM agents WHERE enabled = 1 ORDER BY name",
            )
            .map_err(storage_err)?;
        let rows = stmt.query_map([], row_to_agent).map_err(storage_err)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage_err)
    }

    async fn get_agent(&self, id: &str) -> Result<Agent> {
        let connection = self.connection.lock().map_err(lock_err)?;
        connection
            .query_row(
                "SELECT id, name, command, protocol_type, base_url_env, api_key_env, enabled
                 FROM agents WHERE id = ?1",
                params![id],
                row_to_agent,
            )
            .map_err(|err| not_found_or(err, "agent", id))
    }

    async fn list_templates(&self, agent_id: &str) -> Result<Vec<ProviderTemplate>> {
        let connection = self.connection.lock().map_err(lock_err)?;
        let mut stmt = connection
            .prepare(
                "SELECT id, agent_id, name, logo, website, provider_type, protocol_type, default_base_url,
                        auth_type, auth_header, model_discovery_type, model_discovery_path,
                        preset_models_json, enabled, version, responses_api
                 FROM agent_provider_templates
                 WHERE agent_id = ?1 AND enabled = 1 ORDER BY name",
            )
            .map_err(storage_err)?;
        let rows = stmt
            .query_map(params![agent_id], row_to_template)
            .map_err(storage_err)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage_err)
    }

    async fn get_template(&self, id: &str) -> Result<ProviderTemplate> {
        let connection = self.connection.lock().map_err(lock_err)?;
        connection
            .query_row(
                "SELECT id, agent_id, name, logo, website, provider_type, protocol_type, default_base_url,
                        auth_type, auth_header, model_discovery_type, model_discovery_path,
                        preset_models_json, enabled, version, responses_api
                 FROM agent_provider_templates WHERE id = ?1",
                params![id],
                row_to_template,
            )
            .map_err(|err| not_found_or(err, "template", id))
    }

    async fn create_instance(&self, input: NewProviderInstance) -> Result<ProviderInstance> {
        let agent_ids_json = {
            let connection = self.connection.lock().map_err(lock_err)?;
            provider_agents_json(&connection, input.agent_ids.as_deref(), input.protocol_type)?
        };
        let id = Uuid::new_v4().to_string();
        let key_ref = format!("instance:{id}:api_key");
        if let Some(api_key) = input.api_key.as_deref() {
            if !api_key.is_empty() {
                self.secret_store.set_secret(&key_ref, api_key).await?;
            }
        }
        let headers_ref = format!("instance:{id}:headers");
        if let Some(headers) = input.extra_headers.as_ref() {
            if !headers.is_empty() {
                let json = serde_json::to_string(headers).map_err(json_err)?;
                self.secret_store.set_secret(&headers_ref, &json).await?;
            }
        }
        let now = Utc::now();
        let responses_api_str = input.responses_api.map(|r| r.as_str().to_string());
        {
            let connection = self.connection.lock().map_err(lock_err)?;
            connection
                .execute(
                    "INSERT INTO provider_instances
                       (id, agent_id, template_id, name, remark, base_url, protocol_type,
                        auth_type, auth_header, key_ref, headers_ref, responses_api, enabled, created_at, updated_at, agent_ids_json)
                     VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,1,?13,?13,?14)",
                    params![
                        &id,
                        &input.agent_id,
                        &input.template_id,
                        &input.name,
                        &input.remark,
                        &input.base_url,
                        input.protocol_type.as_str(),
                        &input.auth_type,
                        &input.auth_header,
                        &key_ref,
                        &headers_ref,
                        &responses_api_str,
                        now.to_rfc3339(),
                        agent_ids_json,
                    ],
                )
                .map_err(storage_err)?;
        }
        self.get_instance(&id).await
    }

    async fn update_instance(&self, input: UpdateProviderInstance) -> Result<ProviderInstance> {
        let existing = self.get_instance(&input.id).await?;
        if input.agent_ids.is_none()
            && existing.serves_agent("workbuddy")
            && input.protocol_type != existing.protocol_type
            && input.protocol_type != ProtocolType::OpenaiCompatible
        {
            return Err(AgentacleError::Validation(
                "WorkBuddy requires an OpenAI-compatible provider".into(),
            ));
        }
        let agent_ids_json = {
            let connection = self.connection.lock().map_err(lock_err)?;
            let json =
                provider_agents_json(&connection, input.agent_ids.as_deref(), input.protocol_type)?;
            if let Some(json) = &json {
                check_provider_assignments(&connection, &input.id, json)?;
            }
            json
        };
        if let Some(api_key) = input.api_key.as_deref() {
            if !api_key.is_empty() {
                self.secret_store
                    .set_secret(&existing.key_ref, api_key)
                    .await?;
            }
        }
        // `None` = leave extra headers untouched. `Some(map)` = replace whole:
        // empty map clears (delete the secret), non-empty overwrites it. Legacy
        // instances created before `headers_ref` existed get the reference
        // backfilled onto the row here.
        let mut headers_ref_to_persist: Option<String> = None;
        if let Some(headers) = input.extra_headers.as_ref() {
            let headers_ref = existing
                .headers_ref
                .clone()
                .unwrap_or_else(|| format!("instance:{}:headers", input.id));
            if headers.is_empty() {
                let _ = self.secret_store.delete_secret(&headers_ref).await;
            } else {
                let json = serde_json::to_string(headers).map_err(json_err)?;
                self.secret_store.set_secret(&headers_ref, &json).await?;
            }
            if existing.headers_ref.is_none() {
                headers_ref_to_persist = Some(headers_ref);
            }
        }
        let now = Utc::now().to_rfc3339();
        {
            let connection = self.connection.lock().map_err(lock_err)?;
            let tx = rusqlite::Transaction::new_unchecked(
                &connection,
                rusqlite::TransactionBehavior::Immediate,
            )
            .map_err(storage_err)?;
            if let Some(json) = &agent_ids_json {
                check_provider_assignments(&tx, &input.id, json)?;
            }
            tx.execute(
                "UPDATE provider_instances SET
                       name = ?2, remark = ?3, base_url = ?4, protocol_type = ?5,
                       auth_type = ?6, auth_header = ?7, updated_at = ?8,
                       agent_ids_json = COALESCE(?9, agent_ids_json)
                     WHERE id = ?1",
                params![
                    &input.id,
                    &input.name,
                    &input.remark,
                    &input.base_url,
                    input.protocol_type.as_str(),
                    &input.auth_type,
                    &input.auth_header,
                    &now,
                    &agent_ids_json,
                ],
            )
            .map_err(storage_err)?;
            if let Some(enabled) = input.enabled {
                tx.execute(
                    "UPDATE provider_instances SET enabled = ?2 WHERE id = ?1",
                    params![&input.id, enabled],
                )
                .map_err(storage_err)?;
            }
            if let Some(ref headers_ref) = headers_ref_to_persist {
                tx.execute(
                    "UPDATE provider_instances SET headers_ref = ?2 WHERE id = ?1",
                    params![&input.id, headers_ref],
                )
                .map_err(storage_err)?;
            }
            if let Some(responses_api) = input.responses_api {
                tx.execute(
                    "UPDATE provider_instances SET responses_api = ?2 WHERE id = ?1",
                    params![&input.id, responses_api.as_str()],
                )
                .map_err(storage_err)?;
            }
            tx.commit().map_err(storage_err)?;
        }
        self.get_instance(&input.id).await
    }

    async fn delete_instance(&self, id: &str) -> Result<()> {
        let instance = self.get_instance(id).await?;
        // Best-effort secret cleanup; ignore missing.
        let _ = self.secret_store.delete_secret(&instance.key_ref).await;
        if let Some(headers_ref) = instance.headers_ref.as_deref() {
            let _ = self.secret_store.delete_secret(headers_ref).await;
        }
        let connection = self.connection.lock().map_err(lock_err)?;
        connection
            .execute(
                "DELETE FROM runtimes WHERE provider_instance_id = ?1",
                params![id],
            )
            .map_err(storage_err)?;
        connection
            .execute(
                "DELETE FROM models WHERE provider_instance_id = ?1",
                params![id],
            )
            .map_err(storage_err)?;
        connection
            .execute("DELETE FROM provider_instances WHERE id = ?1", params![id])
            .map_err(storage_err)?;
        Ok(())
    }

    async fn toggle_instance(&self, id: &str, enabled: bool) -> Result<ProviderInstance> {
        let now = Utc::now().to_rfc3339();
        {
            let connection = self.connection.lock().map_err(lock_err)?;
            connection
                .execute(
                    "UPDATE provider_instances SET enabled = ?2, updated_at = ?3 WHERE id = ?1",
                    params![id, enabled, &now],
                )
                .map_err(storage_err)?;
        }
        self.get_instance(id).await
    }

    async fn list_instances(&self, agent_id: &str) -> Result<Vec<ProviderInstance>> {
        let connection = self.connection.lock().map_err(lock_err)?;
        let mut stmt = connection
            .prepare(
                "SELECT id, agent_id, template_id, name, remark, base_url, protocol_type,
                        auth_type, auth_header, key_ref, headers_ref, enabled, created_at, updated_at, responses_api, agent_ids_json
                 FROM provider_instances
                 WHERE (agent_ids_json IS NULL AND agent_id = ?1)
                    OR EXISTS (SELECT 1 FROM json_each(agent_ids_json) WHERE value = ?1)
                 ORDER BY created_at",
            )
            .map_err(storage_err)?;
        let rows = stmt
            .query_map(params![agent_id], row_to_instance)
            .map_err(storage_err)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage_err)
    }

    /// All instances across every agent, oldest first. Used by the overview
    /// panel which is not scoped to a single agent.
    async fn list_all_instances(&self) -> Result<Vec<ProviderInstance>> {
        let connection = self.connection.lock().map_err(lock_err)?;
        let mut stmt = connection
            .prepare(
                "SELECT id, agent_id, template_id, name, remark, base_url, protocol_type,
                        auth_type, auth_header, key_ref, headers_ref, enabled, created_at, updated_at, responses_api, agent_ids_json
                 FROM provider_instances ORDER BY created_at",
            )
            .map_err(storage_err)?;
        let rows = stmt.query_map([], row_to_instance).map_err(storage_err)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage_err)
    }

    async fn get_instance(&self, id: &str) -> Result<ProviderInstance> {
        let connection = self.connection.lock().map_err(lock_err)?;
        connection
            .query_row(
                "SELECT id, agent_id, template_id, name, remark, base_url, protocol_type,
                        auth_type, auth_header, key_ref, headers_ref, enabled, created_at, updated_at, responses_api, agent_ids_json
                 FROM provider_instances WHERE id = ?1",
                params![id],
                row_to_instance,
            )
            .map_err(|err| not_found_or(err, "provider instance", id))
    }

    async fn add_model(&self, input: NewModel) -> Result<Model> {
        let id = Uuid::new_v4().to_string();
        let now = Utc::now().to_rfc3339();
        let tags = serde_json::to_string(&input.capability_tags).map_err(json_err)?;
        {
            let connection = self.connection.lock().map_err(lock_err)?;
            // Upsert on (provider_instance_id, model_name) — enforced by
            // ux_models_instance_name. A second add for the same name updates the
            // existing row instead of creating a duplicate (which the unique
            // index would reject).
            connection
                .execute(
                    "INSERT INTO models
                       (id, provider_instance_id, display_name, model_name, capability_tags,
                        context_window, support_stream, support_tool, support_vision, enabled,
                        created_at, updated_at)
                     VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,1,?10,?10)
                     ON CONFLICT(provider_instance_id, model_name) DO UPDATE SET
                       display_name = excluded.display_name,
                       capability_tags = excluded.capability_tags,
                       context_window = excluded.context_window,
                       support_stream = excluded.support_stream,
                       support_tool = excluded.support_tool,
                       support_vision = excluded.support_vision,
                       updated_at = excluded.updated_at",
                    params![
                        &id,
                        &input.provider_instance_id,
                        &input.display_name,
                        &input.model_name,
                        &tags,
                        &input.context_window,
                        input.support_stream as i64,
                        input.support_tool as i64,
                        input.support_vision as i64,
                        &now,
                    ],
                )
                .map_err(storage_err)?;
        }
        self.get_model_by_name(&input.provider_instance_id, &input.model_name)
            .await
    }

    async fn list_models(&self, provider_instance_id: &str) -> Result<Vec<Model>> {
        let connection = self.connection.lock().map_err(lock_err)?;
        let mut stmt = connection
            .prepare(
                "SELECT id, provider_instance_id, display_name, model_name, capability_tags,
                        context_window, support_stream, support_tool, support_vision, enabled
                 FROM models WHERE provider_instance_id = ?1 ORDER BY created_at",
            )
            .map_err(storage_err)?;
        let rows = stmt
            .query_map(params![provider_instance_id], row_to_model)
            .map_err(storage_err)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage_err)
    }

    async fn get_model(&self, id: &str) -> Result<Model> {
        let connection = self.connection.lock().map_err(lock_err)?;
        connection
            .query_row(
                "SELECT id, provider_instance_id, display_name, model_name, capability_tags,
                        context_window, support_stream, support_tool, support_vision, enabled
                 FROM models WHERE id = ?1",
                params![id],
                row_to_model,
            )
            .map_err(|err| not_found_or(err, "model", id))
    }

    async fn delete_model(&self, id: &str) -> Result<()> {
        let connection = self.connection.lock().map_err(lock_err)?;
        connection
            .execute("DELETE FROM models WHERE id = ?1", params![id])
            .map_err(storage_err)?;
        Ok(())
    }

    async fn set_models(
        &self,
        provider_instance_id: &str,
        models: Vec<NewModel>,
    ) -> Result<Vec<Model>> {
        // Normalize: trim, drop empty model_name, dedup by model_name (last wins),
        // default display_name to model_name when blank.
        let mut incoming: Vec<NewModel> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for mut m in models {
            let name = m.model_name.trim().to_string();
            if name.is_empty() || !seen.insert(name.clone()) {
                continue;
            }
            m.model_name = name;
            m.display_name = if m.display_name.trim().is_empty() {
                m.model_name.clone()
            } else {
                m.display_name.trim().to_string()
            };
            incoming.push(m);
        }

        let existing = self.list_models(provider_instance_id).await?;
        // Group existing rows by model_name, keeping EVERY row. Legacy data may
        // carry duplicate (instance, model_name) rows; a `HashMap<String, Model>`
        // would silently collapse them to one, making the leftovers invisible to
        // both the delete set and the upsert — so deleting the name would remove
        // only the survivor while the duplicates lingered, and no error surfaced
        // (runtimes typically reference a different duplicate than the survivor).
        // Collapsing explicitly here is the only way those rows can ever leave.
        let mut existing_by_name: HashMap<String, Vec<Model>> = HashMap::new();
        for m in existing {
            existing_by_name
                .entry(m.model_name.clone())
                .or_default()
                .push(m);
        }
        let incoming_names: HashSet<&str> =
            incoming.iter().map(|m| m.model_name.as_str()).collect();

        let now = Utc::now().to_rfc3339();
        {
            let mut conn = self.connection.lock().map_err(lock_err)?;

            // Ids this instance's runtimes point at via `model_id`. Used to pick
            // a survivor when collapsing duplicate rows: keep a referenced row so
            // we don't try to delete an id the guard below would reject — which
            // would block the whole save over a mere duplicate cleanup.
            let referenced_ids: HashSet<String> = {
                let mut stmt = conn
                    .prepare(
                        "SELECT DISTINCT model_id FROM runtimes
                         WHERE provider_instance_id = ?1 AND model_id IS NOT NULL",
                    )
                    .map_err(storage_err)?;
                let rows = stmt
                    .query_map(params![provider_instance_id], |row| row.get::<_, String>(0))
                    .map_err(storage_err)?;
                rows.filter_map(|r| r.ok()).collect()
            };

            // Decide what dies and what survives per name:
            // - Name gone entirely → every duplicate row is deleted.
            // - Name kept          → keep one survivor (prefer a runtime-
            //   referenced row, else the oldest = `list_models` order), delete
            //   the leftover duplicates.
            let mut to_delete_ids: HashSet<String> = HashSet::new();
            let mut survivor_by_name: HashMap<String, Model> = HashMap::new();
            for (name, rows) in &existing_by_name {
                if !incoming_names.contains(name.as_str()) {
                    for r in rows {
                        to_delete_ids.insert(r.id.clone());
                    }
                    continue;
                }
                let survivor = rows
                    .iter()
                    .find(|r| referenced_ids.contains(&r.id))
                    .or_else(|| rows.first())
                    .expect("non-empty group");
                survivor_by_name.insert(name.clone(), survivor.clone());
                for r in rows {
                    if r.id != survivor.id {
                        to_delete_ids.insert(r.id.clone());
                    }
                }
            }
            if to_delete_ids.iter().any(|id| referenced_ids.contains(id)) {
                return Err(AgentacleError::Validation(
                    "model is still referenced by a runtime; update or delete the runtime first"
                        .into(),
                ));
            }

            let tx = conn.transaction().map_err(storage_err)?;
            for id in &to_delete_ids {
                tx.execute("DELETE FROM models WHERE id = ?1", params![id])
                    .map_err(storage_err)?;
            }
            for m in &incoming {
                let tags = serde_json::to_string(&m.capability_tags).map_err(json_err)?;
                if let Some(existing) = survivor_by_name.get(&m.model_name) {
                    tx.execute(
                        "UPDATE models SET
                           display_name = ?2, capability_tags = ?3, context_window = ?4,
                           support_stream = ?5, support_tool = ?6, support_vision = ?7,
                           updated_at = ?8
                         WHERE id = ?1",
                        params![
                            &existing.id,
                            &m.display_name,
                            &tags,
                            &m.context_window,
                            m.support_stream as i64,
                            m.support_tool as i64,
                            m.support_vision as i64,
                            &now,
                        ],
                    )
                    .map_err(storage_err)?;
                } else {
                    let id = Uuid::new_v4().to_string();
                    tx.execute(
                        "INSERT INTO models
                           (id, provider_instance_id, display_name, model_name, capability_tags,
                            context_window, support_stream, support_tool, support_vision, enabled,
                            created_at, updated_at)
                         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,1,?10,?10)",
                        params![
                            &id,
                            provider_instance_id,
                            &m.display_name,
                            &m.model_name,
                            &tags,
                            &m.context_window,
                            m.support_stream as i64,
                            m.support_tool as i64,
                            m.support_vision as i64,
                            &now,
                        ],
                    )
                    .map_err(storage_err)?;
                }
            }
            tx.commit().map_err(storage_err)?;
        }
        self.list_models(provider_instance_id).await
    }
}

// ── RuntimeStore ────────────────────────────────────────────────────────

#[async_trait]
impl<S: SecretStore + Clone + 'static> RuntimeStore for SqliteStore<S> {
    async fn create_runtime(&self, input: NewRuntime) -> Result<Runtime> {
        let id = Uuid::new_v4().to_string();
        let now = Utc::now().to_rfc3339();
        {
            let connection = self.connection.lock().map_err(lock_err)?;
            let tx = rusqlite::Transaction::new_unchecked(
                &connection,
                rusqlite::TransactionBehavior::Immediate,
            )
            .map_err(storage_err)?;
            check_runtime_assignment(&tx, &input.provider_instance_id, &input.agent_id)?;
            if input.is_default {
                tx.execute(
                    "UPDATE runtimes SET is_default = 0, updated_at = ?2 WHERE agent_id = ?1",
                    params![&input.agent_id, &now],
                )
                .map_err(storage_err)?;
            }
            tx.execute(
                "INSERT INTO runtimes
                       (id, agent_id, name, provider_instance_id, model_id, role_models_json,
                        is_default, enabled, created_at, updated_at)
                     VALUES (?1,?2,?3,?4,?5,?6,?7,1,?8,?8)",
                params![
                    &id,
                    &input.agent_id,
                    &input.name,
                    &input.provider_instance_id,
                    &input.model_id,
                    role_models_to_json(&input.role_models),
                    input.is_default as i64,
                    &now,
                ],
            )
            .map_err(storage_err)?;
            tx.commit().map_err(storage_err)?;
        }
        self.get_runtime(&id).await
    }

    async fn update_runtime(&self, input: UpdateRuntime) -> Result<Runtime> {
        let now = Utc::now().to_rfc3339();
        {
            let connection = self.connection.lock().map_err(lock_err)?;
            let tx = rusqlite::Transaction::new_unchecked(
                &connection,
                rusqlite::TransactionBehavior::Immediate,
            )
            .map_err(storage_err)?;
            let agent: String = tx
                .query_row(
                    "SELECT agent_id FROM runtimes WHERE id=?1",
                    [&input.id],
                    |row| row.get(0),
                )
                .map_err(|err| not_found_or(err, "runtime", &input.id))?;
            check_runtime_assignment(&tx, &input.provider_instance_id, &agent)?;
            let changed = tx
                .execute(
                    "UPDATE runtimes SET
                       name = ?2, provider_instance_id = ?3, model_id = ?4,
                       role_models_json = ?5, updated_at = ?6
                     WHERE id = ?1",
                    params![
                        &input.id,
                        &input.name,
                        &input.provider_instance_id,
                        &input.model_id,
                        role_models_to_json(&input.role_models),
                        &now,
                    ],
                )
                .map_err(storage_err)?;
            if changed == 0 {
                return Err(AgentacleError::NotFound(format!("runtime {}", input.id)));
            }
            tx.commit().map_err(storage_err)?;
        }
        self.get_runtime(&input.id).await
    }

    async fn delete_runtime(&self, id: &str) -> Result<()> {
        let connection = self.connection.lock().map_err(lock_err)?;
        connection
            .execute("DELETE FROM runtimes WHERE id = ?1", params![id])
            .map_err(storage_err)?;
        Ok(())
    }

    async fn list_runtimes(&self, agent_id: &str) -> Result<Vec<Runtime>> {
        let connection = self.connection.lock().map_err(lock_err)?;
        let mut stmt = connection
            .prepare(
                "SELECT id, agent_id, name, provider_instance_id, model_id, role_models_json,
                        is_default, enabled, created_at, updated_at
                 FROM runtimes WHERE agent_id = ?1 ORDER BY created_at",
            )
            .map_err(storage_err)?;
        let rows = stmt
            .query_map(params![agent_id], row_to_runtime)
            .map_err(storage_err)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(storage_err)
    }

    async fn get_runtime(&self, id: &str) -> Result<Runtime> {
        let connection = self.connection.lock().map_err(lock_err)?;
        connection
            .query_row(
                "SELECT id, agent_id, name, provider_instance_id, model_id, role_models_json,
                        is_default, enabled, created_at, updated_at
                 FROM runtimes WHERE id = ?1",
                params![id],
                row_to_runtime,
            )
            .map_err(|err| not_found_or(err, "runtime", id))
    }

    async fn set_default_runtime(&self, runtime_id: &str) -> Result<()> {
        let target = self.get_runtime(runtime_id).await?;
        let now = Utc::now().to_rfc3339();
        let connection = self.connection.lock().map_err(lock_err)?;
        connection
            .execute(
                "UPDATE runtimes SET is_default = 0, updated_at = ?2 WHERE agent_id = ?1",
                params![&target.agent_id, &now],
            )
            .map_err(storage_err)?;
        connection
            .execute(
                "UPDATE runtimes SET is_default = 1, updated_at = ?2 WHERE id = ?1",
                params![runtime_id, &now],
            )
            .map_err(storage_err)?;
        Ok(())
    }
}

// ── Row mappers ─────────────────────────────────────────────────────────

fn row_to_agent(row: &rusqlite::Row<'_>) -> rusqlite::Result<Agent> {
    Ok(Agent {
        id: row.get(0)?,
        name: row.get(1)?,
        command: row.get(2)?,
        protocol_type: ProtocolType::parse(&row.get::<_, String>(3)?)
            .unwrap_or(ProtocolType::Anthropic),
        base_url_env: row.get(4)?,
        api_key_env: row.get(5)?,
        enabled: row.get::<_, i64>(6)? != 0,
    })
}

fn row_to_template(row: &rusqlite::Row<'_>) -> rusqlite::Result<ProviderTemplate> {
    let preset_json: Option<String> = row.get(12)?;
    let preset_models: Vec<PresetModel> = preset_json
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default();
    let responses_api_str: Option<String> = row.get(15)?;
    Ok(ProviderTemplate {
        id: row.get(0)?,
        agent_id: row.get(1)?,
        name: row.get(2)?,
        logo: row.get(3)?,
        website: row.get(4)?,
        provider_type: row.get(5)?,
        protocol_type: ProtocolType::parse(&row.get::<_, String>(6)?)
            .unwrap_or(ProtocolType::OpenaiCompatible),
        default_base_url: row.get(7)?,
        auth_type: row.get(8)?,
        auth_header: row.get(9)?,
        model_discovery_type: ModelDiscoveryType::parse(&row.get::<_, String>(10)?)
            .unwrap_or(ModelDiscoveryType::Endpoint),
        model_discovery_path: row.get(11)?,
        preset_models,
        responses_api: responses_api_str.and_then(|s| ResponsesApiSupport::parse(&s).ok()),
        enabled: row.get::<_, i64>(13)? != 0,
        version: row.get(14)?,
    })
}

fn provider_agents_json(
    connection: &Connection,
    agents: Option<&[String]>,
    protocol: ProtocolType,
) -> Result<Option<String>> {
    let Some(agents) = agents else {
        return Ok(None);
    };
    let mut ids = agents.to_vec();
    ids.sort();
    ids.dedup();
    if ids.is_empty() || ids.len() > 32 {
        return Err(AgentacleError::Validation(
            "Choose at least one supported agent".into(),
        ));
    }
    for id in &ids {
        let known: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM agents WHERE id=?1 AND enabled=1)",
                [id],
                |row| row.get(0),
            )
            .map_err(storage_err)?;
        if !known || (id == "workbuddy" && protocol != ProtocolType::OpenaiCompatible) {
            return Err(AgentacleError::Validation(
                "Provider protocol or agent is unavailable".into(),
            ));
        }
    }
    serde_json::to_string(&ids).map(Some).map_err(json_err)
}

fn check_provider_assignments(
    connection: &Connection,
    provider: &str,
    agents_json: &str,
) -> Result<()> {
    let referenced: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM runtimes WHERE provider_instance_id=?1
         AND agent_id NOT IN (SELECT value FROM json_each(?2)))",
            params![provider, agents_json],
            |row| row.get(0),
        )
        .map_err(storage_err)?;
    if referenced {
        return Err(AgentacleError::Validation("providerAgentInUse".into()));
    }
    Ok(())
}

fn check_runtime_assignment(connection: &Connection, provider: &str, agent: &str) -> Result<()> {
    let allowed: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM provider_instances WHERE id=?1 AND (
          (agent_ids_json IS NULL AND agent_id=?2)
          OR EXISTS(SELECT 1 FROM json_each(agent_ids_json) WHERE value=?2)))",
            params![provider, agent],
            |row| row.get(0),
        )
        .map_err(storage_err)?;
    if !allowed {
        return Err(AgentacleError::Validation(
            "Provider is not assigned to this agent".into(),
        ));
    }
    Ok(())
}

fn row_to_instance(row: &rusqlite::Row<'_>) -> rusqlite::Result<ProviderInstance> {
    let responses_api_str: Option<String> = row.get(14)?;
    let agent_id: String = row.get(1)?;
    let raw: Option<String> = row.get(15)?;
    let agent_ids = raw.map_or_else(
        || vec![agent_id.clone()],
        |json| serde_json::from_str(&json).unwrap_or_default(),
    );
    Ok(ProviderInstance {
        id: row.get(0)?,
        agent_id,
        agent_ids,
        template_id: row.get(2)?,
        name: row.get(3)?,
        remark: row.get(4)?,
        base_url: row.get(5)?,
        protocol_type: ProtocolType::parse(&row.get::<_, String>(6)?)
            .unwrap_or(ProtocolType::OpenaiCompatible),
        auth_type: row.get(7)?,
        auth_header: row.get(8)?,
        key_ref: row.get(9)?,
        headers_ref: row.get(10)?,
        responses_api: responses_api_str.and_then(|s| ResponsesApiSupport::parse(&s).ok()),
        enabled: row.get::<_, i64>(11)? != 0,
        created_at: parse_time(row.get::<_, String>(12)?),
        updated_at: parse_time(row.get::<_, String>(13)?),
    })
}

fn row_to_model(row: &rusqlite::Row<'_>) -> rusqlite::Result<Model> {
    let tags_json: Option<String> = row.get(4)?;
    let capability_tags: Vec<String> = tags_json
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default();
    Ok(Model {
        id: row.get(0)?,
        provider_instance_id: row.get(1)?,
        display_name: row.get(2)?,
        model_name: row.get(3)?,
        capability_tags,
        context_window: row.get(5)?,
        support_stream: row.get::<_, i64>(6)? != 0,
        support_tool: row.get::<_, i64>(7)? != 0,
        support_vision: row.get::<_, i64>(8)? != 0,
        enabled: row.get::<_, i64>(9)? != 0,
    })
}

fn row_to_runtime(row: &rusqlite::Row<'_>) -> rusqlite::Result<Runtime> {
    let role_models_json: Option<String> = row.get(5)?;
    Ok(Runtime {
        id: row.get(0)?,
        agent_id: row.get(1)?,
        name: row.get(2)?,
        provider_instance_id: row.get(3)?,
        model_id: row.get(4)?,
        role_models: role_models_from_json(role_models_json.as_deref()),
        is_default: row.get::<_, i64>(6)? != 0,
        enabled: row.get::<_, i64>(7)? != 0,
        created_at: parse_time(row.get::<_, String>(8)?),
        updated_at: parse_time(row.get::<_, String>(9)?),
    })
}

/// Serialize a role→model map to JSON for storage. Empty maps store as `NULL`
/// (via an empty object check) so legacy/blank rows stay compact.
fn role_models_to_json(map: &agentacle_core::RoleModelMap) -> Option<String> {
    if map.is_empty() {
        None
    } else {
        serde_json::to_string(map).ok()
    }
}

/// Parse a stored role→model JSON map; `NULL`/invalid → empty map.
fn role_models_from_json(raw: Option<&str>) -> agentacle_core::RoleModelMap {
    raw.and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default()
}

// ── Helpers ─────────────────────────────────────────────────────────────

fn parse_time(value: String) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(&value)
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now())
}

fn not_found_or(err: rusqlite::Error, kind: &str, id: &str) -> AgentacleError {
    match err {
        rusqlite::Error::QueryReturnedNoRows => AgentacleError::NotFound(format!("{kind} {id}")),
        other => storage_err(other),
    }
}

fn lock_err<T>(err: std::sync::PoisonError<T>) -> AgentacleError {
    AgentacleError::Storage(err.to_string())
}

fn storage_err<E: std::fmt::Display>(err: E) -> AgentacleError {
    AgentacleError::Storage(err.to_string())
}

fn json_err<E: std::fmt::Display>(err: E) -> AgentacleError {
    AgentacleError::Serialization(err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentacle_core::{NewModel, NewProviderInstance, NewRuntime};
    use agentacle_secret_store::MemorySecretStore;

    fn store() -> SqliteStore<MemorySecretStore> {
        SqliteStore::in_memory(MemorySecretStore::default()).unwrap()
    }

    fn claude_agent() -> Agent {
        Agent {
            id: "claude".into(),
            name: "Claude Code".into(),
            command: "claude".into(),
            protocol_type: ProtocolType::Anthropic,
            base_url_env: "ANTHROPIC_BASE_URL".into(),
            api_key_env: Some("ANTHROPIC_API_KEY".into()),
            enabled: true,
        }
    }

    #[tokio::test]
    async fn seeds_and_lists_agents() {
        let store = store();
        store.upsert_agent(&claude_agent()).unwrap();
        store.upsert_agent(&claude_agent()).unwrap(); // idempotent
        let agents = store.list_agents().await.unwrap();
        assert_eq!(agents.len(), 1);
        assert_eq!(agents[0].id, "claude");
    }

    #[test]
    fn opens_legacy_request_logs_before_activity_columns() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("legacy.sqlite3");
        {
            let connection = Connection::open(&db_path).unwrap();
            connection
                .execute_batch(
                    "CREATE TABLE request_logs (
                       id TEXT PRIMARY KEY,
                       session_id TEXT,
                       input_tokens INTEGER,
                       output_tokens INTEGER,
                       created_at TEXT NOT NULL
                     );
                     CREATE INDEX idx_request_logs_created
                       ON request_logs(created_at);
                     INSERT INTO request_logs(id,session_id,input_tokens,output_tokens,created_at)
                       VALUES ('old-row','old-session',120,30,'2025-01-01T00:00:00Z');",
                )
                .unwrap();
        }

        let store = SqliteStore::open(&db_path, MemorySecretStore::default()).unwrap();
        let connection = store.connection.lock().unwrap();
        let cols = connection
            .prepare("PRAGMA table_info(request_logs)")
            .and_then(|mut stmt| {
                stmt.query_map([], |row| row.get::<_, String>(1))?
                    .collect::<rusqlite::Result<Vec<String>>>()
            })
            .unwrap();
        assert!(cols.iter().any(|col| col == "activity_id"));
        let index_count = connection
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master
                 WHERE type = 'index' AND name = 'idx_request_logs_activity'",
                [],
                |row| row.get::<_, i64>(0),
            )
            .unwrap();
        assert_eq!(index_count, 1);
        let raw: (i64, i64) = connection
            .query_row(
                "SELECT input_tokens, output_tokens FROM request_logs WHERE id='old-row'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(raw, (120, 30));
        drop(connection);
        let logs = store
            .list_request_logs(10, 0, None, None, None, None)
            .unwrap();
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0].usage_source.as_deref(), Some("legacy"));
        assert_eq!(logs[0].input_tokens, None);
        assert_eq!(logs[0].output_tokens, None);
        assert_eq!(
            store.project_usage(None, None).unwrap()[0]["cost"]["legacy"],
            1
        );
    }

    #[test]
    fn database_is_opened_for_concurrent_use_and_versioned() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("store.sqlite3");
        let store = SqliteStore::open(&db_path, MemorySecretStore::default()).unwrap();
        {
            let connection = store.connection.lock().unwrap();
            let mode: String = connection
                .query_row("PRAGMA journal_mode", [], |row| row.get(0))
                .unwrap();
            assert_eq!(mode.to_lowercase(), "wal");
            let timeout: i64 = connection
                .query_row("PRAGMA busy_timeout", [], |row| row.get(0))
                .unwrap();
            assert!(timeout >= 1000);
        }
        assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);

        // Reopening a current database must not touch the schema: prove it by
        // removing something the baseline migration would recreate.
        store
            .connection
            .lock()
            .unwrap()
            .execute("DROP INDEX idx_request_logs_created", [])
            .unwrap();
        drop(store);
        let reopened = SqliteStore::open(&db_path, MemorySecretStore::default()).unwrap();
        let recreated: i64 = reopened
            .connection
            .lock()
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name = 'idx_request_logs_created'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(recreated, 0);
    }

    #[test]
    fn remembers_which_conversations_ran_through_the_gateway() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("store.sqlite3");
        let store = SqliteStore::open(&db_path, MemorySecretStore::default()).unwrap();
        assert!(!store.gateway_served("claude", "abc").unwrap());
        store.note_gateway_conversation("claude", "abc").unwrap();
        store.note_gateway_conversation("claude", "abc").unwrap();
        assert!(store.gateway_served("claude", "abc").unwrap());
        assert!(!store.gateway_served("codex", "abc").unwrap());

        // A database last opened by a version 2 build gains the table
        // without anything else being re-run.
        {
            let connection = store.connection.lock().unwrap();
            connection
                .execute_batch("DROP TABLE gateway_conversations; PRAGMA user_version = 2;")
                .unwrap();
        }
        drop(store);
        let reopened = SqliteStore::open(&db_path, MemorySecretStore::default()).unwrap();
        assert_eq!(reopened.schema_version().unwrap(), SCHEMA_VERSION);
        assert!(!reopened.gateway_served("claude", "abc").unwrap());
    }

    #[test]
    fn a_database_from_before_versioning_is_upgraded_once() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("legacy.sqlite3");
        Connection::open(&db_path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE request_logs (
                   id TEXT PRIMARY KEY, session_id TEXT, created_at TEXT NOT NULL);
                 INSERT INTO request_logs VALUES ('kept', NULL, '2026-01-01T00:00:00+00:00');",
            )
            .unwrap();

        let store = SqliteStore::open(&db_path, MemorySecretStore::default()).unwrap();
        assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
        // Existing rows survive and the columns added since are present.
        assert_eq!(store.count_request_logs(None, None, None, None).unwrap(), 1);
        let connection = store.connection.lock().unwrap();
        let project_ids: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('request_logs') WHERE name = 'project_id'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(project_ids, 1);
    }

    #[test]
    fn the_desktop_app_and_cli_sessions_can_log_at_the_same_time() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("shared.sqlite3");
        // One store per "process": separate connections to the same file.
        SqliteStore::open(&db_path, MemorySecretStore::default()).unwrap();
        let writers: Vec<_> = (0..4)
            .map(|writer| {
                let db_path = db_path.clone();
                std::thread::spawn(move || {
                    let store = SqliteStore::open(&db_path, MemorySecretStore::default()).unwrap();
                    for _ in 0..50 {
                        store
                            .record_request_log(&NewRequestLog {
                                session_id: Some(format!("writer-{writer}")),
                                input_tokens: Some(1),
                                ..Default::default()
                            })
                            .expect("a concurrent writer must wait, not fail");
                    }
                })
            })
            .collect();
        let reader = SqliteStore::open(&db_path, MemorySecretStore::default()).unwrap();
        for _ in 0..50 {
            reader.count_request_logs(None, None, None, None).unwrap();
        }
        for writer in writers {
            writer.join().unwrap();
        }
        assert_eq!(
            reader.count_request_logs(None, None, None, None).unwrap(),
            200
        );
    }

    #[test]
    fn tokens_since_counts_every_kind_of_token_within_the_window() {
        let store = store();
        for (project, input, output, cache_read) in [
            ("alpha", 100, 20, 1_000),
            ("alpha", 5, 5, 0),
            ("beta", 7, 3, 0),
        ] {
            store
                .record_request_log(&NewRequestLog {
                    project_id: Some(project.into()),
                    input_tokens: Some(input),
                    output_tokens: Some(output),
                    cache_read_input_tokens: Some(cache_read),
                    ..Default::default()
                })
                .unwrap();
        }
        let hour_ago = Utc::now() - Duration::hours(1);
        assert_eq!(store.tokens_since(hour_ago, None).unwrap(), 1_140);
        assert_eq!(store.tokens_since(hour_ago, Some("alpha")).unwrap(), 1_130);
        assert_eq!(store.tokens_since(hour_ago, Some("gamma")).unwrap(), 0);
        let future = Utc::now() + Duration::hours(1);
        assert_eq!(store.tokens_since(future, None).unwrap(), 0);
    }

    #[test]
    fn date_range_to_utc_respects_timezone_for_start() {
        // UTC+8 用户查询 2026-06-29 "今天"
        // JS getTimezoneOffset() 返回 -480
        // 本地 2026-06-29 00:00 → UTC 2026-06-28 16:00:00
        let (start, end) = SqliteStore::<MemorySecretStore>::date_range_to_utc(
            Some("2026-06-29"),
            Some("2026-06-29"),
            Some(-480),
        );
        assert_eq!(start.as_deref(), Some("2026-06-28T16:00:00+00:00"));
        assert_eq!(end.as_deref(), Some("2026-06-29T16:00:00+00:00"));

        // UTC-5 用户查询 2026-06-29
        // JS getTimezoneOffset() 返回 300
        // 本地 2026-06-29 00:00 → UTC 2026-06-29 05:00:00
        let (start, end) = SqliteStore::<MemorySecretStore>::date_range_to_utc(
            Some("2026-06-29"),
            Some("2026-06-29"),
            Some(300),
        );
        assert_eq!(start.as_deref(), Some("2026-06-29T05:00:00+00:00"));
        assert_eq!(end.as_deref(), Some("2026-06-30T05:00:00+00:00"));

        // UTC+0 用户（基准场景）
        let (start, end) = SqliteStore::<MemorySecretStore>::date_range_to_utc(
            Some("2026-06-29"),
            Some("2026-06-29"),
            Some(0),
        );
        assert_eq!(start.as_deref(), Some("2026-06-29T00:00:00+00:00"));
        assert_eq!(end.as_deref(), Some("2026-06-30T00:00:00+00:00"));
    }

    #[test]
    fn time_range_bounds_respects_timezone_offset() {
        // time_range_bounds uses Utc::now() internally, so we can't assert
        // exact timestamps. Instead we verify the *relationship* between
        // UTC and local-tz results modulo 24 hours.
        //
        // For a UTC+8 user (tz_offset_minutes = -480):
        //   local midnight in UTC is always 8 hours before UTC midnight of
        //   the *same local date*. When the local date differs from the UTC
        //   date, the raw difference is -16h, but mod 24 it's still 8h.
        //
        // For a UTC-5 user (tz_offset_minutes = 300):
        //   local midnight in UTC is always 5 hours after UTC midnight.
        use chrono::DateTime;

        // UTC baseline (no offset)
        let (utc_start, _) = time_range_bounds(&TimeRange::Today, None);
        let utc_start_dt: DateTime<Utc> = DateTime::parse_from_rfc3339(&utc_start)
            .unwrap()
            .with_timezone(&Utc);

        // UTC+8
        let (east_start, _) = time_range_bounds(&TimeRange::Today, Some(-480));
        let east_start_dt: DateTime<Utc> = DateTime::parse_from_rfc3339(&east_start)
            .unwrap()
            .with_timezone(&Utc);

        // UTC-5
        let (west_start, _) = time_range_bounds(&TimeRange::Today, Some(300));
        let west_start_dt: DateTime<Utc> = DateTime::parse_from_rfc3339(&west_start)
            .unwrap()
            .with_timezone(&Utc);

        // UTC+8 "today" start: local midnight is 8h before UTC midnight (mod 24).
        let east_diff_h = (utc_start_dt - east_start_dt).num_hours().rem_euclid(24);
        assert_eq!(east_diff_h, 8);

        // UTC-5 "today" start: local midnight is 5h after UTC midnight (mod 24).
        let west_diff_h = (west_start_dt - utc_start_dt).num_hours().rem_euclid(24);
        assert_eq!(west_diff_h, 5);

        // UTC+0 with explicit offset should match the None case.
        let (zero_start, _) = time_range_bounds(&TimeRange::Today, Some(0));
        let zero_start_dt: DateTime<Utc> = DateTime::parse_from_rfc3339(&zero_start)
            .unwrap()
            .with_timezone(&Utc);
        assert_eq!((zero_start_dt - utc_start_dt).num_hours().rem_euclid(24), 0);
    }

    #[tokio::test]
    async fn instance_stores_key_ref_not_raw_key() {
        let secrets = MemorySecretStore::default();
        let store = SqliteStore::in_memory(secrets.clone()).unwrap();
        store.upsert_agent(&claude_agent()).unwrap();
        let instance = store
            .create_instance(NewProviderInstance {
                agent_id: "claude".into(),
                agent_ids: None,
                template_id: Some("claude-bailian".into()),
                name: "我的百炼账号".into(),
                remark: None,
                base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1".into(),
                protocol_type: ProtocolType::OpenaiCompatible,
                auth_type: "api-key".into(),
                auth_header: "Authorization".into(),
                api_key: Some("SECRET123".into()),
                extra_headers: None,
                responses_api: None,
            })
            .await
            .unwrap();
        assert!(instance.key_ref.starts_with("instance:"));
        assert_eq!(
            secrets.get_secret(&instance.key_ref).await.unwrap(),
            "SECRET123"
        );
        let listed = store.list_instances("claude").await.unwrap();
        assert_eq!(listed.len(), 1);
    }

    #[tokio::test]
    async fn legacy_provider_can_be_shared_without_copying_keys_or_models() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("agentacle.sqlite3");
        let secrets = MemorySecretStore::default();
        let store = SqliteStore::open(&path, secrets.clone()).unwrap();
        let claude = claude_agent();
        store.upsert_agent(&claude).unwrap();
        for id in ["codex", "gemini"] {
            let mut agent = claude_agent();
            agent.id = id.into();
            agent.name = id.into();
            store.upsert_agent(&agent).unwrap();
        }
        let original = store
            .create_instance(NewProviderInstance {
                agent_id: "claude".into(),
                agent_ids: None,
                template_id: None,
                name: "Shared".into(),
                remark: None,
                base_url: "https://example.invalid/v1".into(),
                protocol_type: ProtocolType::OpenaiCompatible,
                auth_type: "api-key".into(),
                auth_header: "Authorization".into(),
                api_key: Some("synthetic-test-key".into()),
                extra_headers: None,
                responses_api: None,
            })
            .await
            .unwrap();
        let model = store
            .add_model(NewModel {
                provider_instance_id: original.id.clone(),
                display_name: "Model".into(),
                model_name: "model".into(),
                capability_tags: Default::default(),
                context_window: None,
                support_stream: true,
                support_tool: true,
                support_vision: false,
            })
            .await
            .unwrap();
        let old_plan = store
            .create_runtime(NewRuntime {
                agent_id: "claude".into(),
                name: "Existing plan".into(),
                provider_instance_id: original.id.clone(),
                model_id: Some(model.id.clone()),
                role_models: Default::default(),
                is_default: true,
            })
            .await
            .unwrap();
        store
            .connection
            .lock()
            .unwrap()
            .execute_batch(
                "ALTER TABLE provider_instances DROP COLUMN agent_ids_json; PRAGMA user_version=3;",
            )
            .unwrap();
        drop(store);
        let store = SqliteStore::open(&path, secrets.clone()).unwrap();
        assert_eq!(
            store.get_instance(&original.id).await.unwrap().agent_ids,
            ["claude"]
        );
        assert!(store.list_instances("codex").await.unwrap().is_empty());
        assert_eq!(
            store
                .get_runtime(&old_plan.id)
                .await
                .unwrap()
                .model_id
                .as_deref(),
            Some(model.id.as_str()),
        );
        let update = |ids: &[&str]| UpdateProviderInstance {
            id: original.id.clone(),
            agent_ids: Some(ids.iter().map(|id| (*id).into()).collect()),
            name: original.name.clone(),
            remark: None,
            base_url: original.base_url.clone(),
            protocol_type: original.protocol_type,
            auth_type: original.auth_type.clone(),
            auth_header: original.auth_header.clone(),
            api_key: None,
            extra_headers: None,
            enabled: None,
            responses_api: None,
        };
        let shared = store
            .update_instance(update(&["claude", "codex"]))
            .await
            .unwrap();
        assert_eq!(shared.key_ref, original.key_ref);
        assert_eq!(store.list_all_instances().await.unwrap().len(), 1);
        assert_eq!(
            store.list_instances("codex").await.unwrap()[0].id,
            original.id
        );
        assert_eq!(
            store.list_models(&original.id).await.unwrap()[0].id,
            model.id
        );
        let runtime = |id: &str| NewRuntime {
            agent_id: id.into(),
            name: "Plan".into(),
            provider_instance_id: original.id.clone(),
            model_id: Some(model.id.clone()),
            role_models: Default::default(),
            is_default: true,
        };
        assert!(store.create_runtime(runtime("codex")).await.is_ok());
        assert!(store.create_runtime(runtime("gemini")).await.is_err());
        assert!(store.update_instance(update(&["claude"])).await.is_err());
        assert!(store
            .get_instance(&original.id)
            .await
            .unwrap()
            .serves_agent("codex"));
    }

    #[tokio::test]
    async fn delete_instance_removes_dependent_runtimes() {
        let store = store();
        store.upsert_agent(&claude_agent()).unwrap();
        let instance = store
            .create_instance(NewProviderInstance {
                agent_id: "claude".into(),
                agent_ids: None,
                template_id: None,
                name: "deleted-provider".into(),
                remark: None,
                base_url: "https://x".into(),
                protocol_type: ProtocolType::Anthropic,
                auth_type: "api-key".into(),
                auth_header: "x-api-key".into(),
                api_key: Some("k".into()),
                extra_headers: None,
                responses_api: None,
            })
            .await
            .unwrap();
        let model = store
            .add_model(NewModel {
                provider_instance_id: instance.id.clone(),
                display_name: "M".into(),
                model_name: "model-m".into(),
                capability_tags: vec![],
                context_window: None,
                support_stream: true,
                support_tool: true,
                support_vision: false,
            })
            .await
            .unwrap();
        store
            .create_runtime(NewRuntime {
                agent_id: "claude".into(),
                name: "runtime-to-delete".into(),
                provider_instance_id: instance.id.clone(),
                model_id: Some(model.id),
                role_models: Default::default(),
                is_default: true,
            })
            .await
            .unwrap();

        store.delete_instance(&instance.id).await.unwrap();

        let runtimes = store.list_runtimes("claude").await.unwrap();
        assert!(runtimes.is_empty());
    }

    #[tokio::test]
    async fn set_models_preserves_ids_and_deletes_missing() {
        let store = store();
        store.upsert_agent(&claude_agent()).unwrap();
        let instance = store
            .create_instance(NewProviderInstance {
                agent_id: "claude".into(),
                agent_ids: None,
                template_id: None,
                name: "inst".into(),
                remark: None,
                base_url: "https://x".into(),
                protocol_type: ProtocolType::Anthropic,
                auth_type: "api-key".into(),
                auth_header: "x-api-key".into(),
                api_key: Some("k".into()),
                extra_headers: None,
                responses_api: None,
            })
            .await
            .unwrap();
        let a = store
            .add_model(NewModel {
                provider_instance_id: instance.id.clone(),
                display_name: "A".into(),
                model_name: "model-a".into(),
                capability_tags: vec![],
                context_window: None,
                support_stream: true,
                support_tool: true,
                support_vision: false,
            })
            .await
            .unwrap();
        let _b = store
            .add_model(NewModel {
                provider_instance_id: instance.id.clone(),
                display_name: "B".into(),
                model_name: "model-b".into(),
                capability_tags: vec![],
                context_window: None,
                support_stream: true,
                support_tool: true,
                support_vision: false,
            })
            .await
            .unwrap();

        // Replace with {B (renamed display), C}. A is deleted, B keeps its id,
        // C is inserted.
        let result = store
            .set_models(
                &instance.id,
                vec![
                    NewModel {
                        provider_instance_id: instance.id.clone(),
                        display_name: "B-renamed".into(),
                        model_name: "model-b".into(),
                        capability_tags: vec![],
                        context_window: None,
                        support_stream: true,
                        support_tool: true,
                        support_vision: false,
                    },
                    NewModel {
                        provider_instance_id: instance.id.clone(),
                        display_name: "C".into(),
                        model_name: "model-c".into(),
                        capability_tags: vec![],
                        context_window: None,
                        support_stream: true,
                        support_tool: true,
                        support_vision: false,
                    },
                ],
            )
            .await
            .unwrap();

        let names: Vec<String> = result.iter().map(|m| m.model_name.clone()).collect();
        assert_eq!(names, ["model-b", "model-c"]);
        // B preserved its id (id-preserving upsert).
        let b = result.iter().find(|m| m.model_name == "model-b").unwrap();
        assert_eq!(b.id, _b.id);
        assert_eq!(b.display_name, "B-renamed");
        // A is gone.
        assert!(result.iter().all(|m| m.id != a.id));
    }

    #[tokio::test]
    async fn set_models_collapses_legacy_duplicate_rows() {
        // Regression: legacy DBs could hold several rows sharing one
        // (instance, model_name). set_models used to fold them into a single
        // HashMap entry, so deleting the name removed only the survivor while
        // the duplicates lingered — silently, no error, model "not deleted".
        let store = store();
        store.upsert_agent(&claude_agent()).unwrap();
        let instance = store
            .create_instance(NewProviderInstance {
                agent_id: "claude".into(),
                agent_ids: None,
                template_id: None,
                name: "inst".into(),
                remark: None,
                base_url: "https://x".into(),
                protocol_type: ProtocolType::Anthropic,
                auth_type: "api-key".into(),
                auth_header: "x-api-key".into(),
                api_key: Some("k".into()),
                extra_headers: None,
                responses_api: None,
            })
            .await
            .unwrap();

        // Inject three duplicate glm-5.2 rows directly (add_model now upserts,
        // so it can't manufacture duplicates — mirror the legacy state by hand).
        // The unique index created during migrate() would reject the duplicates,
        // so drop it first to simulate a pre-migration legacy DB.
        let referenced_id;
        {
            let conn = store.connection.lock().unwrap();
            conn.execute("DROP INDEX IF EXISTS ux_models_instance_name", [])
                .unwrap();
            for _ in 0..3 {
                conn.execute(
                    "INSERT INTO models
                       (id, provider_instance_id, display_name, model_name, capability_tags,
                        context_window, support_stream, support_tool, support_vision, enabled,
                        created_at, updated_at)
                     VALUES (?1,?2,?3,?4,'[]',NULL,1,1,0,1,?5,?5)",
                    params![
                        Uuid::new_v4().to_string(),
                        &instance.id,
                        "glm-5.2",
                        "glm-5.2",
                        Utc::now().to_rfc3339(),
                    ],
                )
                .unwrap();
            }
            // The runtime references the first-inserted duplicate (oldest).
            referenced_id = conn
                .query_row(
                    "SELECT id FROM models WHERE provider_instance_id = ?1
                     ORDER BY created_at LIMIT 1",
                    params![&instance.id],
                    |row| row.get::<_, String>(0),
                )
                .unwrap();
        }
        store
            .create_runtime(NewRuntime {
                agent_id: "claude".into(),
                name: "默认".into(),
                provider_instance_id: instance.id.clone(),
                model_id: Some(referenced_id.clone()),
                role_models: Default::default(),
                is_default: true,
            })
            .await
            .unwrap();

        // Keeping glm-5.2 collapses the 3 duplicates into 1, and the survivor
        // is the runtime-referenced row (so the runtime stays valid).
        let result = store
            .set_models(
                &instance.id,
                vec![NewModel {
                    provider_instance_id: instance.id.clone(),
                    display_name: "GLM 5.2".into(),
                    model_name: "glm-5.2".into(),
                    capability_tags: vec![],
                    context_window: None,
                    support_stream: true,
                    support_tool: true,
                    support_vision: false,
                }],
            )
            .await
            .unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].id, referenced_id);
        assert_eq!(result[0].display_name, "GLM 5.2");

        // Deleting glm-5.2 while a runtime still points at it must error
        // (previously it silently left the runtime-referenced duplicate behind).
        let err = store
            .set_models(
                &instance.id,
                vec![NewModel {
                    provider_instance_id: instance.id.clone(),
                    display_name: "other".into(),
                    model_name: "other".into(),
                    capability_tags: vec![],
                    context_window: None,
                    support_stream: true,
                    support_tool: true,
                    support_vision: false,
                }],
            )
            .await
            .unwrap_err();
        assert!(format!("{err}").contains("runtime"));
    }

    #[tokio::test]
    async fn dedup_migration_collapses_duplicates_and_keeps_referenced() {
        // The open-time migration must clean the same legacy state so users
        // don't have to save each instance by hand, and must not orphan a
        // runtime whose model_id points at a doomed duplicate.
        let secrets = MemorySecretStore::default();
        let store = SqliteStore::in_memory(secrets).unwrap();
        store.upsert_agent(&claude_agent()).unwrap();
        let instance = store
            .create_instance(NewProviderInstance {
                agent_id: "claude".into(),
                agent_ids: None,
                template_id: None,
                name: "inst".into(),
                remark: None,
                base_url: "https://x".into(),
                protocol_type: ProtocolType::Anthropic,
                auth_type: "api-key".into(),
                auth_header: "x-api-key".into(),
                api_key: Some("k".into()),
                extra_headers: None,
                responses_api: None,
            })
            .await
            .unwrap();

        // Two names, each with duplicate rows; glm-5.2's oldest is referenced.
        // Drop the unique index to mirror a pre-migration legacy DB.
        let referenced;
        {
            let conn = store.connection.lock().unwrap();
            conn.execute("DROP INDEX IF EXISTS ux_models_instance_name", [])
                .unwrap();
            for name in ["glm-5.2", "glm-5.2", "qwen", "qwen"] {
                conn.execute(
                    "INSERT INTO models
                       (id, provider_instance_id, display_name, model_name, capability_tags,
                        context_window, support_stream, support_tool, support_vision, enabled,
                        created_at, updated_at)
                     VALUES (?1,?2,?3,?4,'[]',NULL,1,1,0,1,?5,?5)",
                    params![
                        Uuid::new_v4().to_string(),
                        &instance.id,
                        name,
                        name,
                        Utc::now().to_rfc3339(),
                    ],
                )
                .unwrap();
            }
            referenced = conn
                .query_row(
                    "SELECT id FROM models WHERE provider_instance_id = ?1 AND model_name = 'glm-5.2'
                     ORDER BY created_at LIMIT 1",
                    params![&instance.id],
                    |row| row.get::<_, String>(0),
                )
                .unwrap();
        }
        store
            .create_runtime(NewRuntime {
                agent_id: "claude".into(),
                name: "默认".into(),
                provider_instance_id: instance.id.clone(),
                model_id: Some(referenced.clone()),
                role_models: Default::default(),
                is_default: true,
            })
            .await
            .unwrap();

        // Re-run the baseline migration — it must dedup (the unique index it creates would
        // otherwise fail to build over the duplicate rows).
        store.migrate_baseline().unwrap();

        let models = store.list_models(&instance.id).await.unwrap();
        let names: Vec<&str> = models.iter().map(|m| m.model_name.as_str()).collect();
        assert_eq!(names, ["glm-5.2", "qwen"]);
        // The runtime-referenced row survived.
        assert!(models.iter().any(|m| m.id == referenced));
        // The runtime still resolves.
        let runtimes = store.list_runtimes("claude").await.unwrap();
        assert_eq!(runtimes[0].model_id, Some(referenced));
    }

    #[test]
    fn migration_clears_legacy_gateway_cache_metrics() {
        let store = store();
        store
            .record_request_log(&NewRequestLog {
                usage_source: Some("reported".into()),
                input_tokens: Some(120),
                output_tokens: Some(10),
                cache_creation_input_tokens: Some(120),
                cache_read_input_tokens: Some(0),
                cache_creation_count: Some(1),
                cache_hit_count: Some(0),
                cache_source: Some("gateway".into()),
                ..Default::default()
            })
            .unwrap();
        store
            .record_request_log(&NewRequestLog {
                usage_source: Some("reported".into()),
                input_tokens: Some(80),
                output_tokens: Some(8),
                cache_creation_input_tokens: Some(0),
                cache_read_input_tokens: Some(64),
                cache_creation_count: Some(0),
                cache_hit_count: Some(1),
                cache_source: Some("provider".into()),
                ..Default::default()
            })
            .unwrap();

        store.migrate_baseline().unwrap();

        let logs = store
            .list_request_logs(10, 0, None, None, None, None)
            .unwrap();
        let legacy = logs
            .iter()
            .find(|log| log.input_tokens == Some(120))
            .unwrap();
        assert_eq!(legacy.cache_creation_input_tokens, None);
        assert_eq!(legacy.cache_read_input_tokens, None);
        assert_eq!(legacy.cache_creation_count, None);
        assert_eq!(legacy.cache_hit_count, None);
        assert_eq!(legacy.cache_source, None);

        let provider = logs
            .iter()
            .find(|log| log.input_tokens == Some(80))
            .unwrap();
        assert_eq!(provider.cache_read_input_tokens, Some(64));
        assert_eq!(provider.cache_hit_count, Some(1));
        assert_eq!(provider.cache_source.as_deref(), Some("provider"));
    }

    #[test]
    fn project_plans_are_isolated_by_agent_and_repository() {
        let store = store();
        store
            .set_project_plan("/a/repo", "codex", Some("one"))
            .unwrap();
        store
            .set_project_plan("/b/repo", "codex", Some("two"))
            .unwrap();
        assert_eq!(store.project_plan("/a/repo", "claude").unwrap(), None);
        store.set_project_plan("/a/repo", "codex", None).unwrap();
        assert_eq!(store.project_plan("/a/repo", "codex").unwrap(), None);
        assert_eq!(
            store.project_plan("/b/repo", "codex").unwrap().as_deref(),
            Some("two")
        );
    }

    #[test]
    fn conversation_trace_excludes_other_agents_and_sibling_sessions() {
        let store = store();
        for (agent, launcher, id) in [
            ("codex", "launcher", "one"),
            ("codex", "one", "two"),
            ("claude", "launcher", "one"),
        ] {
            store
                .record_request_log(&NewRequestLog {
                    agent_id: Some(agent.into()),
                    session_id: Some(launcher.into()),
                    conversation_id: Some(id.into()),
                    ..Default::default()
                })
                .unwrap();
        }
        let logs = store.conversation_requests("codex", "one").unwrap();
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0].session_id.as_deref(), Some("launcher"));
        for (conversation, thread) in [("one", "two"), ("generated", "one")] {
            store
                .record_request_log(&NewRequestLog {
                    agent_id: Some("codex".into()),
                    session_id: Some("shared".into()),
                    conversation_id: Some(conversation.into()),
                    correlation_id: Some(format!("thread:{thread}")),
                    ..Default::default()
                })
                .unwrap();
        }
        let logs = store.conversation_requests("codex", "one").unwrap();
        assert_eq!(logs.len(), 2);
        assert!(logs
            .iter()
            .any(|r| r.conversation_id.as_deref() == Some("generated")));
    }

    #[test]
    fn request_scope_filters_before_paginating_and_counting() {
        let store = store();
        for (project, session) in [("one", "a"), ("two", "a"), ("one", "b")] {
            store
                .record_request_log(&NewRequestLog {
                    project_id: Some(project.into()),
                    session_id: Some(session.into()),
                    status_code: Some(401),
                    ..Default::default()
                })
                .unwrap();
        }
        let usage = store.project_usage(None, None).unwrap();
        assert_eq!(usage.len(), 2);
        assert_eq!(usage[0]["requests"], 2);
        assert_eq!(usage[0]["success"], 0);
        let scope = RequestScope {
            project_id: Some("one".into()),
            session_id: Some("b".into()),
            ..Default::default()
        };
        assert_eq!(
            store
                .count_scoped_requests(None, None, Some("error"), None, &scope)
                .unwrap(),
            1
        );
        let rows = store
            .list_scoped_requests(1, 0, None, None, None, None, &scope)
            .unwrap();
        assert_eq!(rows[0].session_id.as_deref(), Some("b"));
        assert_eq!(rows[0].project_id.as_deref(), Some("one"));
    }

    #[test]
    fn request_log_preserves_project_token_attribution() {
        let store = store();
        store
            .record_request_log(&NewRequestLog {
                usage_source: Some("reported".into()),
                project_id: Some("repo-1".into()),
                project_name: Some("agentacle".into()),
                project_path: Some("C:\\work\\agentacle".into()),
                input_tokens: Some(120),
                output_tokens: Some(30),
                ..Default::default()
            })
            .unwrap();

        let logs = store
            .list_request_logs(1, 0, None, None, None, None)
            .unwrap();
        assert_eq!(logs[0].project_id.as_deref(), Some("repo-1"));
        assert_eq!(logs[0].project_name.as_deref(), Some("agentacle"));
        assert_eq!(logs[0].project_path.as_deref(), Some("C:\\work\\agentacle"));
        assert_eq!(
            logs[0].input_tokens.unwrap() + logs[0].output_tokens.unwrap(),
            150
        );
    }

    #[tokio::test]
    async fn extra_headers_round_trip_and_clear() {
        let secrets = MemorySecretStore::default();
        let store = SqliteStore::in_memory(secrets.clone()).unwrap();
        store.upsert_agent(&claude_agent()).unwrap();

        let mut headers = std::collections::HashMap::new();
        headers.insert("OpenAI-Organization".into(), "org-123".into());
        let instance = store
            .create_instance(NewProviderInstance {
                agent_id: "claude".into(),
                agent_ids: None,
                template_id: None,
                name: "inst".into(),
                remark: None,
                base_url: "https://x".into(),
                protocol_type: ProtocolType::OpenaiCompatible,
                auth_type: "api-key".into(),
                auth_header: "Authorization".into(),
                api_key: Some("k".into()),
                extra_headers: Some(headers),
                responses_api: None,
            })
            .await
            .unwrap();
        let headers_ref = instance.headers_ref.clone().expect("headers_ref set");
        let json = secrets.get_secret(&headers_ref).await.unwrap();
        assert!(json.contains("org-123"));

        // Update: replace with a different map.
        let mut headers2 = std::collections::HashMap::new();
        headers2.insert("X-Project".into(), "proj-9".into());
        store
            .update_instance(UpdateProviderInstance {
                id: instance.id.clone(),
                agent_ids: None,
                name: "inst".into(),
                remark: None,
                base_url: "https://x".into(),
                protocol_type: ProtocolType::OpenaiCompatible,
                auth_type: "api-key".into(),
                auth_header: "Authorization".into(),
                api_key: None,
                extra_headers: Some(headers2),
                enabled: None,
                responses_api: None,
            })
            .await
            .unwrap();
        let json2 = secrets.get_secret(&headers_ref).await.unwrap();
        assert!(json2.contains("proj-9"));
        assert!(!json2.contains("org-123"));

        // Update: None leaves headers untouched.
        store
            .update_instance(UpdateProviderInstance {
                id: instance.id.clone(),
                agent_ids: None,
                name: "inst".into(),
                remark: None,
                base_url: "https://x".into(),
                protocol_type: ProtocolType::OpenaiCompatible,
                auth_type: "api-key".into(),
                auth_header: "Authorization".into(),
                api_key: None,
                extra_headers: None,
                enabled: None,
                responses_api: None,
            })
            .await
            .unwrap();
        assert_eq!(
            secrets.get_secret(&headers_ref).await.unwrap(),
            json2,
            "None must not touch headers"
        );

        // Empty map clears (delete the secret).
        store
            .update_instance(UpdateProviderInstance {
                id: instance.id.clone(),
                agent_ids: None,
                name: "inst".into(),
                remark: None,
                base_url: "https://x".into(),
                protocol_type: ProtocolType::OpenaiCompatible,
                auth_type: "api-key".into(),
                auth_header: "Authorization".into(),
                api_key: None,
                extra_headers: Some(std::collections::HashMap::new()),
                enabled: None,
                responses_api: None,
            })
            .await
            .unwrap();
        assert!(
            secrets.get_secret(&headers_ref).await.is_err(),
            "empty map must clear the secret"
        );
    }

    #[test]
    fn today_usage_keeps_unattributed_requests_in_provider_totals() {
        let store = store();
        let filters = UsageFilters {
            time_range: TimeRange::Today,
            agents: vec![],
            providers: vec![],
            models: vec![],
            runtimes: vec![],
            tz_offset_minutes: Some(0),
        };
        assert!(store.get_usage_by_provider(&filters).unwrap().is_empty());
        for id in [Some("one"), Some("two"), None, Some("")] {
            store
                .record_request_log(&NewRequestLog {
                    usage_source: Some("reported".into()),
                    provider_instance_id: id.map(String::from),
                    provider_name: Some("Shared name".into()),
                    input_tokens: Some(100),
                    output_tokens: Some(25),
                    ..Default::default()
                })
                .unwrap();
        }
        let summary = store.get_usage_summary(&filters).unwrap();
        let rows = store.get_usage_by_provider(&filters).unwrap();
        assert_eq!(rows.len(), 3);
        let unknown = rows
            .iter()
            .find(|row| row.provider_instance_id.is_empty())
            .unwrap();
        assert!(unknown.provider_name.is_empty());
        assert_eq!(unknown.total_requests, 2);
        assert_eq!(
            rows.iter().map(|r| r.total_requests).sum::<i64>(),
            summary.total_requests
        );
        assert_eq!(
            rows.iter().map(|r| r.input_tokens).sum::<i64>(),
            summary.total_input_tokens
        );
        assert_eq!(
            rows.iter().map(|r| r.output_tokens).sum::<i64>(),
            summary.total_output_tokens
        );
    }

    #[test]
    fn usage_analytics_counts_cache_creation_hits_and_hit_rate() {
        let store = store();
        store
            .record_request_log(&NewRequestLog {
                usage_source: Some("reported".into()),
                agent_name: Some("Claude Code".into()),
                provider_name: Some("Anthropic".into()),
                model_name: Some("Sonnet".into()),
                runtime_name: Some("Default".into()),
                input_tokens: Some(100),
                output_tokens: Some(20),
                cache_creation_input_tokens: Some(300),
                cache_read_input_tokens: Some(600),
                cache_creation_count: Some(1),
                cache_hit_count: Some(1),
                cache_source: Some("provider".into()),
                ..Default::default()
            })
            .unwrap();
        store
            .record_request_log(&NewRequestLog {
                usage_source: Some("reported".into()),
                agent_name: Some("Codex CLI".into()),
                provider_name: Some("OpenAI".into()),
                model_name: Some("GPT".into()),
                runtime_name: Some("Default".into()),
                input_tokens: Some(50),
                output_tokens: Some(10),
                ..Default::default()
            })
            .unwrap();

        let filters = UsageFilters {
            time_range: TimeRange::Today,
            agents: vec![],
            providers: vec![],
            models: vec![],
            runtimes: vec![],
            tz_offset_minutes: Some(0),
        };
        let summary = store.get_usage_summary(&filters).unwrap();

        assert_eq!(summary.total_input_tokens, 150);
        assert_eq!(summary.total_output_tokens, 30);
        assert_eq!(summary.total_cache_creation_tokens, 300);
        assert_eq!(summary.total_cache_read_tokens, 600);
        assert_eq!(summary.total_cache_creation_count, 1);
        assert_eq!(summary.total_cache_hit_count, 1);
        assert_eq!(summary.total_requests, 2);
        assert!(summary.has_cache_data);
        assert!(summary.has_anthropic_data);
        assert!((summary.cache_hit_rate - 60.0).abs() < 0.001);
        assert_eq!(summary.cache_request_hit_rate, 100.0);

        let trend = store
            .get_usage_trend(&filters, &TimeGranularity::Hourly)
            .unwrap();
        assert_eq!(trend.len(), 1);
        assert_eq!(trend[0].cache_prompt_tokens, 1000);
        assert_eq!(trend[0].cache_creation_tokens, 300);
        assert_eq!(trend[0].cache_read_tokens, 600);
        assert_eq!(trend[0].cache_creation_count, 1);
        assert_eq!(trend[0].cache_hit_count, 1);
        assert_eq!(trend[0].request_count, 2);
    }

    #[test]
    fn activity_usage_groups_requests_by_activity() {
        let store = store();
        store
            .record_request_log(&NewRequestLog {
                usage_source: Some("reported".into()),
                session_id: Some("session-1".into()),
                activity_id: Some("activity-1".into()),
                activity_type: Some("agent_session".into()),
                activity_name: Some("Fix login UI".into()),
                agent_name: Some("Claude Code".into()),
                runtime_name: Some("Work".into()),
                provider_name: Some("Anthropic".into()),
                model_name: Some("Sonnet".into()),
                status_code: Some(200),
                duration_ms: Some(1000),
                input_tokens: Some(100),
                output_tokens: Some(20),
                cache_read_input_tokens: Some(50),
                local_cache_reused_tokens: Some(30),
                ..Default::default()
            })
            .unwrap();
        store
            .record_request_log(&NewRequestLog {
                usage_source: Some("reported".into()),
                session_id: Some("session-1".into()),
                activity_id: Some("activity-1".into()),
                activity_type: Some("agent_session".into()),
                activity_name: Some("Fix login UI".into()),
                agent_name: Some("Claude Code".into()),
                runtime_name: Some("Work".into()),
                provider_name: Some("Anthropic".into()),
                model_name: Some("Sonnet".into()),
                status_code: Some(500),
                duration_ms: Some(3000),
                input_tokens: Some(40),
                output_tokens: Some(10),
                cache_creation_input_tokens: Some(5),
                ..Default::default()
            })
            .unwrap();

        let rows = store
            .list_activity_usage(10, 0, None, None, None, None)
            .unwrap();

        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row.session_id.as_deref(), Some("session-1"));
        assert_eq!(row.conversation_id, "session-1");
        assert_eq!(row.conversation_name, "Agent conversation");
        assert_eq!(row.activity_id, "session-1");
        assert_eq!(row.activity_name, "Agent conversation");
        assert_eq!(row.request_count, 2);
        assert_eq!(row.success_count, 1);
        assert_eq!(row.input_tokens, 140);
        assert_eq!(row.output_tokens, 30);
        assert_eq!(row.cache_creation_tokens, 5);
        assert_eq!(row.cache_read_tokens, 50);
        assert_eq!(row.local_cache_reused_tokens, 30);
        assert_eq!(row.total_tokens, 225);
        assert_eq!(row.avg_latency_ms, Some(2000.0));
        assert_eq!(row.children.len(), 2);
        assert_eq!(row.children[0].activity_name, "Fix login UI");
        assert_eq!(row.children[0].request_count, 1);
        assert_eq!(row.children[0].total_tokens, 55);
        assert_eq!(row.children[1].request_count, 1);
        assert_eq!(row.children[1].total_tokens, 170);
    }

    #[test]
    fn activity_usage_keeps_one_window_with_multiple_request_details() {
        let store = store();
        for activity in ["activity-a", "activity-b"] {
            store
                .record_request_log(&NewRequestLog {
                    usage_source: Some("reported".into()),
                    session_id: Some("session-1".into()),
                    conversation_id: Some("window-1".into()),
                    conversation_name: Some("Shared PowerShell tab".into()),
                    turn_id: Some("window-1:turn:1".into()),
                    turn_index: Some(1),
                    turn_name: Some("Add conversation turn details".into()),
                    activity_id: Some(activity.into()),
                    activity_type: Some("agent_task".into()),
                    activity_name: Some(activity.into()),
                    status_code: Some(200),
                    input_tokens: Some(100),
                    output_tokens: Some(20),
                    ..Default::default()
                })
                .unwrap();
        }

        assert_eq!(
            store.count_activity_usage(None, None, None, None).unwrap(),
            1
        );
        let rows = store
            .list_activity_usage(10, 0, None, None, None, None)
            .unwrap();

        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].conversation_id, "window-1");
        assert_eq!(rows[0].conversation_name, "Shared PowerShell tab");
        assert_eq!(rows[0].request_count, 2);
        assert_eq!(rows[0].children.len(), 2);
        assert_eq!(rows[0].children[0].activity_name, "activity-b");
        assert_eq!(rows[0].children[1].activity_name, "activity-a");
        assert!(rows[0]
            .children
            .iter()
            .all(|child| child.turn_id == "window-1:turn:1"));
        assert!(rows[0]
            .children
            .iter()
            .all(|child| child.turn_name == "Add conversation turn details"));
        assert!(rows[0]
            .children
            .iter()
            .all(|child| child.request_count == 1));
    }

    #[test]
    fn activity_usage_does_not_merge_distinct_windows_with_same_activity() {
        let store = store();
        for conversation in ["conversation-1", "conversation-2"] {
            store
                .record_request_log(&NewRequestLog {
                    usage_source: Some("reported".into()),
                    session_id: Some("session-1".into()),
                    conversation_id: Some(conversation.into()),
                    conversation_name: Some("Optimize settings page".into()),
                    activity_id: Some("activity-1".into()),
                    activity_type: Some("agent_task".into()),
                    activity_name: Some("Optimize settings page".into()),
                    status_code: Some(200),
                    input_tokens: Some(100),
                    output_tokens: Some(20),
                    ..Default::default()
                })
                .unwrap();
        }

        assert_eq!(
            store.count_activity_usage(None, None, None, None).unwrap(),
            2
        );
        let rows = store
            .list_activity_usage(10, 0, None, None, None, None)
            .unwrap();

        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|row| row.request_count == 1));
        assert!(rows.iter().all(|row| row.children.len() == 1));
    }

    #[test]
    fn activity_usage_falls_back_to_conversation_without_activity_id() {
        let store = store();
        for conversation in ["conversation-1", "conversation-2"] {
            store
                .record_request_log(&NewRequestLog {
                    usage_source: Some("reported".into()),
                    session_id: Some("session-1".into()),
                    conversation_id: Some(conversation.into()),
                    conversation_name: Some("Untitled conversation".into()),
                    status_code: Some(200),
                    input_tokens: Some(100),
                    output_tokens: Some(20),
                    ..Default::default()
                })
                .unwrap();
        }

        assert_eq!(
            store.count_activity_usage(None, None, None, None).unwrap(),
            2
        );

        let rows = store
            .list_activity_usage(10, 0, None, None, None, None)
            .unwrap();

        assert_eq!(rows.len(), 2);
        let ids = rows
            .iter()
            .map(|row| row.activity_id.as_str())
            .collect::<std::collections::HashSet<_>>();
        assert!(ids.contains("conversation-1"));
        assert!(ids.contains("conversation-2"));
    }

    #[test]
    fn activity_usage_falls_back_to_session_without_activity_or_conversation() {
        let store = store();
        for idx in 1..=2 {
            store
                .record_request_log(&NewRequestLog {
                    usage_source: Some("reported".into()),
                    session_id: Some("session-1".into()),
                    status_code: Some(200),
                    input_tokens: Some(100 * idx),
                    output_tokens: Some(20),
                    ..Default::default()
                })
                .unwrap();
        }

        assert_eq!(
            store.count_activity_usage(None, None, None, None).unwrap(),
            1
        );

        let rows = store
            .list_activity_usage(10, 0, None, None, None, None)
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].conversation_id, "session-1");
        assert_eq!(rows[0].activity_id, "session-1");
        assert_eq!(rows[0].request_count, 2);
        assert_eq!(rows[0].input_tokens, 300);
    }

    #[test]
    fn usage_analytics_shows_cache_panel_for_read_only_cache_data() {
        let store = store();
        store
            .record_request_log(&NewRequestLog {
                usage_source: Some("reported".into()),
                agent_name: Some("Claude Code".into()),
                provider_name: Some("Anthropic".into()),
                model_name: Some("Sonnet".into()),
                runtime_name: Some("Default".into()),
                input_tokens: Some(100),
                output_tokens: Some(20),
                cache_read_input_tokens: Some(400),
                cache_creation_count: Some(0),
                cache_hit_count: Some(1),
                cache_source: Some("provider".into()),
                ..Default::default()
            })
            .unwrap();

        let filters = UsageFilters {
            time_range: TimeRange::Today,
            agents: vec![],
            providers: vec![],
            models: vec![],
            runtimes: vec![],
            tz_offset_minutes: Some(0),
        };
        let summary = store.get_usage_summary(&filters).unwrap();

        assert_eq!(summary.total_cache_creation_tokens, 0);
        assert_eq!(summary.total_cache_read_tokens, 400);
        assert_eq!(summary.total_cache_creation_count, 0);
        assert_eq!(summary.total_cache_hit_count, 1);
        assert!(summary.has_cache_data);
        assert!(summary.has_anthropic_data);
        assert_eq!(summary.cache_hit_rate, 80.0);
        assert_eq!(summary.cache_request_hit_rate, 100.0);
    }

    #[test]
    fn write_only_cache_data_is_a_cache_sample_in_summary_and_trend() {
        let store = store();
        store
            .record_request_log(&NewRequestLog {
                usage_source: Some("reported".into()),
                input_tokens: Some(100),
                output_tokens: Some(20),
                cache_creation_input_tokens: Some(200),
                cache_creation_count: Some(1),
                cache_source: Some("provider".into()),
                ..Default::default()
            })
            .unwrap();

        let filters = UsageFilters {
            time_range: TimeRange::Today,
            agents: vec![],
            providers: vec![],
            models: vec![],
            runtimes: vec![],
            tz_offset_minutes: Some(0),
        };
        let summary = store.get_usage_summary(&filters).unwrap();
        assert!(summary.has_cache_data);
        assert_eq!(summary.cache_hit_rate, 0.0);
        let trend = store
            .get_usage_trend(&filters, &TimeGranularity::Hourly)
            .unwrap();
        assert_eq!(trend.len(), 1);
        assert_eq!(trend[0].cache_prompt_tokens, 300);
    }

    #[test]
    fn usage_analytics_counts_local_cache_estimates_separately() {
        let store = store();
        store
            .record_request_log(&NewRequestLog {
                usage_source: Some("reported".into()),
                input_tokens: Some(300),
                output_tokens: Some(30),
                local_cache_eligible_tokens: Some(240),
                local_cache_reused_tokens: Some(180),
                local_cache_new_tokens: Some(60),
                local_cache_hit_count: Some(1),
                local_cache_source: Some("local-estimate:v1".into()),
                ..Default::default()
            })
            .unwrap();
        store
            .record_request_log(&NewRequestLog {
                usage_source: Some("reported".into()),
                input_tokens: Some(100),
                output_tokens: Some(10),
                local_cache_eligible_tokens: Some(80),
                local_cache_reused_tokens: Some(0),
                local_cache_new_tokens: Some(80),
                local_cache_hit_count: Some(0),
                local_cache_source: Some("local-estimate:v1".into()),
                ..Default::default()
            })
            .unwrap();

        let filters = UsageFilters {
            time_range: TimeRange::Today,
            agents: vec![],
            providers: vec![],
            models: vec![],
            runtimes: vec![],
            tz_offset_minutes: Some(0),
        };
        let summary = store.get_usage_summary(&filters).unwrap();

        assert_eq!(summary.total_local_cache_eligible_tokens, 320);
        assert_eq!(summary.total_local_cache_reused_tokens, 180);
        assert_eq!(summary.total_local_cache_new_tokens, 140);
        assert_eq!(summary.total_local_cache_hit_count, 1);
        assert!(summary.has_local_cache_data);
        assert_eq!(summary.local_cache_reuse_rate, 56.25);
        assert_eq!(summary.local_cache_request_hit_rate, 50.0);

        let trend = store
            .get_usage_trend(&filters, &TimeGranularity::Hourly)
            .unwrap();
        assert_eq!(trend.len(), 1);
        assert_eq!(trend[0].local_cache_eligible_tokens, 320);
        assert_eq!(trend[0].local_cache_reused_tokens, 180);
        assert_eq!(trend[0].local_cache_new_tokens, 140);
        assert_eq!(trend[0].local_cache_hit_count, 1);
    }

    #[test]
    fn usage_analytics_counts_input_breakdown_estimates() {
        let store = store();
        store
            .record_request_log(&NewRequestLog {
                usage_source: Some("reported".into()),
                input_tokens: Some(420),
                output_tokens: Some(40),
                message_input_tokens: Some(180),
                tool_definition_input_tokens: Some(70),
                tool_result_input_tokens: Some(150),
                other_input_tokens: Some(20),
                input_breakdown_source: Some("request-structure:v1".into()),
                ..Default::default()
            })
            .unwrap();

        let filters = UsageFilters {
            time_range: TimeRange::Today,
            agents: vec![],
            providers: vec![],
            models: vec![],
            runtimes: vec![],
            tz_offset_minutes: Some(0),
        };
        let summary = store.get_usage_summary(&filters).unwrap();

        assert_eq!(summary.total_message_input_tokens, 180);
        assert_eq!(summary.total_tool_definition_input_tokens, 70);
        assert_eq!(summary.total_tool_result_input_tokens, 150);
        assert_eq!(summary.total_other_input_tokens, 20);
        assert!(summary.has_input_breakdown_data);

        let logs = store
            .list_request_logs(10, 0, None, None, None, None)
            .unwrap();
        assert_eq!(logs[0].message_input_tokens, Some(180));
        assert_eq!(
            logs[0].input_breakdown_source.as_deref(),
            Some("request-structure:v1")
        );
    }

    #[tokio::test]
    async fn only_one_default_runtime_per_agent() {
        let store = store();
        store.upsert_agent(&claude_agent()).unwrap();
        let instance = store
            .create_instance(NewProviderInstance {
                agent_id: "claude".into(),
                agent_ids: None,
                template_id: None,
                name: "inst".into(),
                remark: None,
                base_url: "https://api.anthropic.com".into(),
                protocol_type: ProtocolType::Anthropic,
                auth_type: "api-key".into(),
                auth_header: "x-api-key".into(),
                api_key: None,
                extra_headers: None,
                responses_api: None,
            })
            .await
            .unwrap();
        let model = store
            .add_model(NewModel {
                provider_instance_id: instance.id.clone(),
                display_name: "Sonnet".into(),
                model_name: "claude-sonnet-4-5".into(),
                capability_tags: vec![],
                context_window: None,
                support_stream: true,
                support_tool: true,
                support_vision: false,
            })
            .await
            .unwrap();

        let r1 = store
            .create_runtime(NewRuntime {
                agent_id: "claude".into(),
                name: "默认开发".into(),
                provider_instance_id: instance.id.clone(),
                model_id: Some(model.id.clone()),
                role_models: Default::default(),
                is_default: true,
            })
            .await
            .unwrap();
        let r2 = store
            .create_runtime(NewRuntime {
                agent_id: "claude".into(),
                name: "快速编码".into(),
                provider_instance_id: instance.id.clone(),
                model_id: Some(model.id.clone()),
                role_models: Default::default(),
                is_default: true,
            })
            .await
            .unwrap();

        let runtimes = store.list_runtimes("claude").await.unwrap();
        let defaults: Vec<_> = runtimes.iter().filter(|r| r.is_default).collect();
        assert_eq!(defaults.len(), 1);
        assert_eq!(defaults[0].id, r2.id);
        assert_ne!(r1.id, r2.id);
    }

    #[tokio::test]
    async fn runtime_round_trips_role_models() {
        let secrets = MemorySecretStore::default();
        let store = SqliteStore::in_memory(secrets).unwrap();
        store.upsert_agent(&claude_agent()).unwrap();
        let instance = store
            .create_instance(NewProviderInstance {
                agent_id: "claude".into(),
                agent_ids: None,
                template_id: None,
                name: "p".into(),
                remark: None,
                base_url: "https://x".into(),
                protocol_type: ProtocolType::Anthropic,
                auth_type: "api-key".into(),
                auth_header: "x-api-key".into(),
                api_key: Some("k".into()),
                extra_headers: None,
                responses_api: None,
            })
            .await
            .unwrap();
        let model = store
            .add_model(NewModel {
                provider_instance_id: instance.id.clone(),
                display_name: "Pro".into(),
                model_name: "deepseek-v4-pro".into(),
                capability_tags: vec![],
                context_window: None,
                support_stream: true,
                support_tool: true,
                support_vision: false,
            })
            .await
            .unwrap();

        let mut roles = agentacle_core::RoleModelMap::new();
        roles.insert("sonnet".into(), "deepseek-v4-pro".into());
        roles.insert("haiku".into(), "deepseek-v4-flash".into());

        let created = store
            .create_runtime(NewRuntime {
                agent_id: "claude".into(),
                name: "混合".into(),
                provider_instance_id: instance.id.clone(),
                model_id: Some(model.id.clone()),
                role_models: roles.clone(),
                is_default: true,
            })
            .await
            .unwrap();
        assert_eq!(
            created.role_models.get("haiku").unwrap(),
            "deepseek-v4-flash"
        );

        // Round-trips through a fresh read.
        let fetched = store.get_runtime(&created.id).await.unwrap();
        assert_eq!(fetched.role_models, roles);
    }
}
