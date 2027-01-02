use super::{SessionAction, WorkbenchSession};
use crate::monitor_widget::normalize_project_key;
use serde::Deserialize;
use std::path::Path;

mod host;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Session {
    #[serde(default)]
    pid: u32,
    #[serde(default)]
    proc_start: String,
    session_id: String,
    entrypoint: String,
    cwd: String,
}

impl Session {
    fn matches(&self, row: &WorkbenchSession) -> bool {
        self.session_id == row.session_id
            && (normalize_project_key(&self.cwd) == normalize_project_key(&row.project_id)
                || normalize_project_key(
                    &agentacle_core::find_project_root(Path::new(&self.cwd)).to_string_lossy(),
                ) == normalize_project_key(&row.project_id))
    }

    fn live(&self) -> bool {
        self.pid != 0
            && host::started(self.pid).is_some_and(|time| self.proc_start.parse() == Ok(time))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Ide {
    pid: u32,
    ide_name: String,
    workspace_folders: Vec<String>,
}

fn records<T: serde::de::DeserializeOwned>(dir: &Path, ext: &str) -> Vec<T> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension()? != ext || !entry.file_type().ok()?.is_file() {
                return None;
            }
            serde_json::from_slice(&std::fs::read(path).ok()?).ok()
        })
        .collect()
}

pub(super) fn bind(root: &Path, rows: &mut [WorkbenchSession]) {
    let sessions = records::<Session>(&root.join("sessions"), "json");
    for row in rows
        .iter_mut()
        .filter(|r| r.agent_id == "claude" && r.terminal.is_none())
    {
        if sessions
            .iter()
            .any(|s| s.entrypoint == "cli" && s.matches(row) && s.live())
        {
            row.action = SessionAction::Terminal;
        } else if sessions
            .iter()
            .any(|s| s.entrypoint == "claude-vscode" && s.matches(row) && s.live())
        {
            row.action = SessionAction::OpenThread;
        }
    }
}

pub(super) fn focus_cli(root: &Path, row: &WorkbenchSession) -> bool {
    let sessions = records::<Session>(&root.join("sessions"), "json");
    let mut live = sessions
        .iter()
        .filter(|s| s.entrypoint == "cli" && s.matches(row) && s.live());
    let (Some(session), None) = (live.next(), live.next()) else {
        return false;
    };
    let Ok(created) = session.proc_start.parse() else {
        return false;
    };
    match host::resolve(session.pid, created) {
        Some(host::Host::Terminal(pid)) => terminal_window(pid).is_some_and(activate),
        Some(host::Host::Editor) => focus(root, &session.cwd) || focus(root, &row.project_id),
        None => false,
    }
}

fn terminal_window(pid: u32) -> Option<isize> {
    let mut windows = Windows {
        pids: vec![pid],
        titles: Vec::new(),
    };
    unsafe { EnumWindows(collect_window, &mut windows as *mut Windows as isize) };
    match windows.titles.as_slice() {
        [(hwnd, _)] => Some(*hwnd),
        _ => None,
    }
}

pub(super) fn focus(root: &Path, project: &str) -> bool {
    let key = normalize_project_key(project);
    let pids: Vec<_> = records::<Ide>(&root.join("ide"), "lock")
        .into_iter()
        .filter(|ide| {
            ide.ide_name == "Visual Studio Code"
                && ide
                    .workspace_folders
                    .iter()
                    .any(|p| normalize_project_key(p) == key)
        })
        .map(|ide| ide.pid)
        .collect();
    if pids.is_empty() {
        return false;
    }
    // VS Code shares one main process across workspace windows.
    let mut candidates = Windows {
        pids,
        titles: Vec::new(),
    };
    unsafe { EnumWindows(collect_window, &mut candidates as *mut Windows as isize) };
    let Some(hwnd) = candidates.for_project(Path::new(project)) else {
        return false;
    };
    activate(hwnd)
}

fn activate(hwnd: isize) -> bool {
    unsafe {
        if IsIconic(hwnd) != 0 {
            ShowWindowAsync(hwnd, 9);
        }
        SetForegroundWindow(hwnd) != 0
    }
}

