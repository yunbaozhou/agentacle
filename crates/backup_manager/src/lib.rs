use agentacle_core::{AgentacleError, BackupResult, Result};
use chrono::Utc;
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;
use walkdir::WalkDir;

#[derive(Debug, Clone)]
pub struct BackupManager {
    root: PathBuf,
    retain: usize,
}

impl BackupManager {
    pub fn new(root: PathBuf) -> Self {
        Self { root, retain: 20 }
    }

    pub fn default_root() -> Result<PathBuf> {
        let home = dirs::home_dir()
            .ok_or_else(|| AgentacleError::Io("home directory not found".into()))?;
        Ok(home.join(".agentacle").join("backups"))
    }

    pub fn create_backup(&self, agent_id: &str, source: &Path) -> Result<BackupResult> {
        if !source.exists() {
            return Err(AgentacleError::NotFound(format!(
                "config path {}",
                source.display()
            )));
        }

        let created_at = Utc::now();
        let timestamp = created_at.format("%Y%m%d%H%M%S%.3f").to_string();
        let id = Uuid::new_v4().to_string();
        let backup_dir = self.root.join(agent_id).join(format!("{timestamp}-{id}"));
        fs::create_dir_all(&backup_dir).map_err(io_err)?;

        let backup_path = if source.is_dir() {
            let target = backup_dir.join("config");
            copy_dir(source, &target)?;
            target
        } else {
            let file_name = source
                .file_name()
                .ok_or_else(|| AgentacleError::Io(format!("invalid path {}", source.display())))?;
            let target = backup_dir.join(file_name);
            fs::copy(source, &target).map_err(io_err)?;
            target
        };

        self.prune(agent_id)?;

        Ok(BackupResult {
            id,
            agent_id: agent_id.to_string(),
            source_path: source.to_path_buf(),
            backup_path,
            created_at,
        })
    }

    pub fn restore(&self, backup: &BackupResult) -> Result<()> {
        if !backup.backup_path.exists() {
            return Err(AgentacleError::NotFound(format!(
                "backup {}",
                backup.backup_path.display()
            )));
        }

        if backup.backup_path.is_dir() {
            if backup.source_path.exists() {
                fs::remove_dir_all(&backup.source_path).map_err(io_err)?;
            }
            copy_dir(&backup.backup_path, &backup.source_path)
        } else {
            if let Some(parent) = backup.source_path.parent() {
                fs::create_dir_all(parent).map_err(io_err)?;
            }
            fs::copy(&backup.backup_path, &backup.source_path).map_err(io_err)?;
            Ok(())
        }
    }

    fn prune(&self, agent_id: &str) -> Result<()> {
        let dir = self.root.join(agent_id);
        if !dir.exists() {
            return Ok(());
        }

        let mut entries = fs::read_dir(&dir)
            .map_err(io_err)?
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.path().is_dir())
            .collect::<Vec<_>>();

        entries.sort_by_key(|entry| entry.file_name());
        let remove_count = entries.len().saturating_sub(self.retain);
        for entry in entries.into_iter().take(remove_count) {
            fs::remove_dir_all(entry.path()).map_err(io_err)?;
        }
        Ok(())
    }
}

fn copy_dir(source: &Path, target: &Path) -> Result<()> {
    for entry in WalkDir::new(source) {
        let entry = entry.map_err(|err| AgentacleError::Io(err.to_string()))?;
        let relative = entry
            .path()
            .strip_prefix(source)
            .map_err(|err| AgentacleError::Io(err.to_string()))?;
        let destination = target.join(relative);
        if entry.file_type().is_dir() {
            fs::create_dir_all(&destination).map_err(io_err)?;
        } else {
            if let Some(parent) = destination.parent() {
                fs::create_dir_all(parent).map_err(io_err)?;
            }
            fs::copy(entry.path(), destination).map_err(io_err)?;
        }
    }
    Ok(())
}

fn io_err(err: std::io::Error) -> AgentacleError {
    AgentacleError::Io(err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn creates_and_restores_file_backup() {
        let temp = tempfile::tempdir().unwrap();
        let config = temp.path().join("settings.json");
        let mut file = fs::File::create(&config).unwrap();
        writeln!(file, "{{\"model\":\"a\"}}").unwrap();

        let manager = BackupManager::new(temp.path().join("backups"));
        let backup = manager.create_backup("codex", &config).unwrap();
        fs::write(&config, "{\"model\":\"b\"}").unwrap();

        manager.restore(&backup).unwrap();
        let restored = fs::read_to_string(&config).unwrap();
        assert!(restored.contains("\"a\""));
    }

    #[test]
    fn prunes_to_recent_twenty_backups() {
        let temp = tempfile::tempdir().unwrap();
        let config = temp.path().join("settings.json");
        fs::write(&config, "{}").unwrap();
        let manager = BackupManager::new(temp.path().join("backups"));

        for _ in 0..25 {
            manager.create_backup("claude-code", &config).unwrap();
        }

        let count = fs::read_dir(temp.path().join("backups").join("claude-code"))
            .unwrap()
            .count();
        assert_eq!(count, 20);
    }
}
