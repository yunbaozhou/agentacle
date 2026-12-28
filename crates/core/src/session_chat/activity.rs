//! Project only fixed action keys and bounded, redacted changes from completed edits.
use super::mask;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Serialize, Deserialize)]
pub struct Activity {
    kind: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    labels: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    change: Option<Change>,
}

pub(super) fn thinking(v: &Value, agent: &str) -> bool {
    if agent == "codex" {
        return matches!(
            v["payload"]["type"].as_str(),
            Some("reasoning" | "agent_reasoning" | "agent_reasoning_raw_content")
        );
    }
    v["type"] == "reasoning"
        || v["message"]["content"].as_array().is_some_and(|blocks| {
            blocks.last().is_some_and(|b| {
                matches!(b["type"].as_str(), Some("thinking" | "redacted_thinking"))
            })
        })
}

/// Project successful native stream events through the same filters as history.
pub fn completed_changes(event: &Value) -> Vec<Activity> {
    let mut items = Vec::new();
    if event["type"] == "fileChange" && event["status"] == "completed" {
        for file in event["changes"].as_array().into_iter().flatten().take(16) {
            let (Some(path), Some(diff)) = (file["path"].as_str(), file["diff"].as_str()) else {
                continue;
            };
            let result = match file["kind"]["type"].as_str() {
                Some("update") => patch(path, diff),
                Some("add" | "delete") => {
                    let sign = if file["kind"]["type"] == "add" {
                        '+'
                    } else {
                        '-'
                    };
                    change(path, diff.lines().map(|line| format!("{sign}{line}")))
                }
                _ => None,
            };
            if let Some(c) = result {
                items.push(Activity {
                    kind: "change".into(),
                    labels: vec![],
                    change: Some(c),
                });
            }
        }
    } else if event["type"] == "user" {
        Recorder::default().observe(event, "claude", |a| items.push(a));
    }
    items
}

