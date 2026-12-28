//! Only acknowledged, non-secret Codex desktop questions can be answered.
use super::mask;
use serde::Serialize;
use serde_json::Value;
use std::hash::{DefaultHasher, Hash, Hasher};

#[derive(Clone, Serialize)]
pub struct CodexQuestion {
    pub id: String,
    pub title: String,
    pub options: Vec<String>,
}

struct Item {
    call: String,
    index: usize,
    accepted: bool,
    question: Option<CodexQuestion>,
}

#[derive(Default)]
pub(crate) struct Pending {
    turn: String,
    items: Vec<Item>,
}

fn safe_text(s: &str) -> bool {
    !s.trim().is_empty()
        && s.len() <= 8192
        && mask(s) == s
        && !s.chars().any(|c| {
            (c.is_control() && !matches!(c, '\n' | '\t'))
                || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

fn project(row: &Value, turn: &str, call: &str, index: usize) -> Option<CodexQuestion> {
    let title = row["title"].as_str()?;
    if !safe_text(title)
        || ["isSecret", "is_secret", "secret"]
            .iter()
            .any(|k| row.get(k).is_some_and(|v| v != false))
    {
        return None;
    }
    let mut options = Vec::new();
    if !row["options"].is_null() {
        for value in row["options"].as_array()? {
            let label = value.as_str()?;
            if options.len() == 16 || !safe_text(label) || options.iter().any(|s| s == label) {
                return None;
            }
            options.push(label.to_owned());
        }
    }
    // Stable across history refreshes. The host always re-reads the original
    // question before dispatch, never trusting text supplied by the webview.
    let mut key = DefaultHasher::new();
    (turn, call, index, title, &options).hash(&mut key);
    Some(CodexQuestion {
        id: format!("{:016x}", key.finish()),
        title: title.to_owned(),
        options,
    })
}

impl Pending {
    pub(crate) fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub(super) fn ready(&self) -> Vec<CodexQuestion> {
        // Codex submits the whole batch at the last step. Never show a
        // subset that could silently skip a restricted or unacknowledged item.
        if self.items.len() > 12
            || self
                .items
                .iter()
                .any(|i| !i.accepted || i.question.is_none())
        {
            return Vec::new();
        }
        self.items
            .iter()
            .filter_map(|i| i.question.clone())
            .collect()
    }

    pub(crate) fn observe(&mut self, v: &Value) {
        let p = &v["payload"];
        match (v["type"].as_str(), p["type"].as_str()) {
            (
                Some("event_msg"),
                Some("task_started" | "task_complete" | "turn_aborted" | "error"),
            ) => {
                self.items.clear();
                self.turn = p["turn_id"].as_str().unwrap_or_default().to_owned();
            }
            (Some("response_item"), Some("function_call"))
                if p["name"] == "request_user_input_async" =>
            {
                let Some(call) = p["call_id"]
                    .as_str()
                    .filter(|id| !id.is_empty() && id.len() <= 256)
                else {
                    return;
                };
                if self.items.iter().any(|i| i.call == call) || self.items.len() >= 48 {
                    return;
                }
                let args = &p["arguments"];
                let parsed = args
                    .as_str()
                    .filter(|s| s.len() <= 65536)
                    .and_then(|s| serde_json::from_str::<Value>(s).ok());
                let rows = parsed.as_ref().unwrap_or(args)["questions"]
                    .as_array()
                    .filter(|rows| (1..=12).contains(&rows.len()));
                // Unknown formats still contribute to the waiting indicator.
                for index in 0..rows.map_or(1, Vec::len) {
                    self.items.push(Item {
                        call: call.to_owned(),
                        index,
                        accepted: false,
                        question: rows.and_then(|r| project(&r[index], &self.turn, call, index)),
                    });
                }
            }
            (Some("response_item"), Some("function_call_output")) if !self.is_empty() => {
                let Some(call) = p["call_id"]
                    .as_str()
                    .filter(|id| self.items.iter().any(|i| i.call == *id))
                else {
                    return;
                };
                let accepted = p["output"]
                    .as_str()
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
                    .is_some_and(|result| result["accepted"] == true);
                self.items.retain_mut(|i| {
                    if i.call != call {
                        return true;
                    }
                    i.accepted = accepted;
                    accepted
                });
            }
            (Some("response_item"), Some("message")) if p["role"] == "user" && !self.is_empty() => {
                for block in p["content"].as_array().into_iter().flatten() {
                    if let Some(replies) = block["text"].as_str().and_then(replies) {
                        for reply in replies {
                            let Some(key) = reply["questionItemId"].as_str() else {
                                continue;
                            };
                            if let Ok((kind, id, index)) =
                                serde_json::from_str::<(String, String, usize)>(key)
                            {
                                if kind == "request_user_input_async" {
                                    self.items.retain(|i| i.call != id || i.index != index);
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

pub(super) fn replies(text: &str) -> Option<Vec<Value>> {
    let body = text
        .trim()
        .strip_prefix("<send_user_message_question_reply>")?
        .strip_suffix("</send_user_message_question_reply>")?;
    match serde_json::from_str(body).ok()? {
        Value::Array(list) => Some(list),
        row @ Value::Object(_) => Some(vec![row]),
        _ => None,
    }
}