struct Windows {
    pids: Vec<u32>,
    titles: Vec<(isize, String)>,
}

impl Windows {
    fn for_project(&self, project: &Path) -> Option<isize> {
        let name = project.file_name()?.to_str()?;
        let mut matches = self.titles.iter().filter(|(_, title)| {
            title
                .strip_suffix(" - Visual Studio Code")
                .and_then(|prefix| prefix.rsplit(" - ").next())
                .is_some_and(|folder| folder.eq_ignore_ascii_case(name))
        });
        let (hwnd, _) = matches.next()?;
        matches.next().is_none().then_some(*hwnd)
    }
}

extern "system" fn collect_window(hwnd: isize, data: isize) -> i32 {
    // EnumWindows invokes this synchronously while candidates is borrowed.
    unsafe {
        let windows = &mut *(data as *mut Windows);
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if windows.pids.contains(&pid) && IsWindowVisible(hwnd) != 0 {
            let mut buf = [0u16; 1024];
            let len = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
            if len > 0 {
                let title = String::from_utf16_lossy(&buf[..len as usize]);
                if GetWindow(hwnd, 4) == 0 {
                    windows.titles.push((hwnd, title));
                }
            }
        }
    }
    1
}

#[link(name = "user32")]
extern "system" {
    fn GetWindow(hwnd: isize, command: u32) -> isize;
    fn EnumWindows(callback: extern "system" fn(isize, isize) -> i32, data: isize) -> i32;
    fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
    fn GetWindowTextW(hwnd: isize, buf: *mut u16, len: i32) -> i32;
    fn IsWindowVisible(hwnd: isize) -> i32;
    fn IsIconic(hwnd: isize) -> i32;
    fn ShowWindowAsync(hwnd: isize, command: i32) -> i32;
    fn SetForegroundWindow(hwnd: isize) -> i32;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_sessions_return_to_their_host_and_stale_sessions_can_resume() {
        let temp = tempfile::tempdir().unwrap();
        let sessions = temp.path().join("sessions");
        std::fs::create_dir(&sessions).unwrap();
        let pid = std::process::id();
        let started = host::started(pid).unwrap();
        for (id, entry, time) in [
            ("ide", "claude-vscode", started),
            ("cli", "cli", started),
            ("old", "cli", started - 1),
        ] {
            let record = serde_json::json!({"sessionId":id, "cwd":"C:/Repo", "entrypoint":entry, "pid":pid, "procStart":time.to_string()});
            std::fs::write(sessions.join(format!("{id}.json")), record.to_string()).unwrap();
        }
        let row = |id: &str, path: &str| WorkbenchSession {
            agent_id: "claude".into(),
            session_id: id.into(),
            project_id: path.into(),
            trace_project_id: crate::workbench::project_key(std::path::Path::new(path)),
            title: None,
            health: "green",
            phase: "completed",
            last_activity_at: String::new(),
            activity_age_seconds: 0,
            action: SessionAction::Resume,
            local: None,
            terminal: None,
        };
        let mut rows = [
            row("ide", "c:/repo/"),
            row("cli", "C:/Repo"),
            row("ide", "C:/Other"),
            row("old", "C:/Repo"),
        ];
        bind(temp.path(), &mut rows);
        assert_eq!(rows[0].action, SessionAction::OpenThread);
        assert_eq!(rows[1].action, SessionAction::Terminal);
        assert_eq!(rows[2].action, SessionAction::Resume);
        assert_eq!(rows[3].action, SessionAction::Resume);
    }

    #[test]
    fn ambiguous_or_unrelated_windows_are_not_focused() {
        let mut windows = Windows {
            pids: vec![1],
            titles: vec![
                (1, "AI - Other - Visual Studio Code".into()),
                (2, "file.md - AI - Visual Studio Code".into()),
            ],
        };
        let project = Path::new("C:/AI");
        assert_eq!(windows.for_project(project), Some(2));
        assert_eq!(windows.for_project(Path::new("C:/Unknown")), None);
        windows.titles.push((3, "AI - Visual Studio Code".into()));
        assert_eq!(windows.for_project(project), None);
    }
}
