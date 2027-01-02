use super::{Command, Entry, Result, Target, WINDOW_LABEL};
use std::{collections::VecDeque, path::PathBuf, sync::Mutex};
use tauri_plugin_dialog::DialogExt;

// Only reuse a directory after resolving the source again in the backend.
struct Draft {
    id: String,
    agent: String,
    project: String,
    cwd: PathBuf,
    resolved: PathBuf,
}
static DRAFTS: Mutex<VecDeque<Draft>> = Mutex::new(VecDeque::new());

pub(super) fn models(agent: &str) -> Vec<String> {
    if agent != "workbuddy" {
        return Vec::new();
    }
    dirs::home_dir()
        .map(|dir| agentacle_agent_adapters::JsonAgentAdapter::workbuddy_chat_models(&dir))
        .unwrap_or_default()
}

pub(super) fn is_draft(target: &Target) -> bool {
    target.session_id.starts_with("draft-")
}

pub(super) fn executable(agent: &str) -> Result<Command> {
    if agent == "deepseek-harness" {
        return agentacle_takeover::resolve_official("dsh")
            .filter(|path| path.is_absolute())
            .map(Command::new)
            .ok_or("missing");
    }
    if agent == "workbuddy" {
        #[cfg(windows)]
        if let Some((node, entry)) = agentacle_takeover::workbuddy_cli() {
            let config = dirs::home_dir()
                .ok_or("workbuddyMissing")?
                .join(".workbuddy");
            let mut command = Command::new(node);
            command
                .arg(entry)
                .env("CODEBUDDY_FORCE_LITE_WB_BUNDLE", "1")
                .env("CODEBUDDY_CONFIG_DIR", &config)
                .env("WORKBUDDY_CONFIG_DIR", &config)
                .args([
                    "-p",
                    "--verbose",
                    "--input-format",
                    "stream-json",
                    "--output-format",
                    "stream-json",
                    "--permission-mode",
                    "default",
                ]);
            return Ok(command);
        }
        return Err("workbuddyMissing");
    }
    if !matches!(agent, "codex" | "claude") {
        return Err("unsupported");
    }
    agentacle_takeover::resolve_official(agent)
        .filter(|p| p.is_absolute())
        .map(Command::new)
        .ok_or("missing")
}

pub(super) fn directory(target: &Target) -> Result<PathBuf> {
    let drafts = DRAFTS.lock().map_err(|_| "unavailable")?;
    let entry = drafts
        .iter()
        .find(|d| {
            d.id == target.session_id
                && d.agent == target.agent_id
                && d.project == target.project_id
        })
        .ok_or("directory")?;
    if !entry.cwd.is_dir() || entry.cwd.canonicalize().ok().as_ref() != Some(&entry.resolved) {
        return Err("directory");
    }
    Ok(entry.cwd.clone())
}

fn register(agent: String, cwd: PathBuf) -> Result<Entry> {
    if !cwd.is_absolute() || !cwd.is_dir() || cwd.to_str().is_none() {
        return Err("directory");
    }
    let resolved = cwd.canonicalize().map_err(|_| "directory")?;
    let root = agentacle_core::find_project_root(&cwd);
    let project = root.to_str().ok_or("directory")?.to_owned();
    let project_name = root
        .file_name()
        .ok_or("directory")?
        .to_string_lossy()
        .into_owned();
    let id = format!("draft-{}", uuid::Uuid::new_v4());
    let mut drafts = DRAFTS.lock().map_err(|_| "unavailable")?;
    if drafts.len() >= 64 {
        drafts.pop_front();
    }
    drafts.push_back(Draft {
        id: id.clone(),
        agent: agent.clone(),
        project: project.clone(),
        cwd,
        resolved,
    });
    Ok(Entry {
        trace_project_id: None,
        target: Target {
            agent_id: agent,
            session_id: id,
            project_id: project,
        },
        title: None,
        project_name,
        last_activity_at: chrono::Utc::now().to_rfc3339(),
        outcome: None,
        claude_desktop: None,
        terminal_id: None,
        terminal: false,
    })
}

fn temporary_chat(agent: String, base: &std::path::Path) -> Result<Entry> {
    let dir = tempfile::Builder::new()
        .prefix("agt-chat-")
        .rand_bytes(16)
        .tempdir_in(base)
        .map_err(|_| "directory")?;
    let entry = register(agent, dir.path().to_owned())?;
    // Resuming the transcript requires its original cwd, even after restarting.
    let _ = dir.keep();
    Ok(entry)
}

#[tauri::command]
pub async fn chat_pick_project(
    window: tauri::WebviewWindow,
    agent_id: String,
    source: Option<Target>,
    temporary: Option<bool>,
) -> Result<Option<Entry>> {
    if window.label() != WINDOW_LABEL {
        return Err("unavailable");
    }
    executable(&agent_id)?;
    if temporary == Some(true) {
        if source.is_some() {
            return Err("invalid");
        }
        return temporary_chat(agent_id, &std::env::temp_dir()).map(Some);
    }
    if let Some(source) = source {
        let root = if is_draft(&source) {
            agentacle_core::find_project_root(&directory(&source)?)
        } else {
            super::resolve(&source)?.1.activity.project_path
        };
        if root.to_str() != Some(source.project_id.as_str()) {
            return Err("directory");
        }
        return register(agent_id, root).map(Some);
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    window
        .dialog()
        .file()
        .set_parent(&window)
        .pick_folder(move |folder| {
            let _ = tx.send(folder);
        });
    let Some(folder) = rx.await.map_err(|_| "directory")? else {
        return Ok(None);
    };
    register(agent_id, folder.into_path().map_err(|_| "directory")?).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temporary_chats_have_independent_resumable_directories() {
        let base = tempfile::tempdir().unwrap();
        let first = temporary_chat("codex".into(), base.path()).unwrap();
        let second = temporary_chat("codex".into(), base.path()).unwrap();
        let cwd = directory(&first.target).unwrap();
        assert_eq!(cwd.parent(), Some(base.path()));
        assert_ne!(cwd, directory(&second.target).unwrap());
        assert_eq!(std::fs::read_dir(&cwd).unwrap().count(), 0);
        std::fs::remove_dir(cwd).unwrap();
        assert_eq!(directory(&first.target), Err("directory"));
        assert!(directory(&second.target).is_ok());
    }

    #[test]
    fn draft_is_bound_to_selected_agent_and_working_directory() {
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir(repo.path().join(".git")).unwrap();
        let sub = repo.path().join("nested");
        std::fs::create_dir(&sub).unwrap();
        let mut target = register("claude".into(), sub.clone()).unwrap().target;
        assert_eq!(directory(&target).unwrap(), sub);
        assert_eq!(
            PathBuf::from(&target.project_id),
            agentacle_core::find_project_root(repo.path())
        );
        target.agent_id = "codex".into();
        assert!(directory(&target).is_err());
        target.agent_id = "claude".into();
        target.project_id = "unselected".into();
        assert!(directory(&target).is_err());
        assert!(executable("unknown").is_err());
    }
}