impl Activity {
    pub(super) fn size(&self) -> usize {
        96 + self.labels.iter().map(String::len).sum::<usize>()
            + self
                .change
                .as_ref()
                .map_or(0, |c| c.file.len() + c.diff.len())
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Change {
    file: String,
    added: usize,
    removed: usize,
    diff: String,
}

fn change(path: &str, lines: impl Iterator<Item = String>) -> Option<Change> {
    let name = path.rsplit(['/', '\\']).next()?;
    if name.is_empty()
        || name.len() > 240
        || name.chars().any(|c| {
            c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
    {
        return None;
    }
    let mut c = Change {
        file: mask(name),
        added: 0,
        removed: 0,
        diff: String::new(),
    };
    let lower = name.to_ascii_lowercase();
    let mut hide = lower.starts_with(".env")
        || lower.ends_with(".pem")
        || lower.ends_with(".key")
        || lower.contains("credential")
        || lower.contains("secret")
        || matches!(
            lower.as_str(),
            "auth.json" | ".npmrc" | ".netrc" | "id_rsa" | "id_ed25519"
        );
    for line in lines {
        let changed = match line.as_bytes().first() {
            Some(b'+') => {
                c.added += 1;
                true
            }
            Some(b'-') => {
                c.removed += 1;
                true
            }
            _ => false,
        };
        // Do not expose a partial patch or a fragment of a multi-line credential.
        if hide {
            continue;
        }
        let text = if changed { &line[1..] } else { &line };
        let lower = text.to_ascii_lowercase();
        hide = c.diff.len() + line.len() > 16 * 1024
            || mask(text) != text
            || [
                "token",
                "secret",
                "password",
                "authorization",
                "private_key",
                "api_key",
                "apikey",
                "api-key",
            ]
            .iter()
            .any(|s| lower.contains(s));
        if hide {
            c.diff.clear();
            continue;
        }
        if changed {
            c.diff.push_str(&line);
            c.diff.push('\n');
        }
    }
    (c.added + c.removed > 0).then_some(c)
}

fn patch(path: &str, diff: &str) -> Option<Change> {
    let mut lines = diff.lines().peekable();
    if diff.starts_with("--- ") && diff.lines().nth(1).is_some_and(|l| l.starts_with("+++ ")) {
        lines.next();
        lines.next();
    }
    change(path, lines.map(str::to_owned))
}

fn codex_changes(changes: &Value) -> Vec<Change> {
    let Some(files) = changes.as_object() else {
        return vec![];
    };
    files
        .iter()
        .take(64)
        .filter_map(|(path, item)| match item["type"].as_str()? {
            "update" => patch(path, item["unified_diff"].as_str()?),
            "add" | "delete" => {
                let sign = if item["type"] == "add" { '+' } else { '-' };
                change(
                    path,
                    item["content"]
                        .as_str()?
                        .lines()
                        .map(|line| format!("{sign}{line}")),
                )
            }
            _ => None,
        })
        .collect()
}

fn applied_patch(input: &str) -> Vec<Change> {
    let mut files = Vec::new();
    let mut lines = input.lines().peekable();
    while let Some(header) = lines.next() {
        let Some(path) = header
            .strip_prefix("*** Update File: ")
            .or_else(|| header.strip_prefix("*** Add File: "))
        else {
            continue;
        };
        let body = std::iter::from_fn(|| lines.next_if(|l| !l.starts_with("*** ")));
        if let Some(c) = change(path, body.map(str::to_owned)) {
            files.push(c);
        }
        if files.len() >= 64 {
            break;
        }
    }
    files
}

#[derive(Default)]
pub(super) struct Recorder {
    seen: HashSet<String>,
    applied: HashSet<String>,
    patches: HashMap<String, Vec<Change>>,
}

impl Recorder {
    fn tool(&mut self, call: &Value, id: &Value, emit: &mut impl FnMut(Activity)) {
        let Some(name) = call["name"].as_str() else {
            return;
        };
        let tool = name.rsplit('.').next().unwrap_or(name).to_ascii_lowercase();
        if matches!(
            tool.as_str(),
            "show_widget"
                | "wait"
                | "write_stdin"
                | "request_user_input"
                | "request_user_input_async"
        ) {
            return;
        }
        if let Some(key) = id.as_str().filter(|s| !s.is_empty() && s.len() <= 256) {
            if self.seen.len() < 4096 && !self.seen.insert(key.to_owned()) {
                return;
            }
            if tool == "apply_patch" && self.patches.len() < 8 {
                let args = call["arguments"]
                    .as_str()
                    .filter(|s| s.len() <= 128 * 1024)
                    .and_then(|raw| serde_json::from_str::<Value>(raw).ok());
                let input = call["input"]
                    .as_str()
                    .or_else(|| args.as_ref().unwrap_or(&call["arguments"])["input"].as_str());
                if let Some(input) = input.filter(|s| s.len() <= 128 * 1024) {
                    self.patches.insert(key.to_owned(), applied_patch(input));
                }
            }
        }
        let labels = crate::session_trace::actions::identify(name, call);
        let kind = match labels.first().copied() {
            Some("read") => "read",
            Some("search" | "list" | "web") => "search",
            Some("write" | "edit") => "edit",
            _ if matches!(
                tool.as_str(),
                "exec_command"
                    | "shell"
                    | "shell_command"
                    | "bash"
                    | "powershell"
                    | "run_shell"
                    | "execute_command"
                    | "run_command"
            ) =>
            {
                "command"
            }
            _ if tool == "exec"
                && (!labels.is_empty()
                    || call["input"]
                        .as_str()
                        .is_some_and(|s| s.contains("tools.exec_command("))) =>
            {
                "command"
            }
            _ => "tool",
        };
        emit(Activity {
            kind: kind.into(),
            labels: labels.into_iter().map(str::to_owned).collect(),
            change: None,
        });
    }

    pub(super) fn observe(&mut self, v: &Value, agent: &str, mut emit: impl FnMut(Activity)) {
        let ty = v["type"].as_str().unwrap_or_default();
        let mut changes = vec![];
        if agent == "codex" {
            let p = &v["payload"];
            let id = p["call_id"]
                .as_str()
                .filter(|id| !id.is_empty() && id.len() <= 256);
            match (ty, p["type"].as_str().unwrap_or_default()) {
                ("response_item", "function_call" | "custom_tool_call") => {
                    self.tool(p, &p["call_id"], &mut emit)
                }
                ("event_msg", "exec_command_end") => {
                    let call =
                        serde_json::json!({"name":"exec_command","input":{"command":p["command"]}});
                    self.tool(&call, &p["call_id"], &mut emit);
                }
                ("response_item", "web_search_call") => emit(Activity {
                    kind: "search".into(),
                    labels: vec!["web".into()],
                    change: None,
                }),
                ("event_msg", "patch_apply_end") => {
                    let pending = id.and_then(|id| self.patches.remove(id));
                    if p["success"] == true {
                        changes = codex_changes(&p["changes"]);
                        if changes.is_empty() {
                            changes = pending.unwrap_or_default();
                        }
                    }
                }
                ("response_item", "custom_tool_call_output" | "function_call_output") => {
                    if let Some(files) =
                        p["call_id"].as_str().and_then(|id| self.patches.remove(id))
                    {
                        let output = p["output"]
                            .as_str()
                            .and_then(|s| serde_json::from_str::<Value>(s).ok());
                        if output.as_ref().unwrap_or(&p["output"])["metadata"]["exit_code"] == 0 {
                            changes = files;
                        }
                    }
                }
                _ => (),
            }
            if !changes.is_empty() {
                if let Some(id) = id {
                    if self.applied.len() < 4096 && !self.applied.insert(id.to_owned()) {
                        return;
                    }
                }
            }
        } else {
            if ty == "function_call" {
                self.tool(v, &v["callId"], &mut emit);
            }
            let msg = if ty == "message" { v } else { &v["message"] };
            if ty == "assistant" || (ty == "message" && msg["role"] == "assistant") {
                for b in msg["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|b| b["type"] == "tool_use")
                {
                    self.tool(b, &b["id"], &mut emit);
                }
                for call in msg["tool_calls"].as_array().into_iter().flatten() {
                    self.tool(&call["function"], &call["id"], &mut emit);
                }
            }
            let result = if ty == "function_call_result" && v["status"] == "completed" {
                &v["providerData"]["toolResult"]
            } else if ty == "user"
                && msg["content"].as_array().is_some_and(|blocks| {
                    blocks
                        .iter()
                        .any(|b| b["type"] == "tool_result" && b["is_error"] != true)
                })
            {
                &v["toolUseResult"]
            } else {
                return;
            };
            if let Some(path) = result["filePath"].as_str() {
                if result["type"] == "create" {
                    if let Some(body) = result["content"].as_str() {
                        changes.extend(change(path, body.lines().map(|line| format!("+{line}"))));
                    }
                } else if let Some(hunks) = result["structuredPatch"].as_array() {
                    let lines = hunks
                        .iter()
                        .flat_map(|h| h["lines"].as_array().into_iter().flatten())
                        .filter_map(Value::as_str);
                    changes.extend(change(path, lines.map(str::to_owned)));
                } else if let Some(diff) = result["unified_diff"].as_str() {
                    changes.extend(patch(path, diff));
                }
            }
        }
        for c in changes {
            emit(Activity {
                kind: "change".into(),
                labels: vec![],
                change: Some(c),
            });
        }
    }
}
