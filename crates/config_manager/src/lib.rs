use agentacle_backup_manager::BackupManager;
use agentacle_core::{AgentConfig, AgentacleError, BackupResult, Result};
use serde_json::Value;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct ConfigManager {
    backups: BackupManager,
}

impl ConfigManager {
    pub fn new(backups: BackupManager) -> Self {
        Self { backups }
    }

    pub fn read_json(&self, agent_id: &str, path: &Path) -> Result<AgentConfig> {
        let raw = fs::read_to_string(path).map_err(io_err)?;
        let parsed: Value = serde_json::from_str(&raw)
            .map_err(|err| AgentacleError::Serialization(err.to_string()))?;
        Ok(AgentConfig {
            agent_id: agent_id.to_string(),
            config_path: path.to_path_buf(),
            raw: parsed.clone(),
            parsed,
        })
    }

    pub fn write_json_with_backup(
        &self,
        agent_id: &str,
        path: &Path,
        value: &Value,
    ) -> Result<BackupResult> {
        let backup = self.backups.create_backup(agent_id, path)?;
        let content = serde_json::to_string_pretty(value)
            .map_err(|err| AgentacleError::Serialization(err.to_string()))?;
        match atomic_write(path, content.as_bytes()) {
            Ok(()) => Ok(backup),
            Err(err) => Err(err),
        }
    }

    pub fn backup(&self, agent_id: &str, path: &Path) -> Result<BackupResult> {
        self.backups.create_backup(agent_id, path)
    }

    /// Back up the original snapshot and reject intervening edits before replacing it.
    pub fn write_json_if_unchanged(
        &self,
        agent_id: &str,
        path: &Path,
        original: Option<&Value>,
        initial: &Value,
        value: &Value,
    ) -> Result<BackupResult> {
        let content = serde_json::to_vec_pretty(value)
            .map_err(|err| AgentacleError::Serialization(err.to_string()))?;
        let backup = if original.is_some() {
            self.backup(agent_id, path)?
        } else {
            // On first use, back up the empty configuration without creating the target.
            let dir = tempfile::tempdir().map_err(io_err)?;
            let baseline =
                dir.path().join(path.file_name().ok_or_else(|| {
                    AgentacleError::Validation("missing config file name".into())
                })?);
            fs::write(&baseline, initial.to_string()).map_err(io_err)?;
            let mut backup = self.backup(agent_id, &baseline)?;
            backup.source_path = path.to_owned();
            backup
        };
        let parent = path
            .parent()
            .ok_or_else(|| AgentacleError::Io("missing parent".into()))?;
        let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(io_err)?;
        temp.write_all(&content).map_err(io_err)?;
        temp.flush().map_err(io_err)?;
        if let Some(expected) = original {
            let snapshot = fs::read(&backup.backup_path).map_err(io_err)?;
            if serde_json::from_slice::<Value>(&snapshot).as_ref().ok() != Some(expected)
                || fs::read(path).map_err(io_err)? != snapshot
            {
                return Err(AgentacleError::Validation(
                    "config changed during update".into(),
                ));
            }
            temp.persist(path).map_err(|err| io_err(err.error))?;
        } else {
            temp.persist_noclobber(path)
                .map_err(|err| io_err(err.error))?;
        }
        Ok(backup)
    }
}

pub fn atomic_write(path: &Path, content: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| AgentacleError::Io(format!("missing parent for {}", path.display())))?;
    fs::create_dir_all(parent).map_err(io_err)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(io_err)?;
    temp.write_all(content).map_err(io_err)?;
    temp.flush().map_err(io_err)?;
    let temp_path = temp.into_temp_path();
    if path.exists() {
        fs::remove_file(path).map_err(io_err)?;
    }
    temp_path
        .persist(path)
        .map(|_| ())
        .map_err(|err| io_err(err.error))
}

pub fn find_first_existing(paths: &[PathBuf]) -> Option<PathBuf> {
    paths.iter().find(|path| path.exists()).cloned()
}

fn io_err(err: std::io::Error) -> AgentacleError {
    AgentacleError::Io(err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentacle_backup_manager::BackupManager;

    #[test]
    fn concurrent_edit_is_not_overwritten_and_backup_is_retained() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("models.json");
        let root = tmp.path().join("backups");
        let manager = ConfigManager::new(BackupManager::new(root.clone()));
        let empty = serde_json::json!([]);
        fs::write(&path, "[1]").unwrap();
        let result =
            manager.write_json_if_unchanged("workbuddy", &path, Some(&empty), &empty, &empty);
        assert!(matches!(result, Err(AgentacleError::Validation(_))));
        assert_eq!(fs::read_to_string(path).unwrap(), "[1]");
        let dir = fs::read_dir(root.join("workbuddy"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert_eq!(fs::read_to_string(dir.join("models.json")).unwrap(), "[1]");
    }

    #[test]
    fn writes_json_after_backup() {
        let temp = tempfile::tempdir().unwrap();
        let config = temp.path().join("settings.json");
        fs::write(&config, "{\"provider\":\"old\"}").unwrap();
        let manager = ConfigManager::new(BackupManager::new(temp.path().join("backups")));
        let backup = manager
            .write_json_with_backup("gemini", &config, &serde_json::json!({ "provider": "new" }))
            .unwrap();
        assert!(backup.backup_path.exists());
        assert!(fs::read_to_string(config).unwrap().contains("new"));
    }
}
