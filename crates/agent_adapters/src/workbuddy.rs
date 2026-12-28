use super::*;
use agentacle_core::Model;
use std::collections::HashSet;

pub(super) fn validate(value: &Value) -> ValidationResult {
    let mut ids = HashSet::new();
    let valid = value.as_array().is_some_and(|entries| {
        entries.iter().all(|entry| {
            entry["id"]
                .as_str()
                .is_some_and(|id| !id.trim().is_empty() && ids.insert(id))
        })
    });
    ValidationResult {
        valid,
        message: (!valid).then(|| "expected a WorkBuddy model array with unique IDs".into()),
    }
}

impl JsonAgentAdapter {
    /// Only model identifiers may leave the adapter. Other fields can contain credentials.
    pub fn workbuddy_chat_models(home: &std::path::Path) -> Vec<String> {
        let path = home.join(".workbuddy/models.json");
        if path.is_symlink() || path.parent().is_some_and(|dir| dir.is_symlink()) {
            return Vec::new();
        }
        let Some(Value::Array(entries)) = std::fs::read(path)
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok())
        else {
            return Vec::new();
        };
        let mut models = Vec::new();
        for entry in entries {
            let Some(id) = entry["id"].as_str() else {
                continue;
            };
            if entry["vendor"] != "Custom"
                || id.is_empty()
                || id.len() > 160
                || !id
                    .chars()
                    .all(|c| c.is_alphanumeric() || "-_./:".contains(c))
                || id.to_ascii_lowercase().contains("embedding")
                || agentacle_core::session_chat::mask(id) != id
            {
                continue;
            }
            if !models.iter().any(|item| item == id) {
                models.push(id.to_owned());
            }
        }
        models
    }

    pub fn workbuddy() -> Result<Self> {
        Ok(Self::new("workbuddy", BackupManager::default_root()?))
    }

    pub async fn apply_workbuddy_models(
        &self,
        models: &[Model],
        url: &str,
        api_key: &str,
    ) -> Result<BackupResult> {
        let detected = self.detect().await?;
        if self.agent_id != "workbuddy" || !detected.installed {
            return Err(AgentacleError::NotFound("WorkBuddy configuration".into()));
        }
        let path = detected
            .config_paths
            .first()
            .ok_or_else(|| AgentacleError::NotFound("WorkBuddy models.json".into()))?;
        if path.is_symlink() || path.parent().is_some_and(|dir| dir.is_symlink()) {
            return Err(AgentacleError::Unsupported(
                "linked WorkBuddy config".into(),
            ));
        }
        let original = if detected.active_config_path.is_some() {
            let config = self.read_config(path.clone()).await?;
            if !self.validate_config(&config).await?.valid {
                return Err(AgentacleError::Unsupported(
                    "unknown WorkBuddy config".into(),
                ));
            }
            Some(config.parsed)
        } else {
            None
        };
        let empty = json!([]);
        let mut updated = original.as_ref().unwrap_or(&empty).clone();
        let entries = updated
            .as_array_mut()
            .ok_or_else(|| AgentacleError::Unsupported("expected WorkBuddy model array".into()))?;
        if models.is_empty() || url.trim().is_empty() || api_key.trim().is_empty() {
            return Err(AgentacleError::Validation(
                "incomplete WorkBuddy provider".into(),
            ));
        }
        let mut ids = HashSet::new();
        for model in models {
            let id = model.model_name.trim();
            if !model.enabled || id.is_empty() || !ids.insert(id) {
                return Err(AgentacleError::Validation("invalid WorkBuddy model".into()));
            }
            let entry = match entries.iter_mut().find(|entry| entry["id"] == id) {
                Some(entry) if entry["vendor"] == "Custom" => entry,
                Some(_) => return Err(AgentacleError::Unsupported("model ID in use".into())),
                None => {
                    entries.push(json!({
                        "id": id, "vendor": "Custom",
                        "supportsToolCall": model.support_tool,
                        "supportsImages": model.support_vision,
                        "supportsReasoning": false,
                        "useCustomProtocol": false
                    }));
                    entries.last_mut().unwrap()
                }
            };
            // Keep WorkBuddy's advanced capabilities and other user-defined fields.
            entry["name"] = json!(model.display_name);
            // A gateway base URL must receive the standard /chat/completions suffix.
            if url.starts_with("http://127.0.0.1:") && url.ends_with("/workbuddy/v1") {
                entry["useCustomProtocol"] = json!(false);
            }
            entry["url"] = json!(url);
            entry["apiKey"] = json!(api_key);
        }
        self.config_manager.write_json_if_unchanged(
            &self.agent_id,
            path,
            original.as_ref(),
            &empty,
            &updated,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentacle_agent_registry::AgentRule;
    use std::{fs, path::Path};

    #[test]
    fn workbuddy_chat_choices_only_return_usable_custom_ids() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join(".workbuddy");
        fs::create_dir(&dir).unwrap();
        fs::write(
            dir.join("models.json"),
            json!([
                {"vendor":"Custom","id":"local/chat","apiKey":"placeholder"},
                {"vendor":"Custom","id":"local/chat"},
                {"vendor":"Custom","id":"sk-dummy"},
                {"vendor":"Custom","id":"text-embedding-v4"},
                {"vendor":"Custom","id":"bad\nvalue"},
                {"vendor":"Other","id":"auto"}
            ])
            .to_string(),
        )
        .unwrap();
        assert_eq!(
            JsonAgentAdapter::workbuddy_chat_models(home.path()),
            ["local/chat"]
        );
    }

    fn adapter(dir: &Path) -> JsonAgentAdapter {
        let mut adapter = JsonAgentAdapter::new("workbuddy", dir.join("backups"));
        adapter.registry = AgentRegistry::new(vec![AgentRule {
            id: "workbuddy".into(),
            name: "WorkBuddy".into(),
            paths: ["windows", "macos", "linux"]
                .into_iter()
                .map(|os| (os.to_owned(), vec![dir.to_string_lossy().into_owned()]))
                .collect(),
            config_files: vec!["models.json".into()],
        }]);
        adapter
    }

    fn model(id: &str) -> Model {
        Model {
            id: "internal-id".into(),
            provider_instance_id: "provider".into(),
            display_name: format!("Label {id}"),
            model_name: id.into(),
            capability_tags: vec![],
            context_window: None,
            support_stream: true,
            support_tool: true,
            support_vision: false,
            enabled: true,
        }
    }

    const URL: &str = "https://example.invalid/v1";

    #[tokio::test]
    async fn first_apply_backs_up_empty_list_and_leaves_settings_untouched() {
        let tmp = tempfile::tempdir().unwrap();
        let adapter = adapter(tmp.path());
        let settings = tmp.path().join("settings.json");
        fs::write(&settings, "{}").unwrap();
        let backup = adapter
            .apply_workbuddy_models(&[model("alpha")], URL, "placeholder")
            .await
            .unwrap();
        assert_eq!(backup.source_path, tmp.path().join("models.json"));
        assert_eq!(fs::read_to_string(backup.backup_path).unwrap(), "[]");
        assert_eq!(fs::read_to_string(settings).unwrap(), "{}");
        let entry = adapter
            .read_config(backup.source_path)
            .await
            .unwrap()
            .parsed;
        assert_eq!(entry[0]["vendor"], "Custom");
        assert_eq!(entry[0]["id"], "alpha");
        assert_eq!(entry[0]["name"], "Label alpha");
        assert_eq!(entry[0]["url"], URL);
        assert!(entry[0]["apiKey"] == "placeholder");
    }

    #[tokio::test]
    async fn reapplies_without_duplicates_preserves_capabilities_and_restores_original() {
        let tmp = tempfile::tempdir().unwrap();
        let adapter = adapter(tmp.path());
        let path = tmp.path().join("models.json");
        let original = json!([
            {"id":"other", "vendor":"Other", "extra":7},
            {"id":"alpha", "vendor":"Custom", "supportsImages":true, "reasoning":{"level":2}}
        ]);
        fs::write(&path, original.to_string()).unwrap();
        let models = [model("alpha"), model("beta")];
        let backup = adapter
            .apply_workbuddy_models(&models, URL, "first")
            .await
            .unwrap();
        adapter
            .apply_workbuddy_models(&models, URL, "second")
            .await
            .unwrap();
        let entries = adapter.read_config(path.clone()).await.unwrap().parsed;
        assert_eq!(entries.as_array().unwrap().len(), 3);
        assert_eq!(entries[0], original[0]);
        assert_eq!(entries[1]["supportsImages"], true);
        assert_eq!(entries[1]["reasoning"]["level"], 2);
        assert!(entries[1]["apiKey"] == "second" && entries[2]["apiKey"] == "second");
        BackupManager::new(tmp.path().join("backups"))
            .restore(&backup)
            .unwrap();
        assert_eq!(fs::read_to_string(path).unwrap(), original.to_string());
    }

    #[tokio::test]
    async fn rejects_invalid_files_and_conflicts_without_partial_updates() {
        let tmp = tempfile::tempdir().unwrap();
        let adapter = adapter(tmp.path());
        let path = tmp.path().join("models.json");
        for content in [
            "{",
            "{}",
            "[null]",
            r#"[{"id":"x"},{"id":"x"}]"#,
            r#"[{"id":"taken","vendor":"Other"}]"#,
        ] {
            fs::write(&path, content).unwrap();
            let err = adapter
                .apply_workbuddy_models(&[model("new"), model("taken")], URL, "placeholder")
                .await
                .unwrap_err();
            assert!(!err.to_string().contains("placeholder"));
            assert_eq!(fs::read_to_string(&path).unwrap(), content);
        }
    }
}
