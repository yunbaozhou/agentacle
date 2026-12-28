use agentacle_agent_registry::AgentRegistry;
use agentacle_backup_manager::BackupManager;
use agentacle_config_manager::ConfigManager;
use agentacle_core::{
    Account, AgentAdapter, AgentConfig, AgentacleError, BackupResult, DetectedAgent, Platform,
    ProviderType, Result, SwitchResult, ValidationResult,
};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::path::PathBuf;

mod claude_desktop;
mod harness;
mod workbuddy;

#[derive(Debug, Clone)]
pub struct JsonAgentAdapter {
    agent_id: String,
    registry: AgentRegistry,
    config_manager: ConfigManager,
}

impl JsonAgentAdapter {
    pub fn new(agent_id: impl Into<String>, backup_root: PathBuf) -> Self {
        Self {
            agent_id: agent_id.into(),
            registry: AgentRegistry::builtin(),
            config_manager: ConfigManager::new(BackupManager::new(backup_root)),
        }
    }

    fn active_path(&self) -> Result<PathBuf> {
        let detected = self.registry.detect(Platform::current());
        detected
            .into_iter()
            .find(|agent| agent.agent_id == self.agent_id)
            .and_then(|agent| agent.active_config_path)
            .ok_or_else(|| AgentacleError::NotFound(format!("active config for {}", self.agent_id)))
    }

    fn account_patch(&self, account: &Account, api_key: Option<&str>) -> Result<Value> {
        let api_key = api_key
            .ok_or_else(|| AgentacleError::Secret("account has no readable api key".into()))?;
        if self.agent_id == "claude-code" {
            return Ok(json!({
                "env": claude_env(account, api_key)
            }));
        }

        let provider = provider_key(&account.provider);
        Ok(json!({
            "agentacle": {
                "accountId": account.id,
                "accountName": account.name,
                "provider": provider,
                "baseUrl": account.base_url,
                "model": account.model,
                "managed": true
            },
            "provider": provider,
            "baseUrl": account.base_url,
            "model": account.model,
            "apiKey": api_key
        }))
    }
}

#[async_trait]
impl AgentAdapter for JsonAgentAdapter {
    fn agent_id(&self) -> &str {
        &self.agent_id
    }

    async fn detect(&self) -> Result<DetectedAgent> {
        self.registry
            .detect(Platform::current())
            .into_iter()
            .find(|agent| agent.agent_id == self.agent_id)
            .ok_or_else(|| AgentacleError::NotFound(format!("agent {}", self.agent_id)))
    }

    async fn read_config(&self, config_path: PathBuf) -> Result<AgentConfig> {
        if self.agent_id == harness::ID {
            return harness::read_summary(config_path);
        }
        match config_path.extension().and_then(|ext| ext.to_str()) {
            Some("json") => self.config_manager.read_json(&self.agent_id, &config_path),
            _ => Err(AgentacleError::Unsupported(format!(
                "{} only supports safe JSON writes in MVP",
                self.agent_id
            ))),
        }
    }

    async fn apply_account(
        &self,
        account: &Account,
        api_key: Option<&str>,
    ) -> Result<SwitchResult> {
        if self.agent_id == harness::ID {
            return Err(AgentacleError::Unsupported(
                "Apply DeepSeek Harness models from the desktop provider card".into(),
            ));
        }
        if self.agent_id == "workbuddy" {
            return Err(AgentacleError::Unsupported(
                "Apply WorkBuddy models from the desktop provider card".into(),
            ));
        }
        let path = self.active_path()?;
        if path.file_name().and_then(|name| name.to_str()) == Some("auth.json") {
            return Err(AgentacleError::Unsupported(format!(
                "{} auth.json is an official login token file and is read-only for Agentacle",
                self.agent_id
            )));
        }
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            return Err(AgentacleError::Unsupported(format!(
                "{} config is not a JSON file that Agentacle can safely mutate",
                self.agent_id
            )));
        }

