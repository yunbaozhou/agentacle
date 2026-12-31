use super::{projects, resolve, Result, Target, WINDOW_LABEL};
use base64::{engine::general_purpose::STANDARD, write::EncoderStringWriter};
use std::{
    io::{self, BufRead},
    path::Path,
};
use tauri_plugin_shell::ShellExt;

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
    let ext = Path::new(name)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg"
    ) {
        return std::fs::read_to_string(file)
            .ok()
            .filter(|s| !s.contains('\0'));
    }
    let mut input = io::BufReader::new(std::fs::File::open(file).ok()?);
    let bytes = input.fill_buf().ok()?;
    let mime = match ext.as_str() {
        "png" if bytes.starts_with(b"\x89PNG\r\n\x1a\n") => "png",
        "jpg" | "jpeg" if bytes.starts_with(&[0xff, 0xd8, 0xff]) => "jpeg",
        "gif" if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") => "gif",
        "webp" if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") => "webp",
        "svg" => "svg+xml",
        _ => return None,
    };
    // Stream into the data URL without retaining a second full-size image buffer.
    let mut output =
        EncoderStringWriter::from_consumer(format!("data:image/{mime};base64,"), &STANDARD);
    io::copy(&mut input, &mut output).ok()?;
    Some(output.into_inner())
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
    fn preview_project_images() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let file = root.join("diagram.PNG");
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.resize(10 * 1024 * 1024 + 2, 0);
        png.extend_from_slice(b"end");
        std::fs::write(&file, png).unwrap();
        let data = preview(root, "diagram.PNG").unwrap();
        assert!(data.starts_with("data:image/png;base64,iVBORw0KGgo"));
        assert!(data.ends_with("ZW5k"));
        std::fs::write(file, "invalid").unwrap();
        assert!(preview(root, "diagram.PNG").is_none());
        std::fs::write(root.join("vector.svg"), "<svg/>").unwrap();
        assert_eq!(
            preview(root, "vector.svg").unwrap(),
            "data:image/svg+xml;base64,PHN2Zy8+"
        );
    }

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
        let html = format!("<p>{}</p>", "大".repeat(1024 * 1024));
        std::fs::write(root.join("large.html"), &html).unwrap();
        assert_eq!(preview(&root, "large.html").unwrap(), html);
    }
}
