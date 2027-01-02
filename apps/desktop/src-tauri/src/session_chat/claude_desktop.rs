//! Desktop's local Code index supplies labels only. The shared Claude Code
//! transcript remains the authority for history, trace and execution.
use super::{Deserialize, Entry, LocalSession, Serialize, Target};
use std::path::{Path, PathBuf};

#[derive(Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(super) enum Source {
    Linked,
    Missing,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    session_id: String,
    cli_session_id: String,
    cwd: PathBuf,
    title: Option<String>,
    last_activity_at: i64,
    #[serde(default)]
    is_archived: bool,
}

fn regular(path: &Path, directory: bool) -> bool {
    let Ok(meta) = path.symlink_metadata() else {
        return false;
    };
    #[cfg(windows)]
    if std::os::windows::fs::MetadataExt::file_attributes(&meta) & 0x400 != 0 {
        return false;
    }
    if directory {
        meta.is_dir()
    } else {
        meta.is_file() && meta.len() <= 256 * 1024
    }
}

fn uuid(id: &str) -> bool {
    id.len() == 36 && uuid::Uuid::parse_str(id).is_ok()
}

fn read(path: &Path) -> Option<Record> {
    if path.extension()? != "json"
        || !uuid(path.file_stem()?.to_str()?.strip_prefix("local_")?)
        || !regular(path, false)
    {
        return None;
    }
    let mut record: Record = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    if record.session_id != path.file_stem()?.to_str()?
        || !uuid(&record.cli_session_id)
        || !record.cwd.is_absolute()
        || (cfg!(windows) && record.cwd.to_str()?.starts_with(['\\', '/']))
        || record.cwd.to_str()?.chars().any(char::is_control)
        || record
            .cwd
            .components()
            .any(|part| part == std::path::Component::ParentDir)
        || !(0..=253402300799999).contains(&record.last_activity_at)
    {
        return None;
    }
    record.title = record
        .title
        .as_deref()
        .and_then(crate::workbench::display_title);
    Some(record)
}

#[derive(Default)]
pub(super) struct Index(Vec<Record>);

impl Index {
    pub(super) fn load() -> Self {
        dirs::config_dir()
            .as_deref()
            .map(Self::scan)
            .unwrap_or_default()
    }

    fn scan(config: &Path) -> Self {
        let mut files = Vec::new();
        for app in ["Claude", "Claude-3p"] {
            let root = config.join(app);
            if !regular(&root, true) {
                continue;
            }
            // Only descend the two account directories of local Code.
            let mut dirs = vec![root.join("claude-code-sessions")];
            for depth in 0..=2 {
                let mut next = Vec::new();
                for dir in dirs {
                    if !regular(&dir, true) {
                        continue;
                    }
                    let Ok(entries) = std::fs::read_dir(dir) else {
                        continue;
                    };
                    for entry in entries.flatten() {
                        if depth < 2 {
                            if entry.file_name().to_str().is_some_and(uuid) {
                                next.push(entry.path());
                            }
                        } else if entry.file_name().to_string_lossy().starts_with("local_")
                            && regular(&entry.path(), false)
                        {
                            if let Ok(at) = entry.metadata().and_then(|m| m.modified()) {
                                files.push((at, entry.path()));
                            }
                        }
                    }
                }
                dirs = next;
            }
        }
        files.sort_unstable_by(|a, b| b.cmp(a));
        let mut records: Vec<_> = files
            .into_iter()
            .take(64)
            .filter_map(|(_, p)| read(&p))
            .collect();
        records.sort_by_key(|r| std::cmp::Reverse(r.last_activity_at));
        let mut seen = std::collections::HashSet::new();
        records.retain(|r| seen.insert(r.cli_session_id.clone()) && !r.is_archived);
        Self(records)
    }

    pub(super) fn link(&mut self, session: &mut LocalSession) -> Option<Source> {
        let id = &session.activity.session_id;
        if session.activity.agent_id != "claude" {
            return None;
        }
        let index = self
            .0
            .iter()
            .position(|record| record.cli_session_id == *id)?;
        let record = self.0.remove(index);
        if session.file.file_stem()?.to_str()? != id
            || !agentacle_takeover::same_dir(&record.cwd, &session.cwd)
        {
            return None;
        }
        session.title = record.title.or(session.title.take());
        Some(Source::Linked)
    }

