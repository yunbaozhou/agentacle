use super::{projects, resolve, Result, Target, WINDOW_LABEL};
use std::{io::Read, path::Path};
use tauri_plugin_shell::ShellExt;

const LIMIT: u64 = 1024 * 1024;

pub(super) fn project_file(cwd: &Path, name: &str) -> Option<std::path::PathBuf> {
    let name = name.replace('\\', "/");
    let name = if cfg!(windows) && name.as_bytes().get(2) == Some(&b':') {
        name.strip_prefix('/').unwrap_or(&name)
    } else {
        &name
    };
    if name.starts_with("//") || name.is_empty() || !cwd.is_absolute() {
        return None;
    }
    let root = agentacle_core::find_project_root(cwd);
    // Resolve links before checking containment. Never launch a file association.
    let file = cwd
        .join(name)
        .canonicalize()
        .or_else(|_| root.join(name).canonicalize())
        .ok()?;
    if !file.starts_with(root.canonicalize().ok()?) || !file.is_file() {
        return None;
    }
    Some(file)
}

fn preview(cwd: &Path, name: &str) -> Option<String> {
    let file = project_file(cwd, name)?;
    let mut text = String::new();
    std::fs::File::open(file)
        .ok()?
        .take(LIMIT + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() <= LIMIT as usize && !text.contains('\0')).then_some(text)
}

#[tauri::command]
pub async fn chat_reference(
    window: tauri::WebviewWindow,
    target: Target,
    href: String,
    external: bool,
) -> Result<Option<String>> {
    if window.label() != WINDOW_LABEL {
        return Err("unavailable");
    }
    if external {
        let url = tauri::Url::parse(&href).map_err(|_| "unavailable")?;
        if !matches!(url.scheme(), "http" | "https") || !url.has_host() {
            return Err("unavailable");
        }
        #[allow(deprecated)]
        window
            .shell()
            .open(url.to_string(), None)
            .map_err(|_| "unavailable")?;
        return Ok(None);
    }
    tauri::async_runtime::spawn_blocking(move || {
        let root = if projects::is_draft(&target) {
            projects::directory(&target)?
        } else {
            resolve(&target)?.1.cwd
        };
        preview(&root, &href).map(Some).ok_or("unavailable")
    })
    .await
    .map_err(|_| "unavailable")?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_only_project_text() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(root.join(".git")).unwrap();
        std::fs::create_dir(root.join("src")).unwrap();
        let file = root.join("测试 notes.md");
        std::fs::write(&file, "hello").unwrap();
        assert_eq!(preview(&root, "测试 notes.md").as_deref(), Some("hello"));
        assert_eq!(
            preview(&root.join("src"), "测试 notes.md").as_deref(),
            Some("hello")
        );
        assert_eq!(
            preview(&root, file.to_str().unwrap()).as_deref(),
            Some("hello")
        );
        std::fs::write(temp.path().join("outside"), "private").unwrap();
        assert!(preview(&root, "../outside").is_none());
        assert!(preview(&root, "//server/share").is_none());
        std::fs::write(&file, b"a\0b").unwrap();
        assert!(preview(&root, "测试 notes.md").is_none());
        std::fs::write(&file, vec![b'a'; LIMIT as usize + 1]).unwrap();
        assert!(preview(&root, "测试 notes.md").is_none());
    }
}
