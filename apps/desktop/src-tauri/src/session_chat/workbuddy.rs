use super::{
    chat, projects, session_activity_snapshot, LocalSession, Result, Target, WINDOW_LABEL,
};
use rusqlite::{Connection, OpenFlags};
use std::{path::Path, time::Duration};
use tauri_plugin_shell::ShellExt;

const WAIT_MS: i64 = 10 * 60 * 1000;

fn check_source(window: &tauri::WebviewWindow, target: &Target) -> Result<()> {
    if window.label() != WINDOW_LABEL || target.agent_id != "workbuddy" {
        return Err("unavailable");
    }
    Ok(())
}

fn task_url(cwd: &Path) -> Result<tauri::Url> {
    #[cfg(windows)]
    if !matches!(cwd.components().next(), Some(std::path::Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_)))
    {
        return Err("directory");
    }
    if !cwd.is_absolute() {
        return Err("directory");
    }
    let mut url = tauri::Url::parse("workbuddy://task").map_err(|_| "unavailable")?;
    // WorkBuddy requires a content block for a new task. Never put the draft in a URL.
    url.query_pairs_mut()
        .append_pair("action", "start")
        .append_pair("promptContentBlocks", r#"[{"type":"text","text":""}]"#)
        .append_pair("cwd", cwd.to_str().ok_or("directory")?);
    if url.as_str().len() > 2048 {
        return Err("directory");
    }
    Ok(url)
}

#[tauri::command]
pub async fn chat_workbuddy_new(window: tauri::WebviewWindow, target: Target) -> Result<i64> {
    check_source(&window, &target)?;
    let url = task_url(&projects::directory(&target)?)?;
    let since = chrono::Utc::now().timestamp_millis();
    #[allow(deprecated)]
    window
        .shell()
        .open(url.to_string(), None)
        .map_err(|_| "unavailable")?;
    Ok(since)
}