        let mut value = if path.exists() {
            self.config_manager.read_json(&self.agent_id, &path)?.parsed
        } else {
            json!({})
        };

        let patch = self.account_patch(account, api_key)?;
        merge_object(&mut value, patch)?;
        if self.agent_id == "claude-code" {
            remove_claude_managed_legacy_fields(&mut value);
        }
        let backup = self
            .config_manager
            .write_json_with_backup(&self.agent_id, &path, &value)?;

        Ok(SwitchResult {
            agent_id: self.agent_id.clone(),
            account_id: account.id.clone(),
            backup,
        })
    }

    async fn validate_config(&self, config: &AgentConfig) -> Result<ValidationResult> {
        if self.agent_id == harness::ID {
            return Ok(ValidationResult {
                valid: config.agent_id == harness::ID && config.parsed["providerCount"].is_u64(),
                message: None,
            });
        }
        if self.agent_id == "workbuddy" {
            return Ok(workbuddy::validate(&config.parsed));
        }
        Ok(ValidationResult {
            valid: config.parsed.is_object(),
            message: if config.parsed.is_object() {
                None
            } else {
                Some("config must be a JSON object".into())
            },
        })
    }

    async fn backup(&self) -> Result<BackupResult> {
        let path = self.active_path()?;
        self.config_manager.backup(&self.agent_id, &path)
    }

    async fn restore(&self, _backup_id: &str) -> Result<()> {
        Err(AgentacleError::Unsupported(
            "restore by backup id requires backup metadata store wiring".into(),
        ))
    }
}

pub fn builtin_adapters(backup_root: PathBuf) -> Vec<JsonAgentAdapter> {
    [
        "claude-code",
        "codex",
        "gemini",
        "cursor",
        "workbuddy",
        harness::ID,
    ]
    .into_iter()
    .map(|agent_id| JsonAgentAdapter::new(agent_id, backup_root.clone()))
    .collect()
}

fn merge_object(target: &mut Value, patch: Value) -> Result<()> {
    let target_obj = target
        .as_object_mut()
        .ok_or_else(|| AgentacleError::Validation("target config must be a JSON object".into()))?;
    let patch_obj = patch
        .as_object()
        .ok_or_else(|| AgentacleError::Validation("patch must be a JSON object".into()))?;
    for (key, value) in patch_obj {
        match (target_obj.get_mut(key), value) {
            (Some(target_value), Value::Object(patch_nested)) => {
                if let Some(target_nested) = target_value.as_object_mut() {
                    for (nested_key, nested_value) in patch_nested {
                        target_nested.insert(nested_key.clone(), nested_value.clone());
                    }
                    continue;
                }
            }
            _ => {}
        }
        target_obj.insert(key.clone(), value.clone());
    }
    Ok(())
}

fn claude_env(account: &Account, api_key: &str) -> Value {
    let base_url = account.base_url.as_deref().unwrap_or_default();
    let model = account.model.as_deref().unwrap_or_default();
    json!({
        "ANTHROPIC_BASE_URL": base_url,
        "ANTHROPIC_API_KEY": api_key,
        "ANTHROPIC_AUTH_TOKEN": api_key,
        "ANTHROPIC_MODEL": model,
        "ANTHROPIC_DEFAULT_SONNET_MODEL": model,
        "ANTHROPIC_DEFAULT_OPUS_MODEL": model,
        "ANTHROPIC_DEFAULT_HAIKU_MODEL": model
    })
}

fn remove_claude_managed_legacy_fields(value: &mut Value) {
    let Some(obj) = value.as_object_mut() else {
        return;
    };

    obj.remove("agentacle");
    obj.remove("runtimedeck"); // written under the product's earlier name
    obj.remove("provider");
    obj.remove("baseUrl");
    obj.remove("model");
    obj.remove("apiKey");
}