    // Never add index-only rows to session_inventory: resolve() must not
    // authorize a launch or deletion from Desktop metadata alone.
    pub(super) fn missing(self) -> impl Iterator<Item = Entry> {
        self.0.into_iter().filter_map(|record| {
            Some(Entry {
                trace_project_id: None,
                target: Target {
                    agent_id: "claude".into(),
                    project_id: record.cwd.to_str()?.to_owned(),
                    session_id: record.cli_session_id,
                },
                project_name: record.cwd.file_name()?.to_str()?.to_owned(),
                title: record.title,
                last_activity_at: chrono::DateTime::from_timestamp_millis(record.last_activity_at)?
                    .to_rfc3339(),
                claude_desktop: Some(Source::Missing),
                outcome: None,
                terminal_id: None,
                terminal: false,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentacle_core::{discover_local_sessions, session_chat as chat, session_trace};
    use serde_json::json;
    use std::fs;
    use uuid::Uuid;

    fn index(root: &Path, app: &str, id: &str, cwd: &Path, title: &str) -> PathBuf {
        let folder = root
            .join(app)
            .join("claude-code-sessions")
            .join(Uuid::new_v4().to_string())
            .join(Uuid::new_v4().to_string());
        fs::create_dir_all(&folder).unwrap();
        let local = format!("local_{}", Uuid::new_v4());
        let file = folder.join(format!("{local}.json"));
        let record = json!({"sessionId":local,"cliSessionId":id,"cwd":cwd,"title":title,
            "lastActivityAt":1700000000000_i64,"remoteMcpServersConfig":{"private":"not-for-ui"}});
        fs::write(&file, record.to_string()).unwrap();
        file
    }

    #[test]
    fn missing_transcript_is_metadata_only_and_rejects_invalid_indexes() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let id = Uuid::new_v4().to_string();
        let cwd = root.join("demo");
        let file = index(root, "Claude", &id, &cwd, "token=hidden");
        index(root, "Claude-3p", "not-an-id", &cwd, "Bad ID");
        index(
            root,
            "Claude",
            &Uuid::new_v4().to_string(),
            Path::new("relative"),
            "Bad cwd",
        );
        let rows: Vec<_> = Index::scan(root).missing().collect();
        assert_eq!(rows.len(), 1);
        let row = serde_json::to_value(&rows[0]).unwrap();
        assert_eq!(row["claudeDesktop"], "missing");
        assert_eq!(row["sessionId"], id);
        assert!(row["title"].is_null());
        assert!(!row.to_string().contains("not-for-ui"));
        let mut data: serde_json::Value =
            serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        data["isArchived"] = json!(true);
        fs::write(&file, data.to_string()).unwrap();
        assert!(Index::scan(root).0.is_empty());
        fs::write(&file, "{").unwrap();
        assert!(Index::scan(root).0.is_empty());
    }

    #[test]
    fn desktop_keeps_one_claude_transcript_for_history_resume_and_trace() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path();
        let dir = home.join(".claude/projects/demo");
        fs::create_dir_all(&dir).unwrap();
        let id = Uuid::new_v4().to_string();
        let cwd = home.join("demo");
        fs::create_dir_all(&cwd).unwrap();
        let user = json!({"sessionId":id,"cwd":cwd,"timestamp":"2026-01-01T00:00:00Z",
            "type":"user","message":{"role":"user","content":"hello"}});
        let answer = json!({"sessionId":id,"cwd":cwd,"timestamp":"2026-01-01T00:00:03Z",
            "type":"assistant","message":{"role":"assistant","id":"a","stop_reason":"end_turn",
            "content":[{"type":"text","text":"done"}],"usage":{"input_tokens":3,"output_tokens":2}}});
        fs::write(
            dir.join(format!("{id}.jsonl")),
            format!("{user}\n{answer}\n"),
        )
        .unwrap();
        let sub = dir.join(&id).join("subagents");
        fs::create_dir_all(&sub).unwrap();
        fs::write(sub.join("agent-child.jsonl"), user.to_string()).unwrap();
        let mut sessions = discover_local_sessions(home);
        assert_eq!(sessions.len(), 1);
        let s = &mut sessions[0];
        assert!(Index::scan(home).link(s).is_none());
        index(home, "Claude", &id, &home.join("other"), "Wrong");
        assert!(Index::scan(home).link(s).is_none());
        let file = index(home, "Claude-3p", &id, &cwd, "Desktop title");
        let mut data: serde_json::Value =
            serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        data["lastActivityAt"] = json!(1700000001000_i64);
        fs::write(file, data.to_string()).unwrap();
        let mut desktop = Index::scan(home);
        assert!(matches!(desktop.link(s), Some(Source::Linked)));
        assert!(desktop.0.is_empty());
        assert_eq!(s.title.as_deref(), Some("Desktop title"));
        let checked = chat::recheck(home, s).unwrap();
        assert_eq!(checked.cwd, cwd);
        assert_eq!(chat::history(home, &checked).unwrap().messages.len(), 2);
        assert_eq!(session_trace::read(home, &checked).unwrap().turns.len(), 1);
        let args = chat::arguments(
            &checked.activity.agent_id,
            Some(&checked.activity.session_id),
        )
        .unwrap();
        assert_eq!(&args[args.len() - 2..], &["--resume", &id]);
        s.activity.state = agentacle_core::AgentSessionState::Running;
        assert_eq!(super::super::native(s, false).unwrap_err(), "busy");
    }
}
