//! Provider Template marketplace: load developer-maintained JSON templates from
//! `resources/provider_templates/` into SQLite, and upgrade them on version bump
//! without ever touching user-created provider instances.
//!
//! Layout (see `docs/new_product/01-product-specification-v2.md` §5):
//!
//! ```text
//! provider_templates/
//!   version.json            { "claude": 1, ... }
//!   claude/
//!     anthropic.json
//!     deepseek.json
//!     ...
//! ```

use agentacle_core::{
    AgentacleError, ModelDiscoveryType, PresetModel, ProtocolType, ProviderTemplate,
    ResponsesApiSupport, Result, SecretStore,
};
use agentacle_store::SqliteStore;
use serde::Deserialize;
use std::path::{Path, PathBuf};

/// On-disk JSON shape for a single template file. Kept separate from the domain
/// [`ProviderTemplate`] so the wire format can evolve independently.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TemplateFile {
    id: String,
    agent_id: String,
    name: String,
    #[serde(default)]
    logo: Option<String>,
    #[serde(default)]
    website: Option<String>,
    provider_type: String,
    protocol_type: String,
    default_base_url: String,
    auth_type: String,
    auth_header: String,
    model_discovery_type: String,
    #[serde(default)]
    model_discovery_path: Option<String>,
    #[serde(default)]
    preset_models: Vec<PresetModel>,
    #[serde(default)]
    responses_api: Option<String>,
}

impl TemplateFile {
    fn into_domain(self, version: i64) -> Result<ProviderTemplate> {
        Ok(ProviderTemplate {
            id: self.id,
            agent_id: self.agent_id,
            name: self.name,
            logo: self.logo,
            website: self.website,
            provider_type: self.provider_type,
            protocol_type: ProtocolType::parse(&self.protocol_type)?,
            default_base_url: self.default_base_url,
            auth_type: self.auth_type,
            auth_header: self.auth_header,
            model_discovery_type: ModelDiscoveryType::parse(&self.model_discovery_type)?,
            model_discovery_path: self.model_discovery_path,
            preset_models: self.preset_models,
            responses_api: self
                .responses_api
                .and_then(|s| ResponsesApiSupport::parse(&s).ok()),
            enabled: true,
            version,
        })
    }
}

/// Loads and upgrades templates from a resource directory into the store.
pub struct TemplateLoader {
    root: PathBuf,
}

impl TemplateLoader {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Read `version.json` → `{ template_type: version }`.
    fn disk_versions(&self) -> Result<std::collections::HashMap<String, i64>> {
        let path = self.root.join("version.json");
        let raw = std::fs::read_to_string(&path)
            .map_err(|err| AgentacleError::Io(format!("read {}: {err}", path.display())))?;
        serde_json::from_str(&raw).map_err(|err| AgentacleError::Serialization(err.to_string()))
    }

    /// Parse every `*.json` under `{root}/{template_type}/`.
    fn load_type(&self, template_type: &str, version: i64) -> Result<Vec<ProviderTemplate>> {
        let dir = self.root.join(template_type);
        let mut templates = Vec::new();
        let entries = std::fs::read_dir(&dir)
            .map_err(|err| AgentacleError::Io(format!("read dir {}: {err}", dir.display())))?;
        for entry in entries {
            let entry = entry.map_err(|err| AgentacleError::Io(err.to_string()))?;
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let raw = std::fs::read_to_string(&path)
                .map_err(|err| AgentacleError::Io(format!("read {}: {err}", path.display())))?;
            let file: TemplateFile = serde_json::from_str(&raw).map_err(|err| {
                AgentacleError::Serialization(format!("{}: {err}", path.display()))
            })?;
            templates.push(file.into_domain(version)?);
        }
        Ok(templates)
    }

    /// Sync all template types into the store. Templates are upserted on every
    /// startup so a stale `template_versions` row cannot leave the marketplace
    /// empty; user provider instances are untouched.
    pub fn sync<S: SecretStore + Clone + 'static>(&self, store: &SqliteStore<S>) -> Result<()> {
        for (template_type, disk_version) in self.disk_versions()? {
            let db_version = store.template_version(&template_type)?.unwrap_or(0);
            for template in self.load_type(&template_type, disk_version)? {
                store.upsert_template(&template)?;
            }
            if disk_version > db_version {
                store.set_template_version(&template_type, disk_version)?;
            }
        }
        Ok(())
    }
}