fn provider_key(provider: &ProviderType) -> &'static str {
    match provider {
        ProviderType::OpenAI => "openai",
        ProviderType::Anthropic => "anthropic",
        ProviderType::Google => "google",
        ProviderType::OpenRouter => "openrouter",
        ProviderType::CustomProxy => "custom-proxy",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentacle_core::{AccountStatus, AuthType};
    use chrono::Utc;

    #[tokio::test]
    async fn rejects_non_json_config_for_safe_mvp_writes() {
        let temp = tempfile::tempdir().unwrap();
        let adapter = JsonAgentAdapter::new("codex", temp.path().join("backups"));
        let err = adapter
            .read_config(temp.path().join("config.toml"))
            .await
            .unwrap_err();
        assert!(matches!(err, AgentacleError::Unsupported(_)));
    }

    #[test]
    fn patch_does_not_log_or_redact_secret_it_only_builds_config_value() {
        let adapter = JsonAgentAdapter::new("gemini", PathBuf::from("backups"));
        let account = Account {
            id: "a1".into(),
            name: "Personal".into(),
            provider: ProviderType::Google,
            auth_type: AuthType::ApiKey,
            secret_ref: Some("account:a1:api_key".into()),
            base_url: None,
            model: Some("gemini-pro".into()),
            tags: vec![],
            status: AccountStatus::Unknown,
            bound_agents: vec![],
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        let value = adapter
            .account_patch(&account, Some("secret-value"))
            .unwrap();
        assert_eq!(value["agentacle"]["provider"], "google");
    }

    #[test]
    fn claude_patch_writes_env_and_preserves_other_env() {
        let adapter = JsonAgentAdapter::new("claude-code", PathBuf::from("backups"));
        let account = Account {
            id: "a1".into(),
            name: "Gateway".into(),
            provider: ProviderType::Anthropic,
            auth_type: AuthType::ApiKey,
            secret_ref: Some("account:a1:api_key".into()),
            base_url: Some("http://127.0.0.1:8788".into()),
            model: Some("qwen3.7-max".into()),
            tags: vec![],
            status: AccountStatus::Unknown,
            bound_agents: vec![],
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        let mut value = json!({
            "agentacle": {
                "managed": true,
                "accountName": "old"
            },
            "runtimedeck": { "managed": true },
            "apiKey": "runtimedeck-gateway",
            "baseUrl": "http://127.0.0.1:8788",
            "model": "old-model",
            "provider": "anthropic",
            "env": {
                "PATH": "keep-me"
            },
            "statusLine": {
                "type": "command",
                "command": "npx -y ccstatusline@latest",
                "padding": 0
            },
            "theme": "light"
        });

        let patch = adapter
            .account_patch(&account, Some("runtimedeck-gateway"))
            .unwrap();
        merge_object(&mut value, patch).unwrap();
        remove_claude_managed_legacy_fields(&mut value);

        let env = value["env"].as_object().unwrap();
        assert_eq!(env.get("PATH").unwrap(), "keep-me");
        assert_eq!(env["ANTHROPIC_BASE_URL"], "http://127.0.0.1:8788");
        assert_eq!(env["ANTHROPIC_API_KEY"], "runtimedeck-gateway");
        assert_eq!(env["ANTHROPIC_AUTH_TOKEN"], "runtimedeck-gateway");
        assert_eq!(env["ANTHROPIC_MODEL"], "qwen3.7-max");
        assert_eq!(env["ANTHROPIC_DEFAULT_SONNET_MODEL"], "qwen3.7-max");
        assert_eq!(env["ANTHROPIC_DEFAULT_OPUS_MODEL"], "qwen3.7-max");
        assert_eq!(env["ANTHROPIC_DEFAULT_HAIKU_MODEL"], "qwen3.7-max");
        assert!(value.get("agentacle").is_none());
        assert!(value.get("runtimedeck").is_none());
        assert!(value.get("apiKey").is_none());
        assert!(value.get("baseUrl").is_none());
        assert!(value.get("model").is_none());
        assert!(value.get("provider").is_none());
        assert_eq!(value["statusLine"]["type"], "command");
        assert_eq!(value["theme"], "light");
    }
}
