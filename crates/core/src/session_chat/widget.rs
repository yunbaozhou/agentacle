//! Project only the static drawing primitives used by WorkBuddy result cards.
//! No original markup, arbitrary attributes, URLs or tool payloads reach the UI.
use super::{mask, Message, Role};
use quick_xml::{
    events::{BytesStart, Event},
    Reader,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Widget {
    #[serde(rename = "viewBox")]
    view_box: [f32; 4],
    pub(super) shapes: Vec<Shape>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub(super) enum Shape {
    Rect {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        rx: f32,
        tone: String,
    },
    Text {
        x: f32,
        y: f32,
        line: usize,
        heading: bool,
        middle: bool,
        centered: bool,
        tone: String,
    },
}

pub(super) fn result(v: &Value) -> Option<Message> {
    if v["type"] != "function_call_result"
        || v["name"] != "show_widget"
        || v["status"] != "completed"
    {
        return None;
    }
    let (widget, content) = v["output"].as_array()?.iter().find_map(|block| {
        if block["type"] != "input_text" {
            return None;
        }
        let raw = block["text"].as_str()?.trim();
        if raw.len() > 128 * 1024 {
            return None;
        }
        let result: Value = serde_json::from_str(raw).ok()?;
        if result["type"] != "visualizer_show_widget_result" || result["success"] != true {
            return None;
        }
        parse(result["widget_code"].as_str()?)
    })?;
    Some(Message {
        role: Role::Assistant,
        content,
        images: vec![],
        at: crate::session_trace::timestamp(&v["timestamp"]),
        progress: false,
        widget: Some(widget),
        thinking: None,
        activities: vec![],
    })
}

fn attr(tag: &BytesStart, name: &str) -> Option<String> {
    let value = tag.try_get_attribute(name).ok()??;
    Some(
        value
            .decode_and_unescape_value(tag.decoder())
            .ok()?
            .into_owned(),
    )
}

fn number(s: &str) -> Option<f32> {
    s.parse::<f32>().ok().filter(|n| n.abs() <= 10000.)
}

fn parse(source: &str) -> Option<(Widget, String)> {
    if source.len() > 64 * 1024 {
        return None;
    }
    let mut reader = Reader::from_str(source.trim());
    reader.config_mut().expand_empty_elements = true;
    let Event::Start(root) = reader.read_event().ok()? else {
        return None;
    };
    if root.name().as_ref() != b"svg" {
        return None;
    }
    let bounds = attr(&root, "viewBox")?;
    let view_box: [f32; 4] = bounds
        .split_whitespace()
        .map(number)
        .collect::<Option<Vec<_>>>()?
        .try_into()
        .ok()?;
    if view_box[2] < 1. || view_box[3] < 1. || view_box[3] > 5. * view_box[2] {
        return None;
    }

    let mut shapes = Vec::new();
    let mut lines = Vec::new();
    let mut groups = vec![String::new()];
    loop {
        match reader.read_event().ok()? {
            Event::Start(tag) => {
                if shapes.len() >= 512 || groups.len() > 16 {
                    return None;
                }
                let class = attr(&tag, "class").unwrap_or_default();
                let mut tone = match class.as_str() {
                    "c-green" | "c-amber" | "c-coral" | "c-blue" | "c-teal" => class,
                    "box" => String::new(),
                    _ => groups.last()?.clone(),
                };
                let coordinate = |name| number(&attr(&tag, name)?);
                match tag.name().as_ref() {
                    b"g" => groups.push(tone),
                    b"rect" => {
                        shapes.push(Shape::Rect {
                            x: coordinate("x").unwrap_or(0.),
                            y: coordinate("y").unwrap_or(0.),
                            width: coordinate("width")?,
                            height: coordinate("height")?,
                            rx: coordinate("rx").unwrap_or(6.),
                            tone,
                        });
                        reader.read_to_end(tag.name()).ok()?;
                    }
                    b"text" => {
                        let raw = reader.read_text(tag.name()).ok()?;
                        if raw.contains('<') {
                            return None;
                        }
                        let label = quick_xml::escape::unescape(&raw).ok()?;
                        if attr(&tag, "fill").as_deref() == Some("var(--muted-foreground)") {
                            tone = "muted".into();
                        }
                        shapes.push(Shape::Text {
                            x: coordinate("x").unwrap_or(0.),
                            y: coordinate("y").unwrap_or(0.),
                            line: lines.len(),
                            heading: attr(&tag, "class").as_deref() == Some("th"),
                            middle: attr(&tag, "dominant-baseline").as_deref() == Some("central"),
                            centered: attr(&tag, "text-anchor").as_deref() == Some("middle"),
                            tone,
                        });
                        lines.push(label.split_whitespace().collect::<Vec<_>>().join(" "));
                    }
                    _ => {
                        reader.read_to_end(tag.name()).ok()?;
                    }
                }
            }
            Event::End(tag) if tag.name().as_ref() == b"g" => {
                groups.pop()?;
            }
            Event::End(tag) if tag.name().as_ref() == b"svg" => break,
            Event::Comment(_) | Event::Text(_) => {}
            _ => return None,
        }
    }
    // Mask across labels so a sensitive heading also protects the following value.
    let content = mask(&lines.join("\n"));
    if content.trim().is_empty() || content.len() > 64 * 1024 {
        return None;
    }
    Some((Widget { view_box, shapes }, content))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_completed_visualizer_cards_are_projected() {
        let card = |success: bool| {
            json!({
                "type":"visualizer_show_widget_result", "success":success,
                "widget_code":r#"<svg viewBox="0 0 100 50"><text>label</text></svg>"#
            })
            .to_string()
        };
        let mut record = json!({"type":"function_call_result", "name":"show_widget",
            "status":"completed", "output":[{"type":"input_text", "text":card(false)}]});
        assert!(result(&record).is_none());
        record["output"][0]["text"] = json!(card(true));
        assert!(result(&record).is_some());
        record["status"] = json!("failed");
        assert!(result(&record).is_none());
        record["status"] = json!("completed");
        record["name"] = json!("read_file");
        assert!(result(&record).is_none());
        for invalid in [
            r#"<svg viewBox="0 0 100 20"><text>partial</text>"#,
            r#"<svg viewBox="0 0 NaN 20"><text>invalid</text></svg>"#,
            r#"<svg viewBox="0 0 100 20"><foreignObject><text>hidden</text></foreignObject></svg>"#,
            r#"<svg viewBox="0 0 100 20"><text><script>hidden</script></text></svg>"#,
        ] {
            assert!(parse(invalid).is_none());
        }
    }
}