fn same_directory(a: &Path, b: &Path) -> bool {
    #[cfg(windows)]
    {
        let normalize = |p: &Path| p.to_string_lossy().replace('/', "\\");
        normalize(a)
            .trim_end_matches('\\')
            .eq_ignore_ascii_case(normalize(b).trim_end_matches('\\'))
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

fn find_task(
    home: &Path,
    cwd: &Path,
    since: i64,
    now: i64,
    prompt: &str,
    inventory: impl FnOnce() -> Vec<LocalSession>,
) -> Result<Option<Target>> {
    if since <= 0 || since > now || now - since > WAIT_MS {
        return Err("workbuddyExpired");
    }
    let prompt = prompt.trim().replace("\r\n", "\n");
    if prompt.is_empty()
        || prompt.chars().count() > 16000
        || prompt.contains("••••••")
        || chat::mask(&prompt) != prompt
    {
        return Err("workbuddyManual");
    }
    let db = Connection::open_with_flags(
        home.join(".workbuddy/workbuddy.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .map_err(|_| "unavailable")?;
    db.busy_timeout(Duration::ZERO).map_err(|_| "unavailable")?;
    let mut stmt = db
        .prepare(
            "SELECT id, cwd FROM sessions WHERE created_at BETWEEN ?1 AND ?2
         AND deleted_at IS NULL AND transport = 'local' LIMIT 65",
        )
        .map_err(|_| "unavailable")?;
    let candidates = stmt
        .query_map([since, now], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
        })
        .map_err(|_| "unavailable")?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|_| "unavailable")?;
    if candidates.len() > 64 {
        return Err("workbuddyManual");
    }
    let sessions = std::cell::LazyCell::new(inventory);
    let mut found = None;
    for (id, path) in candidates {
        if !path.is_some_and(|p| same_directory(Path::new(&p), cwd))
            || crate::workbench::workbuddy_thread_url(&id).is_none()
        {
            continue;
        }
        // The client index and transcript can appear in either order. Wait for both.
        let mut matches = sessions
            .iter()
            .filter(|s| s.activity.agent_id == "workbuddy" && s.activity.session_id == id);
        let Some(session) = matches.next().and_then(|s| chat::recheck(home, s)) else {
            return Ok(None);
        };
        if matches.next().is_some()
            || session.file.file_stem() != Some(id.as_ref())
            || !same_directory(&session.cwd, cwd)
        {
            return Err("workbuddyManual");
        }
        let history = chat::history(home, &session).map_err(|_| "unavailable")?;
        if history.partial {
            return Err("workbuddyManual");
        }
        let Some(first) = history.messages.iter().find(|m| m.role == chat::Role::User) else {
            return Ok(None);
        };
        if first.content.replace("\r\n", "\n") != prompt
            || first.at.is_some_and(|at| at < since || at > now)
        {
            continue;
        }
        if found.is_some() {
            return Err("workbuddyManual");
        }
        found = Some(Target {
            agent_id: session.activity.agent_id,
            project_id: session.activity.project_path.to_string_lossy().into_owned(),
            session_id: id,
        });
    }
    Ok(found)
}

#[tauri::command]
pub async fn chat_workbuddy_match(
    window: tauri::WebviewWindow,
    target: Target,
    since: i64,
    prompt: String,
) -> Result<Option<Target>> {
    check_source(&window, &target)?;
    tauri::async_runtime::spawn_blocking(move || {
        let cwd = projects::directory(&target)?;
        let home = dirs::home_dir().ok_or("unavailable")?;
        find_task(
            &home,
            &cwd,
            since,
            chrono::Utc::now().timestamp_millis(),
            &prompt,
            session_activity_snapshot,
        )
    })
    .await
    .map_err(|_| "unavailable")?
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentacle_core::discover_local_sessions;
    use std::fs;

    #[test]
    fn workbuddy_task_link_only_prefills_a_directory_and_blank_block() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("项目 #1 &action=send+%");
        let url = task_url(&dir).unwrap();
        assert_eq!(url.scheme(), "workbuddy");
        assert_eq!(url.host_str(), Some("task"));
        assert!(url.fragment().is_none());
        let pairs: Vec<_> = url.query_pairs().collect();
        assert_eq!(pairs.len(), 3);
        assert_eq!(pairs[0], ("action".into(), "start".into()));
        assert_eq!(
            pairs[1],
            (
                "promptContentBlocks".into(),
                r#"[{"type":"text","text":""}]"#.into()
            )
        );
        assert_eq!(pairs[2], ("cwd".into(), dir.to_string_lossy()));
        assert!(task_url(Path::new("relative")).is_err());
        #[cfg(windows)]
        assert!(task_url(Path::new(r"\\host\share")).is_err());
    }

    #[test]
    fn workbuddy_requires_a_unique_new_indexed_task_with_the_same_first_turn() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path();
        let project = home.join("project");
        fs::create_dir(&project).unwrap();
        let dir = home.join(".workbuddy/projects/example");
        fs::create_dir_all(&dir).unwrap();
        let check = || {
            find_task(home, &project, 1000, 2000, " 项目\r\n检查 ", || {
                discover_local_sessions(home)
            })
            .map(|target| target.map(|t| t.session_id))
        };
        let path = home.join(".workbuddy/workbuddy.db");
        assert_eq!(check(), Err("unavailable"));
        assert!(!path.exists());
        let db = Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE sessions (id TEXT, cwd TEXT, created_at INTEGER, deleted_at INTEGER, transport TEXT)").unwrap();
        let index = |id: &str, cwd: &Path, at: i64| {
            db.execute(
                "INSERT INTO sessions VALUES (?1,?2,?3,NULL,'local')",
                rusqlite::params![id, cwd.to_string_lossy().replace('\\', "/"), at],
            )
            .unwrap();
        };
        let transcript = |first: &str| {
            let id = uuid::Uuid::new_v4().to_string();
            let message = |text: &str| {
                serde_json::json!({"type":"message","role":"user","sessionId":id,"cwd":project,"time":1300,
                "content":[{"type":"input_text","text":format!("<system-reminder>context</system-reminder><user_query>{text}</user_query>")}]})
            };
            fs::write(
                dir.join(format!("{id}.jsonl")),
                format!("{}\n{}\n", message(first), message("项目\n检查")),
            )
            .unwrap();
            id
        };
        let prompt = "项目\n检查";
        index(&transcript(prompt), &project, 999);
        index(&transcript(prompt), &dir, 1200);
        index(&transcript("different"), &project, 1200);
        let id = transcript(prompt);
        assert_eq!(check(), Ok(None));
        index(&id, &project, 1200);
        assert_eq!(check(), Ok(Some(id)));
        let second = transcript(prompt);
        index(&second, &project, 1300);
        assert_eq!(check(), Err("workbuddyManual"));
        fs::remove_file(dir.join(format!("{second}.jsonl"))).unwrap();
        assert_eq!(check(), Ok(None));
        assert!(matches!(
            find_task(home, home, 1, WAIT_MS + 2, prompt, Vec::new),
            Err("workbuddyExpired")
        ));
        assert!(matches!(
            find_task(home, home, 1, 100, "••••••", Vec::new),
            Err("workbuddyManual")
        ));
    }
}