/// Convenience: locate the bundled template directory relative to a base dir
/// (e.g. the resource dir resolved by Tauri at runtime).
pub fn resource_root(base: &Path) -> PathBuf {
    let direct = base.join("provider_templates");
    if direct.join("version.json").exists() {
        return direct;
    }

    let nested = base.join("resources").join("provider_templates");
    if nested.join("version.json").exists() {
        return nested;
    }

    direct
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentacle_core::ProviderStore;
    use agentacle_secret_store::MemorySecretStore;
    use std::fs;

    fn write_fixture(root: &Path, version: i64) {
        fs::create_dir_all(root.join("claude")).unwrap();
        fs::write(
            root.join("version.json"),
            format!("{{\"claude\": {version}}}"),
        )
        .unwrap();
        fs::write(
            root.join("claude/anthropic.json"),
            r#"{
              "id": "claude-anthropic",
              "agentId": "claude",
              "name": "Claude Official",
              "providerType": "anthropic",
              "protocolType": "anthropic",
              "defaultBaseUrl": "https://api.anthropic.com",
              "authType": "api-key",
              "authHeader": "x-api-key",
              "modelDiscoveryType": "preset",
              "presetModels": [{ "displayName": "Sonnet", "modelName": "claude-sonnet-4-5" }]
            }"#,
        )
        .unwrap();
    }

    #[tokio::test]
    async fn imports_templates_on_first_run() {
        let tmp = tempfile::tempdir().unwrap();
        write_fixture(tmp.path(), 1);
        let store = SqliteStore::in_memory(MemorySecretStore::default()).unwrap();

        TemplateLoader::new(tmp.path()).sync(&store).unwrap();

        let templates = store.list_templates("claude").await.unwrap();
        assert_eq!(templates.len(), 1);
        assert_eq!(templates[0].id, "claude-anthropic");
        assert_eq!(templates[0].preset_models.len(), 1);
        assert_eq!(store.template_version("claude").unwrap(), Some(1));
    }

    #[tokio::test]
    async fn second_run_same_version_is_noop() {
        let tmp = tempfile::tempdir().unwrap();
        write_fixture(tmp.path(), 1);
        let store = SqliteStore::in_memory(MemorySecretStore::default()).unwrap();
        let loader = TemplateLoader::new(tmp.path());
        loader.sync(&store).unwrap();
        loader.sync(&store).unwrap(); // no version bump → skip
        let templates = store.list_templates("claude").await.unwrap();
        assert_eq!(templates.len(), 1);
    }

    #[tokio::test]
    async fn same_version_reimports_missing_templates() {
        let tmp = tempfile::tempdir().unwrap();
        write_fixture(tmp.path(), 1);
        let store = SqliteStore::in_memory(MemorySecretStore::default()).unwrap();
        store.set_template_version("claude", 1).unwrap();

        TemplateLoader::new(tmp.path()).sync(&store).unwrap();

        let templates = store.list_templates("claude").await.unwrap();
        assert_eq!(templates.len(), 1);
        assert_eq!(templates[0].id, "claude-anthropic");
    }

    #[test]
    fn resource_root_supports_tauri_debug_resources_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let nested = tmp.path().join("resources").join("provider_templates");
        write_fixture(&nested, 1);

        assert_eq!(resource_root(tmp.path()), nested);
    }

    #[tokio::test]
    async fn upgrade_bumps_version_and_upserts() {
        let tmp = tempfile::tempdir().unwrap();
        write_fixture(tmp.path(), 1);
        let store = SqliteStore::in_memory(MemorySecretStore::default()).unwrap();
        let loader = TemplateLoader::new(tmp.path());
        loader.sync(&store).unwrap();

        // Bump version and change the template name.
        fs::write(tmp.path().join("version.json"), "{\"claude\": 2}").unwrap();
        fs::write(
            tmp.path().join("claude/anthropic.json"),
            r#"{
              "id": "claude-anthropic",
              "agentId": "claude",
              "name": "Claude Official v2",
              "providerType": "anthropic",
              "protocolType": "anthropic",
              "defaultBaseUrl": "https://api.anthropic.com",
              "authType": "api-key",
              "authHeader": "x-api-key",
              "modelDiscoveryType": "preset",
              "presetModels": []
            }"#,
        )
        .unwrap();
        loader.sync(&store).unwrap();

        let templates = store.list_templates("claude").await.unwrap();
        assert_eq!(templates[0].name, "Claude Official v2");
        assert_eq!(store.template_version("claude").unwrap(), Some(2));
    }
}
