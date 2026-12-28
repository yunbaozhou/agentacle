use super::{chat, Deserialize, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub(super) enum File {
    Text { name: String, data: String },
    Image { name: String, data: String },
}

pub(super) struct Image {
    mime: &'static str,
    bytes: Vec<u8>,
}

impl Image {
    pub(super) fn data_url(&self) -> String {
        format!("data:{};base64,{}", self.mime, STANDARD.encode(&self.bytes))
    }
}

const TEXT_LIMIT: usize = 1024 * 1024;

// Match the webview's Base64 payload size, including padding.
fn check_image_size(agent: &str, size: usize, previous: usize) -> Result<()> {
    let limit = if agent == "claude" { 10 } else { 20 };
    if size > limit * 1_000_000 {
        return Err("encodedImageLimit");
    }
    if previous + size > 50_000_000 {
        return Err("imagesLimit");
    }
    Ok(())
}

// No caller-supplied path is ever opened. Images are re-encoded by the webview.
pub(super) fn prepare(
    prompt: &mut String,
    files: Vec<File>,
    confirmed: bool,
    agent: &str,
) -> Result<Vec<Image>> {
    if !files.is_empty() && !confirmed {
        return Err("invalid");
    }
    if files.len() > 20 {
        return Err("fileCount");
    }
    let mut images = Vec::new();
    let mut encoded = 0;
    let mut text = 0;
    for file in files {
        let name = match &file {
            File::Text { name, .. } | File::Image { name, .. } => name,
        };
        if name.is_empty()
            || name.len() > 1024
            || name.contains(['/', '\\'])
            || name.chars().any(char::is_control)
        {
            return Err("invalid");
        }
        if !prompt.is_empty() {
            prompt.push_str("\n\n");
        }
        prompt.push_str(&format!("[Attachment: {}]", chat::mask(name)));
        match file {
            File::Text { data, .. } => {
                text += data.len();
                if text > TEXT_LIMIT {
                    return Err("textLimit");
                }
                if data.trim().is_empty() || data.contains('\0') {
                    return Err("invalid");
                }
                prompt.push('\n');
                prompt.push_str(&chat::mask(data.trim_end()));
            }
            File::Image { data, .. } => {
                check_image_size(agent, data.len(), encoded)?;
                encoded += data.len();
                let bytes = STANDARD.decode(data).map_err(|_| "invalid")?;
                let mime = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
                    "image/png"
                } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
                    "image/jpeg"
                } else {
                    return Err("invalid");
                };
                images.push(Image { mime, bytes });
            }
        }
    }
    Ok(images)
}

pub(super) fn blocks(text: Value, images: &[Image], anthropic: bool) -> Value {
    let mut parts = vec![json!({"type":"text","text":text})];
    for image in images {
        let data = STANDARD.encode(&image.bytes);
        parts.push(if anthropic {
            json!({"type":"image","source":{"type":"base64","media_type":image.mime,"data":data}})
        } else {
            json!({"type":"image_url","image_url":{"url":format!("data:{};base64,{data}",image.mime)}})
        });
    }
    Value::Array(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image() -> File {
        File::Image {
            name: "screen.png".into(),
            data: STANDARD.encode(b"\x89PNG\r\n\x1a\nsample"),
        }
    }

    #[test]
    fn refuses_unconfirmed_files_paths_and_excess_counts() {
        let mut prompt = String::new();
        assert!(prepare(&mut prompt, vec![image()], false, "codex").is_err());
        let files = (0..21).map(|_| image()).collect();
        assert_eq!(
            prepare(&mut prompt, files, true, "codex").err(),
            Some("fileCount")
        );
        assert!(prepare(
            &mut prompt,
            vec![File::Text {
                name: "../test".into(),
                data: "x".into()
            }],
            true,
            "codex"
        )
        .is_err());
        assert!(prepare(
            &mut prompt,
            vec![File::Image {
                name: "test.png".into(),
                data: "eA==".into()
            }],
            true,
            "codex"
        )
        .is_err());
    }

    #[test]
    fn accepts_twenty_attachments_and_counts_document_bytes_separately() {
        let mut prompt = "x".repeat(16000);
        let document = |size| File::Text {
            name: "notes.md".into(),
            data: "a ".repeat(size / 2),
        };
        let mut files = vec![document(TEXT_LIMIT)];
        files.extend((0..19).map(|_| image()));
        let images = prepare(&mut prompt, files, true, "codex").unwrap();
        assert_eq!(images.len(), 19);
        assert!(prompt.len() > TEXT_LIMIT);
        let files = vec![document(TEXT_LIMIT / 2), document(TEXT_LIMIT / 2 + 2)];
        assert_eq!(
            prepare(&mut String::new(), files, true, "claude").err(),
            Some("textLimit")
        );
    }

    #[test]
    fn applies_encoded_image_limits_per_agent_and_batch() {
        assert!(check_image_size("claude", 10_000_000, 40_000_000).is_ok());
        assert_eq!(
            check_image_size("claude", 10_000_004, 0),
            Err("encodedImageLimit")
        );
        assert!(check_image_size("codex", 20_000_000, 30_000_000).is_ok());
        assert_eq!(
            check_image_size("codex", 20_000_000, 30_000_004),
            Err("imagesLimit")
        );
    }

    #[test]
    fn redacts_documents_and_limits_image_data_to_current_request() {
        let mut prompt = String::from("read");
        let images = prepare(
            &mut prompt,
            vec![
                File::Text {
                    name: "note.md".into(),
                    data: "hello\npassword=example".into(),
                },
                image(),
            ],
            true,
            "codex",
        )
        .unwrap();
        assert!(
            prompt.contains("hello") && !prompt.contains("example") && !prompt.contains("sample")
        );
        assert_eq!(
            blocks(json!("hello"), &images, true)[1]["source"]["media_type"],
            "image/png"
        );
        assert!(
            blocks(json!("hello"), &images, false)[1]["image_url"]["url"]
                .as_str()
                .unwrap()
                .starts_with("data:image/png;base64,")
        );
        let url = images[0].data_url();
        assert_eq!(
            blocks(json!("hello"), &images, false)[1]["image_url"]["url"],
            url
        );
        assert!(!prompt.contains(&url));
        assert_eq!(
            blocks(json!(&prompt), &[], true).as_array().unwrap().len(),
            1
        );
    }
}
