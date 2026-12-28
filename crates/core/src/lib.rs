use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;

pub mod legacy;
pub mod monitor_protocol;
pub mod options;
pub mod session_activity;
pub mod session_chat;
pub mod session_link;
pub mod session_trace;
pub mod terminal;
pub mod v2;
pub use monitor_protocol::*;
pub use session_activity::*;
pub use v2::*;

#[derive(Debug, thiserror::Error)]
pub enum AgentacleError {
    #[error("not found: {0}")]
    NotFound(String),
    #[error("unsupported operation: {0}")]
    Unsupported(String),
    #[error("validation failed: {0}")]
    Validation(String),
    #[error("secret store error: {0}")]
    Secret(String),
    #[error("storage error: {0}")]
    Storage(String),
    #[error("io error: {0}")]
    Io(String),
    #[error("serialization error: {0}")]
    Serialization(String),
}

pub type Result<T> = std::result::Result<T, AgentacleError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Platform {
    Windows,
    Macos,
    Linux,
}

impl Platform {
    pub fn current() -> Self {
        if cfg!(target_os = "windows") {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::Macos
        } else {
            Self::Linux
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AgentStatus {
    Detected,
    NotFound,
    Partial,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedAgent {
    pub agent_id: String,
    pub name: String,
    pub installed: bool,
    pub config_paths: Vec<PathBuf>,
    pub active_config_path: Option<PathBuf>,
    pub version: Option<String>,
    pub status: AgentStatus,
}

// ── Agent config adapters ───────────────────────────────────────────────
// What `agent_adapters` / `config_manager` / `backup_manager` work with:
// reading an agent's own config file, validating it, and replacing it only
// after a backup.

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProviderType {
    OpenAI,
    Anthropic,
    Google,
    OpenRouter,
    CustomProxy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AuthType {
    ApiKey,
    OAuth,
    Cookie,
    LocalLogin,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AccountStatus {
    Unknown,
    Healthy,
    Invalid,
    RateLimited,
    QuotaExceeded,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentConfig {
    pub agent_id: String,
    pub config_path: PathBuf,
    pub raw: Value,
    pub parsed: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: String,
    pub name: String,
    pub provider: ProviderType,
    pub auth_type: AuthType,
    pub secret_ref: Option<String>,
    pub base_url: Option<String>,
    pub model: Option<String>,
    pub tags: Vec<String>,
    pub status: AccountStatus,
    pub bound_agents: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupResult {
    pub id: String,
    pub agent_id: String,
    pub source_path: PathBuf,
    pub backup_path: PathBuf,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidationResult {
    pub valid: bool,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwitchResult {
    pub agent_id: String,
    pub account_id: String,
    pub backup: BackupResult,
}

#[async_trait]
pub trait AgentAdapter: Send + Sync {
    fn agent_id(&self) -> &str;
    async fn detect(&self) -> Result<DetectedAgent>;
    async fn read_config(&self, config_path: PathBuf) -> Result<AgentConfig>;
    async fn apply_account(&self, account: &Account, api_key: Option<&str>)
        -> Result<SwitchResult>;
    async fn validate_config(&self, config: &AgentConfig) -> Result<ValidationResult>;
    async fn backup(&self) -> Result<BackupResult>;
    async fn restore(&self, backup_id: &str) -> Result<()>;
}

#[async_trait]
pub trait SecretStore: Send + Sync {
    async fn set_secret(&self, reference: &str, value: &str) -> Result<()>;
    async fn get_secret(&self, reference: &str) -> Result<String>;
    async fn delete_secret(&self, reference: &str) -> Result<()>;
}

pub fn now() -> DateTime<Utc> {
    Utc::now()
}
