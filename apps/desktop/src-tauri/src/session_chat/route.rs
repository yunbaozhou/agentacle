//! Persist only the confirmed selection, never the CLI gateway's temporary credentials.
use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Choice {
    pub runtime_id: String,
    pub provider_id: String,
    pub model_id: Option<String>,
}

fn path(root: &Path, agent: &str, id: &str) -> io::Result<PathBuf> {
    let id = match agent {
        "codex" | "claude" => id,
        "deepseek-harness" => id
            .strip_prefix("session-")
            .ok_or(io::ErrorKind::InvalidInput)?,
        _ => return Err(io::ErrorKind::InvalidInput.into()),
    };
    let uuid = uuid::Uuid::parse_str(id).map_err(|_| io::ErrorKind::InvalidInput)?;
    Ok(root
        .join("chat-routes")
        .join(agent)
        .join(format!("{uuid}.json")))
}

fn read(file: &Path) -> io::Result<Option<Choice>> {
    match fs::read(file) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn write(file: &Path, choice: Option<&Choice>) -> io::Result<()> {
    let parent = file.parent().ok_or(io::ErrorKind::InvalidInput)?;
    if file.try_exists()? {
        if read(file).ok().flatten().as_ref() == choice && choice.is_some() {
            return Ok(());
        }
        fs::copy(file, file.with_extension("bak"))?;
    } else if choice.is_none() {
        return Ok(());
    }
    if let Some(choice) = choice {
        fs::create_dir_all(parent)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        serde_json::to_writer(&mut temp, choice)?;
        temp.persist(file).map_err(|e| e.error)?;
    } else {
        fs::remove_file(file)?;
    }
    Ok(())
}

pub(crate) fn load(agent: &str, id: &str) -> super::Result<Option<Choice>> {
    if !matches!(agent, "codex" | "claude" | "deepseek-harness")
        || agentacle_core::session_chat::arguments(agent, Some(id)).is_none()
    {
        return Ok(None);
    }
    let root = crate::data_dir().map_err(|_| "runtimeUnavailable")?;
    path(&root, agent, id)
        .and_then(|file| read(&file))
        .map_err(|_| "runtimeUnavailable")
}

pub(super) fn save(agent: &str, id: &str, choice: Option<&Choice>) -> super::Result<()> {
    let root = crate::data_dir().map_err(|_| "routeSaveFailed")?;
    path(&root, agent, id)
        .and_then(|file| write(&file, choice))
        .map_err(|_| "routeSaveFailed")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes_survive_reopen_and_are_isolated_by_agent_and_thread() {
        let root = tempfile::tempdir().unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let file = path(root.path(), "codex", &id).unwrap();
        let choice = Choice {
            runtime_id: "r".into(),
            provider_id: "p".into(),
            model_id: Some("m".into()),
        };
        write(&file, Some(&choice)).unwrap();
        assert_eq!(read(&file).unwrap(), Some(choice.clone()));
        assert_eq!(
            read(&path(root.path(), "claude", &id).unwrap()).unwrap(),
            None
        );
        assert_eq!(
            read(&path(root.path(), "codex", &uuid::Uuid::new_v4().to_string()).unwrap()).unwrap(),
            None
        );
        assert!(path(root.path(), "codex", "../x").is_err());
        write(&file, None).unwrap();
        assert_eq!(read(&file).unwrap(), None);
        assert_eq!(read(&file.with_extension("bak")).unwrap(), Some(choice));
        fs::write(&file, b"bad").unwrap();
        assert!(read(&file).is_err());
    }
}
