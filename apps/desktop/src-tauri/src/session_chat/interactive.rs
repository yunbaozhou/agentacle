//! One stdio connection per interactive turn. Server request IDs never leave this process.
mod claude;
use super::{attachments::Image, chat, progress, Channel, Output, Progress, Result};
pub(super) use claude::StreamAgent;
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::Path,
    sync::{LazyLock, Mutex},
};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::{mpsc, oneshot},
};
use uuid::Uuid;

const EXPIRED: &str = "expiredDecision";
const INVALID: &str = "invalidDecision";

#[derive(Clone, Serialize)]
pub(super) struct Card {
    id: Uuid,
    kind: &'static str,
    detail: String,
    reason: String,
    choices: Vec<&'static str>,
    questions: Vec<Question>,
}

#[derive(Clone, Serialize)]
struct Question {
    #[serde(skip)]
    id: String,
    title: String,
    options: Vec<(String, String)>,
    other: bool,
}

pub(super) fn visible(text: &str) -> bool {
    text.len() <= 32768
        && chat::mask(text) == text
        && !text.chars().any(|c| {
            (c.is_control() && !matches!(c, '\n' | '\t'))
                || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

fn questions(params: &Value) -> Option<Vec<Question>> {
    let rows = params["questions"].as_array()?;
    if !(1..=12).contains(&rows.len()) {
        return None;
    }
    let mut result = Vec::new();
    for row in rows {
        let id = row["id"].as_str()?;
        let title = row["question"].as_str()?;
        // Codex defaults an omitted isSecret to false. Reject malformed flags.
        if row.get("isSecret").is_some_and(|flag| flag != false)
            || !visible(title)
            || title.trim().is_empty()
            || result.iter().any(|q: &Question| q.id == id)
        {
            return None;
        }
        let mut options = Vec::new();
        if !row["options"].is_null() {
            let items = row["options"].as_array()?;
            if items.len() > 16 {
                return None;
            }
            for option in items {
                let label = option["label"].as_str()?;
                let desc = option["description"].as_str().unwrap_or_default();
                if !visible(label)
                    || !visible(desc)
                    || label.trim().is_empty()
                    || options
                        .iter()
                        .any(|(name, _): &(String, String)| name == label)
                {
                    return None;
                }
                options.push((label.to_owned(), desc.to_owned()));
            }
        }
        result.push(Question {
            id: id.to_owned(),
            title: title.to_owned(),
            other: options.is_empty() || row["isOther"] == true,
            options,
        });
    }
    Some(result)
}

impl Card {
    fn parse(method: &str, p: &Value, files: Option<String>) -> Option<Self> {
        let mut card = Self {
            id: Uuid::new_v4(),
            kind: "command",
            detail: String::new(),
            reason: String::new(),
            choices: vec![],
            questions: vec![],
        };
        if method == "item/tool/requestUserInput" {
            card.kind = "question";
            if let Some(items) = questions(p) {
                card.questions = items;
                card.choices.push("answer");
            }
            card.choices.push("skip");
            return Some(card);
        }
        let reason = p["reason"].as_str().unwrap_or_default();
        if visible(reason) {
            card.reason = reason.to_owned();
        }
        let detail = match method {
            "item/commandExecution/requestApproval" => {
                let command = p["command"].as_str().unwrap_or_default();
                let cwd = p["cwd"].as_str().unwrap_or_default();
                let simple = (p["kind"].is_null() || p["kind"] == "command")
                    && p["additionalPermissions"].is_null()
                    && p["networkApprovalContext"].is_null()
                    && !command.trim().is_empty()
                    && !cwd.trim().is_empty();
                simple.then(|| format!("{cwd}\n{command}"))
            }
            "item/fileChange/requestApproval" => {
                card.kind = "files";
                files.filter(|_| p["grantRoot"].is_null())
            }
            _ => return None,
        };
        if let Some(text) = detail.filter(|s| visible(s) && visible(reason)) {
            card.detail = text;
            card.choices.push("accept");
        }
        card.choices.extend(["decline", "cancel"]);
        if let Some(allowed) = p["availableDecisions"].as_array() {
            card.choices
                .retain(|choice| allowed.iter().any(|a| a == *choice));
        }
        Some(card)
    }

    fn response(&self, choice: &str, answers: &[String]) -> Result<Value> {
        if !self.choices.contains(&choice) {
            return Err(INVALID);
        }
        match choice {
            "answer" => {
                if answers.len() != self.questions.len() {
                    return Err(INVALID);
                }
                let mut result = json!({});
                for (q, answer) in self.questions.iter().zip(answers) {
                    if answer.trim().is_empty()
                        || !visible(answer)
                        || !(q.other || q.options.iter().any(|(label, _)| label == answer))
                    {
                        return Err(INVALID);
                    }
                    result[&q.id] = json!({"answers":[answer]});
                }
                Ok(json!({"answers":result}))
            }
            "skip" => Ok(json!({"answers":{}})),
            _ => Ok(json!({"decision":choice})),
        }
    }
}

struct Decision {
    id: Uuid,
    choice: String,
    answers: Vec<String>,
    result: oneshot::Sender<Result<()>>,
}
static ROUTES: LazyLock<Mutex<HashMap<Uuid, mpsc::Sender<Decision>>>> =
    LazyLock::new(Default::default);

struct Route(Uuid);
impl Drop for Route {
    fn drop(&mut self) {
        if let Ok(mut routes) = ROUTES.lock() {
            routes.remove(&self.0);
        }
    }
}

pub(super) async fn decide(
    run: Uuid,
    id: Uuid,
    choice: String,
    answers: Vec<String>,
) -> Result<()> {
    let sender = ROUTES
        .lock()
        .map_err(|_| EXPIRED)?
        .get(&run)
        .cloned()
        .ok_or(EXPIRED)?;
    let (result, ack) = oneshot::channel();
    sender
        .try_send(Decision {
            id,
            choice,
            answers,
            result,
        })
        .map_err(|_| EXPIRED)?;
    ack.await.map_err(|_| EXPIRED)?
}

async fn write(out: &mut (impl AsyncWrite + Unpin), message: Value) -> Result<()> {
    let mut bytes = serde_json::to_vec(&message).map_err(|_| "failed")?;
    bytes.push(b'\n');
    out.write_all(&bytes).await.map_err(|_| "failed")?;
    out.flush().await.map_err(|_| "failed")
}

pub(super) async fn read(
    input: &mut (impl AsyncBufRead + Unpin),
    line: &mut Vec<u8>,
) -> Result<Value> {
    // read_until is cancellation-safe. Retain a partial line if the UI answers first.
    const LIMIT: usize = 8 * 1024 * 1024;
    if input
        .take((LIMIT - line.len()) as u64)
        .read_until(b'\n', line)
        .await
        .map_err(|_| "failed")?
        == 0
    {
        return Err("incomplete");
    }
    if line.len() >= LIMIT {
        return Err("limit");
    }
    let parsed = serde_json::from_slice(line).map_err(|_| "failed");
    line.clear();
    parsed
}

async fn rpc(
    input: &mut (impl AsyncBufRead + Unpin),
    out: &mut (impl AsyncWrite + Unpin),
    id: u32,
    method: &str,
    params: Value,
) -> Result<Value> {
    write(out, json!({"id":id,"method":method,"params":params})).await?;
    let mut line = vec![];
    loop {
        let msg = read(input, &mut line).await?;
        if msg["id"].is_null() {
            continue;
        }
        if !msg["method"].is_null() || msg["id"] != id {
            return Err("mismatch");
        }
        if let Some(e) = msg["error"]["message"].as_str() {
            return Err(super::cli_error(e).unwrap_or("cli"));
        }
        return Ok(msg["result"].clone());
    }
}

struct Pending {
    rpc_id: Value,
    card: Card,
    stream_input: Option<(StreamAgent, Value)>,
}

fn connect(run: Uuid) -> Result<(Route, mpsc::Receiver<Decision>)> {
    let (sender, replies) = mpsc::channel(16);
    ROUTES.lock().map_err(|_| "busy")?.insert(run, sender);
    Ok((Route(run), replies))
}

async fn next(
    input: &mut (impl AsyncBufRead + Unpin),
    out: &mut (impl AsyncWrite + Unpin),
    line: &mut Vec<u8>,
    replies: &mut mpsc::Receiver<Decision>,
    pending: &mut Vec<Pending>,
    events: &Channel<Progress>,
    output: &Output,
) -> Result<Value> {
    loop {
        let decision = tokio::select! {
            // Consume queued cancellations before accepting a click.
            biased;
            next = read(input, line) => return next,
            Some(decision) = replies.recv() => decision,
        };
        let Some(index) = pending.iter().position(|p| p.card.id == decision.id) else {
            let _ = decision.result.send(Err(EXPIRED));
            continue;
        };
        let entry = &pending[index];
        let Ok(result) = entry.card.response(&decision.choice, &decision.answers) else {
            let _ = decision.result.send(Err(INVALID));
            continue;
        };
        let response = if let Some((agent, original)) = &entry.stream_input {
            agent.response(&entry.rpc_id, original, &decision.choice, result)
        } else {
            json!({"id":entry.rpc_id,"result":result})
        };
        write(out, response).await?;
        pending.remove(index);
        let _ = decision.result.send(Ok(()));
        publish(events, pending, output)?;
    }
}

fn publish(events: &Channel<Progress>, pending: &[Pending], output: &Output) -> Result<()> {
    events
        .send(Progress {
            session_id: None,
            changes: vec![],
            activity: None,
            cards: Some(pending.iter().map(|p| p.card.clone()).collect()),
            prompt: None,
            answer: chat::mask(&output.answer),
            tool: output.tool,
        })
        .map_err(|_| "stopped")
}

fn changes(item: &Value) -> Option<String> {
    let changes = item["changes"].as_array()?;
    let mut result = String::new();
    for change in changes {
        let kind = change["kind"]["type"].as_str()?;
        let path = change["path"].as_str()?;
        let to = change["kind"]["move_path"].as_str().unwrap_or_default();
        let diff = change["diff"].as_str()?;
        if diff.is_empty() || !matches!(kind, "add" | "update" | "delete") {
            return None;
        }
        result.push_str(&format!("{kind} {path} {to}\n{diff}\n"));
        if result.len() > 32768 {
            return None;
        }
    }
    (!result.is_empty()).then_some(result)
}

// Codex persists the provider ID and rejects changes on resume. Only the
// endpoint and env-key reference should come from agt's process-local flags.
fn gateway_route(config: &Value, previous: Option<&str>) -> Result<(String, Value)> {
    use crate::codex_plugin_compat::SESSION_PROVIDER;
    let layers = config["layers"].as_array().ok_or("codexProvider")?;
    let enabled = layers.iter().filter(|l| l["disabledReason"].is_null());
    let flags = enabled
        .clone()
        .find(|l| l["name"]["type"] == "sessionFlags")
        .ok_or("runtimeUnavailable")?;
    let gateway = &flags["config"]["model_providers"][SESSION_PROVIDER];
    let url = gateway["base_url"].as_str().ok_or("runtimeUnavailable")?;
    if flags["config"]["model_provider"] != SESSION_PROVIDER
        || !url
            .strip_prefix("http://127.0.0.1:")
            .and_then(|s| s.strip_suffix("/v1"))
            .and_then(|s| s.parse::<u16>().ok())
            .is_some_and(|port| port != 0)
        || gateway["env_key"] != "OPENAI_API_KEY"
        || gateway["requires_openai_auth"] != false
        || gateway["wire_api"] != "responses"
    {
        return Err("runtimeUnavailable");
    }
    let persistent = enabled
        .clone()
        .filter(|l| matches!(l["name"]["type"].as_str(), Some("user" | "system")));
    let id = previous
        .or_else(|| {
            persistent
                .clone()
                .find_map(|l| l["config"]["model_provider"].as_str())
        })
        .filter(|id| !id.trim().is_empty())
        .ok_or("codexProvider")?;
    if !persistent
        .clone()
        .any(|l| l["config"]["model_providers"][id].is_object())
    {
        return Err("codexProvider");
    }
    // Codex merges overrides with the original provider. Never inherit
    // custom credentials, headers or alternate transports into a local route.
    for layer in enabled {
        let section = &layer["config"]["model_providers"][id];
        if let Some(fields) = section.as_object() {
            if fields.keys().any(|key| {
                !matches!(
                    key.as_str(),
                    "name"
                        | "base_url"
                        | "wire_api"
                        | "env_key"
                        | "env_key_instructions"
                        | "requires_openai_auth"
                        | "request_max_retries"
                        | "stream_max_retries"
                        | "stream_idle_timeout_ms"
                        | "supports_websockets"
                )
            }) || section["supports_websockets"] == true
            {
                return Err("codexProvider");
            }
        }
    }
    let route = json!({"model_providers":{(id):{
        "name":"Agentacle Gateway","base_url":url,"wire_api":"responses",
        "requires_openai_auth":false,"env_key":"OPENAI_API_KEY"
    }}});
    Ok((id.to_owned(), route))
}

pub(super) async fn run(
    out: &mut (impl AsyncWrite + Unpin),
    mut input: impl AsyncBufRead + Unpin,
    events: &Channel<Progress>,
    run: Uuid,
    cwd: &Path,
    resume: Option<&str>,
    gateway: bool,
    model: Option<&str>,
    prompt: &str,
    images: &[Image],
    bind: impl FnOnce(&str) -> Result<()>,
) -> Result<Output> {
    rpc(
        &mut input,
        out,
        1,
        "initialize",
        json!({
            "clientInfo":{"name":"agentacle","version":env!("CARGO_PKG_VERSION")},
            "capabilities":{"experimentalApi":true}
        }),
    )
    .await?;
    write(out, json!({"method":"initialized","params":{}})).await?;
    let (method, mut params) = match resume {
        Some(id) => (
            "thread/resume",
            json!({"threadId":id,"cwd":cwd,"excludeTurns":true}),
        ),
        None => ("thread/start", json!({"cwd":cwd})),
    };
    if let Some(model) = model {
        params["model"] = json!(model);
    }
    let expected = if gateway {
        let config = rpc(
            &mut input,
            out,
            4,
            "config/read",
            json!({"cwd":cwd,"includeLayers":true}),
        )
        .await?;
        let previous = if let Some(id) = resume {
            let read = rpc(
                &mut input,
                out,
                5,
                "thread/read",
                json!({"threadId":id,"includeTurns":false}),
            )
            .await?;
            if read["thread"]["id"] != id {
                return Err("mismatch");
            }
            Some(
                read["thread"]["modelProvider"]
                    .as_str()
                    .ok_or("codexProvider")?
                    .to_owned(),
            )
        } else {
            None
        };
        let (id, route) = gateway_route(&config, previous.as_deref())?;
        params["modelProvider"] = json!(id);
        params["config"] = route;
        Some(id)
    } else {
        None
    };
    let opened = rpc(&mut input, out, 2, method, params).await?;
    if expected
        .is_some_and(|id| opened["modelProvider"] != id || opened["thread"]["modelProvider"] != id)
    {
        return Err("codexProvider");
    }
    let thread = opened["thread"]["id"].as_str().ok_or("mismatch")?;
    if Uuid::parse_str(thread).is_err() || resume.is_some_and(|id| id != thread) {
        return Err("mismatch");
    }
    let actual = opened["cwd"].as_str().ok_or("directory")?;
    if Path::new(actual).canonicalize().map_err(|_| "directory")?
        != cwd.canonicalize().map_err(|_| "directory")?
    {
        return Err("directory");
    }
    bind(thread)?;
    let mut content = vec![json!({"type":"text","text":prompt,"text_elements":[]})];
    content.extend(
        images
            .iter()
            .map(|image| json!({"type":"image","url":image.data_url()})),
    );
    let started = rpc(
        &mut input,
        out,
        3,
        "turn/start",
        json!({"threadId":thread,"input":content}),
    )
    .await?;
    let turn = started["turn"]["id"].as_str().ok_or("mismatch")?;
    let mut output = Output::default();
    output.id = Some(thread.to_owned());
    let (_route, mut replies) = connect(run)?;
    let mut pending = Vec::new();
    let mut files = HashMap::new();
    let mut line = vec![];
    loop {
        let msg = next(
            &mut input,
            out,
            &mut line,
            &mut replies,
            &mut pending,
            events,
            &output,
        )
        .await?;
        let method = msg["method"].as_str().unwrap_or_default();
        let p = &msg["params"];
        if !msg["id"].is_null() {
            if p["threadId"] != thread
                || p["turnId"] != turn
                || pending.iter().any(|r| r.rpc_id == msg["id"])
            {
                return Err("mismatch");
            }
            if pending.len() >= 16 {
                return Err("limit");
            }
            let detail = if method == "item/fileChange/requestApproval" {
                p["itemId"].as_str().and_then(|id| files.remove(id))
            } else {
                None
            };
            if let Some(card) = Card::parse(method, p, detail) {
                pending.push(Pending {
                    rpc_id: msg["id"].clone(),
                    card,
                    stream_input: None,
                });
                publish(events, &pending, &output)?;
            } else {
                write(
                    out,
                    json!({"id":msg["id"],"error":{"code":-32601,"message":"Unsupported request"}}),
                )
                .await?;
            }
            continue;
        }
        if p["threadId"] != thread {
            continue;
        }
        match method {
            "serverRequest/resolved" => {
                pending.retain(|r| r.rpc_id != p["requestId"]);
                publish(events, &pending, &output)?;
            }
            "turn/completed" if p["turn"]["id"] == turn => match p["turn"]["status"].as_str() {
                Some("completed") if !p["turn"]["error"].is_null() => {
                    return Err(p["turn"]["error"]["message"]
                        .as_str()
                        .and_then(super::cli_error)
                        .unwrap_or("cli"));
                }
                Some("completed") if !output.answer.trim().is_empty() => return Ok(output),
                Some("completed") => return Err("incomplete"),
                Some("interrupted") => return Err("stopped"),
                _ => {
                    return Err(p["turn"]["error"]["message"]
                        .as_str()
                        .and_then(super::cli_error)
                        .unwrap_or("cli"))
                }
            },
            "item/started" | "item/completed" if p["turnId"] == turn => {
                let item = &p["item"];
                let begin = method == "item/started";
                if item["type"] == "fileChange" {
                    if let Some(id) = item["id"].as_str() {
                        files.remove(id);
                        if begin && files.len() < 16 {
                            if let Some(detail) = changes(item) {
                                files.insert(id.to_owned(), detail);
                            }
                        }
                    }
                }
                if item["type"] == "agentMessage" && !begin {
                    output.observe(&json!({"type":"item.completed","item":{"type":"agent_message","text":item["text"]}}))?;
                }
                let activity = match item["type"].as_str() {
                    Some("commandExecution") => Some("command"),
                    Some("fileChange") => Some("editing"),
                    Some("mcpToolCall" | "dynamicToolCall") => Some("tool"),
                    Some("webSearch") => Some("searching"),
                    Some("reasoning") => Some("thinking"),
                    _ => None,
                };
                output.tool = begin && activity.is_some() && activity != Some("thinking");
                let edits = if begin {
                    vec![]
                } else {
                    chat::completed_changes(item)
                };
                progress(
                    events,
                    &output.answer,
                    output.tool,
                    activity.filter(|_| begin),
                    edits,
                    &mut None,
                )?;
            }
            _ => (),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const COMMAND: &str = "item/commandExecution/requestApproval";

    fn gateway_config() -> Value {
        json!({"layers":[
            {"name":{"type":"sessionFlags"},"config":{
                "model_provider":"agentacle_gateway","model_providers":{
                    "agentacle_gateway":{"name":"Agentacle Gateway","base_url":"http://127.0.0.1:12345/v1",
                        "wire_api":"responses","requires_openai_auth":false,"env_key":"OPENAI_API_KEY"}
                }
            }},
            {"name":{"type":"user"},"config":{
                "model_provider":"customProxy","model_providers":{
                    "customProxy":{"name":"Custom","base_url":"https://example.invalid/v1","requires_openai_auth":true},
                    "previous":{"name":"Previous","env_key":"OTHER_KEY"}
                }
            }}
        ]})
    }

    #[test]
    fn gateway_keeps_a_persistent_identity_and_only_overrides_the_thread_route() {
        let config = gateway_config();
        let (provider, route) = gateway_route(&config, None).unwrap();
        assert_eq!(provider, "customProxy");
        assert_eq!(
            route["model_providers"]["customProxy"],
            config["layers"][0]["config"]["model_providers"]["agentacle_gateway"]
        );
        let (provider, route) = gateway_route(&config, Some("previous")).unwrap();
        assert_eq!(provider, "previous");
        assert_eq!(
            route["model_providers"]["previous"]["env_key"],
            "OPENAI_API_KEY"
        );
        assert!(!route.to_string().contains("OTHER_KEY"));
    }

    #[test]
    fn gateway_does_not_invent_providers_or_inherit_private_headers() {
        let mut config = gateway_config();
        for id in ["agentacle_gateway", "missing", "openai", ""] {
            assert_eq!(gateway_route(&config, Some(id)), Err("codexProvider"));
        }
        config["layers"][1]["config"]["model_providers"]["customProxy"]["env_http_headers"] =
            json!({"X-Account":"PRIVATE_HEADER"});
        assert_eq!(gateway_route(&config, None), Err("codexProvider"));
        config["layers"][1]["disabledReason"] = json!("disabled");
        assert_eq!(
            gateway_route(&config, Some("previous")),
            Err("codexProvider")
        );
        config["layers"][0]["config"]["model_providers"]["agentacle_gateway"]["base_url"] =
            json!("https://example.invalid/v1");
        assert_eq!(gateway_route(&config, None), Err("runtimeUnavailable"));
    }

    #[tokio::test]
    async fn fresh_chat_checks_the_provider_before_sending_even_without_a_model_selection() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path();
        let events = Channel::new(|_| Ok(()));
        for gateway in [true, false] {
            let mut replies = vec![json!({"id":1,"result":{}})];
            if gateway {
                replies.push(json!({"id":4,"result":gateway_config()}));
            }
            replies.push(json!({"id":2,"result":{
                "cwd":cwd,"modelProvider":"agentacle_gateway",
                "thread":{"id":Uuid::new_v4(),"modelProvider":"agentacle_gateway"}
            }}));
            let mut input = Vec::new();
            for reply in replies {
                write(&mut input, reply).await.unwrap();
            }
            let mut output = Vec::new();
            let result = run(
                &mut output,
                &input[..],
                &events,
                Uuid::new_v4(),
                cwd,
                None,
                gateway,
                None,
                "unsent",
                &[],
                |_| Err("stopped"),
            )
            .await;
            let requests: Vec<Value> = serde_json::Deserializer::from_slice(&output)
                .into_iter()
                .collect::<std::result::Result<_, _>>()
                .unwrap();
            let last = requests.last().unwrap();
            assert_eq!(last["method"], "thread/start");
            if gateway {
                assert_eq!(result.err(), Some("codexProvider"));
                assert_eq!(last["params"]["modelProvider"], "customProxy");
                assert!(last["params"]["config"]["model_providers"]["customProxy"].is_object());
            } else {
                assert_eq!(result.err(), Some("stopped"));
                assert_eq!(last["params"], json!({"cwd":cwd}));
            }
        }
    }

    #[test]
    fn approvals_require_visible_details_and_allowed_choices() {
        let mut msg = json!({"command":"cargo test","cwd":"repo","availableDecisions":["accept","decline","acceptForSession"]});
        let card = Card::parse(COMMAND, &msg, None).unwrap();
        assert_eq!(
            card.response("accept", &[]).unwrap(),
            json!({"decision":"accept"})
        );
        assert!(card.response("acceptForSession", &[]).is_err());
        assert!(card.response("cancel", &[]).is_err());
        msg["command"] = json!("password=private-value");
        let card = Card::parse(COMMAND, &msg, None).unwrap();
        assert!(!serde_json::to_string(&card)
            .unwrap()
            .contains("private-value"));
        assert!(card.response("accept", &[]).is_err());
        let file = "item/fileChange/requestApproval";
        let diff =
            changes(&json!({"changes":[{"path":"demo","kind":{"type":"update"},"diff":"+ text"}]}));
        assert!(Card::parse(file, &json!({}), diff.clone())
            .unwrap()
            .response("accept", &[])
            .is_ok());
        for c in [
            Card::parse(file, &json!({}), None),
            Card::parse(file, &json!({"grantRoot":"root"}), diff),
        ] {
            assert!(c.unwrap().response("accept", &[]).is_err());
        }
    }

    #[test]
    fn answers_are_bound_to_their_question_and_secrets_are_excluded() {
        let method = "item/tool/requestUserInput";
        let mut p = json!({"questions":[{"id":"color","question":"Color?","isSecret":false,"options":[{"label":"Blue","description":"Sky"}]},{"id":"name","question":"Name?","isSecret":false}]});
        let c = Card::parse(method, &p, None).unwrap();
        assert!(c
            .response("answer", &["Red".into(), "Test".into()])
            .is_err());
        assert_eq!(
            c.response("answer", &["Blue".into(), "Test".into()])
                .unwrap(),
            json!({"answers":{"color":{"answers":["Blue"]},"name":{"answers":["Test"]}}})
        );
        p["questions"][0]
            .as_object_mut()
            .unwrap()
            .remove("isSecret");
        let optional = Card::parse(method, &p, None).unwrap();
        assert!(optional
            .response("answer", &["Blue".into(), "Test".into()])
            .is_ok());
        p["questions"][1]["isSecret"] = json!(true);
        let restricted = Card::parse(method, &p, None).unwrap();
        assert!(restricted.questions.is_empty());
        assert_eq!(restricted.choices, vec!["skip"]);
    }

    #[tokio::test]
    async fn protocol_routes_once_and_expires_resolved_requests() {
        let dir = tempfile::tempdir().unwrap();
        let run_id = Uuid::new_v4();
        let thread = Uuid::new_v4().to_string();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let events = Channel::new(move |body| {
            tx.send(body.deserialize::<Value>().unwrap()).unwrap();
            Ok(())
        });
        let (mut client, server) = tokio::io::duplex(16384);
        let (reader, mut writer) = tokio::io::split(server);
        let (outgoing, mut incoming) = tokio::io::split(&mut client);
        let mut from_client = tokio::io::BufReader::new(outgoing);
        let app = run(
            &mut writer,
            tokio::io::BufReader::new(reader),
            &events,
            run_id,
            dir.path(),
            Some(&thread),
            true,
            Some("selected-model"),
            "demo",
            &[],
            |_| Ok(()),
        );
        let peer = async {
            let mut line = vec![];
            for (method, result) in [
                ("initialize", json!({})),
                ("initialized", Value::Null),
                ("config/read", gateway_config()),
                (
                    "thread/read",
                    json!({"thread":{"id":thread,"modelProvider":"previous"}}),
                ),
                (
                    "thread/resume",
                    json!({"cwd":dir.path(),"modelProvider":"previous","thread":{"id":thread,"modelProvider":"previous"}}),
                ),
                ("turn/start", json!({"turn":{"id":"turn"}})),
            ] {
                let message = read(&mut from_client, &mut line).await.unwrap();
                assert_eq!(message["method"], method);
                if method == "thread/resume" {
                    assert_eq!(message["params"]["model"], "selected-model");
                    assert_eq!(message["params"]["modelProvider"], "previous");
                    assert_eq!(
                        message["params"]["config"]["model_providers"]["previous"]["base_url"],
                        "http://127.0.0.1:12345/v1"
                    );
                }
                if !result.is_null() {
                    write(&mut incoming, json!({"id":message["id"],"result":result}))
                        .await
                        .unwrap();
                }
            }
            let request = |id| json!({"id":id,"method":COMMAND,"params":{"threadId":thread,"turnId":"turn","cwd":"repo","command":"cargo test"}});
            write(&mut incoming, request(11)).await.unwrap();
            let card: Uuid =
                serde_json::from_value(rx.recv().await.unwrap()["cards"][0]["id"].clone()).unwrap();
            let respond = |run, id| decide(run, id, "decline".to_string(), vec![]);
            assert_eq!(respond(Uuid::new_v4(), card).await, Err(EXPIRED));
            respond(run_id, card).await.unwrap();
            assert_eq!(
                read(&mut from_client, &mut line).await.unwrap(),
                json!({"id":11,"result":{"decision":"decline"}})
            );
            assert_eq!(respond(run_id, card).await, Err(EXPIRED));
            assert_eq!(rx.recv().await.unwrap()["cards"], json!([]));
            write(&mut incoming, request(12)).await.unwrap();
            let second: Uuid =
                serde_json::from_value(rx.recv().await.unwrap()["cards"][0]["id"].clone()).unwrap();
            write(&mut incoming,json!({"method":"serverRequest/resolved","params":{"threadId":thread,"requestId":12}})).await.unwrap();
            assert_eq!(rx.recv().await.unwrap()["cards"], json!([]));
            assert_eq!(respond(run_id, second).await, Err(EXPIRED));
            write(&mut incoming,json!({"method":"item/completed","params":{"threadId":thread,"turnId":"turn","item":{"type":"agentMessage","text":"done"}}})).await.unwrap();
            write(&mut incoming,json!({"method":"turn/completed","params":{"threadId":thread,"turn":{"id":"turn","status":"completed"}}})).await.unwrap();
        };
        let (result, _) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::join!(app, peer)
        })
        .await
        .unwrap();
        assert_eq!(result.unwrap().answer, "done");
        assert!(!ROUTES.lock().unwrap().contains_key(&run_id));
    }
}
