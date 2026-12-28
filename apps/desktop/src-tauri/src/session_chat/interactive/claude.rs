use super::*;
use crate::session_chat::attachments;

fn card(request: &Value) -> Card {
    let input = &request["input"];
    let tool = request["tool_name"].as_str().unwrap_or_default();
    let mut card = Card {
        id: Uuid::new_v4(),
        kind: "tool",
        detail: String::new(),
        reason: String::new(),
        choices: vec!["decline", "cancel"],
        questions: vec![],
    };
    if !input.is_object() || !visible(tool) || tool.is_empty() {
        return card;
    }
    if tool == "AskUserQuestion" {
        card.kind = "question";
        card.choices = vec!["skip"];
        let mut data = input.clone();
        if let Some(rows) = data["questions"].as_array_mut() {
            for q in rows {
                if !q.is_object() || q["isSecret"] == true {
                    return card;
                }
                q["id"] = q["question"].clone();
                q["isOther"] = json!(true);
                q["isSecret"] = json!(false);
            }
            if let Some(questions) = questions(&data) {
                card.questions = questions;
                card.choices.insert(0, "answer");
            }
        }
        return card;
    }
    let detail = serde_json::to_string_pretty(input).unwrap_or_default();
    if visible(&detail) && !detail.is_empty() {
        card.kind = match tool {
            "Bash" | "PowerShell" => "command",
            "Edit" | "Write" | "MultiEdit" => "files",
            _ => "tool",
        };
        card.reason = tool.to_owned();
        card.detail = detail;
        card.choices.insert(0, "accept");
    }
    card
}

#[derive(Clone, Copy)]
pub(in crate::session_chat) enum StreamAgent {
    Claude,
    WorkBuddy,
}

impl StreamAgent {
    // Only the original CLI input may be approved. The UI supplies decisions and answers.
    pub(super) fn response(
        self,
        id: &Value,
        original: &Value,
        choice: &str,
        result: Value,
    ) -> Value {
        let updated = match choice {
            "accept" => Some(original.clone()),
            "answer" => {
                let mut updated = original.clone();
                let mut answers = json!({});
                for (question, answer) in result["answers"].as_object().into_iter().flatten() {
                    answers[question] = answer["answers"][0].clone();
                }
                updated["answers"] = answers;
                Some(updated)
            }
            _ => None,
        };
        // WorkBuddy treats a missing 'allowed' as a denial, even with behavior=allow.
        let data = match (self, updated) {
            (Self::WorkBuddy, Some(input)) => json!({"allowed":true,"updatedInput":input}),
            (Self::WorkBuddy, None) => {
                json!({"allowed":false,"reason":"User declined this request.","interrupt":choice=="cancel"})
            }
            (Self::Claude, Some(input)) => json!({"behavior":"allow","updatedInput":input}),
            (Self::Claude, None) => {
                json!({"behavior":"deny","message":"User declined this request.","interrupt":choice=="cancel"})
            }
        };
        json!({"type":"control_response","response":{"subtype":"success","request_id":id,"response":data}})
    }

    pub(in crate::session_chat) async fn run(
        self,
        out: &mut (impl AsyncWrite + Unpin),
        mut input: impl AsyncBufRead + Unpin,
        events: &Channel<Progress>,
        run: Uuid,
        resume: Option<&str>,
        prompt: &str,
        images: &[Image],
    ) -> Result<Output> {
        let (_route, mut replies) = connect(run)?;
        let mut pending: Vec<Pending> = vec![];
        let mut output = Output::default();
        let mut last = None;
        let mut line = vec![];
        let mut init = json!({"subtype":"initialize"});
        if matches!(self, Self::WorkBuddy) {
            // Otherwise --resume can replay an old result before processing this turn.
            init["hasPrompt"] = json!(true);
        }
        write(
            out,
            json!({"type":"control_request","request_id":"init","request":init}),
        )
        .await?;
        let mut initialized = false;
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
            match msg["type"].as_str() {
                Some("control_response") => {
                    let r = &msg["response"];
                    if r["request_id"] == "init" && !initialized {
                        if r["subtype"] != "success" {
                            return Err(r["error"]
                                .as_str()
                                .and_then(super::super::cli_error)
                                .unwrap_or("cli"));
                        }
                        initialized = true;
                        let content = attachments::blocks(json!(prompt), images, true);
                        write(out,json!({"type":"user","message":{"role":"user","content":content},"parent_tool_use_id":null})).await?;
                    }
                }
                Some("control_request") => {
                    let req = &msg["request"];
                    let id = &msg["request_id"];
                    if !id.is_string() || pending.iter().any(|e| e.rpc_id == *id) {
                        return Err("mismatch");
                    }
                    if req["subtype"] != "can_use_tool" {
                        write(out,json!({"type":"control_response","response":{"request_id":id,"subtype":"error","error":"Unsupported request"}})).await?;
                        continue;
                    }
                    if !initialized || (resume.is_some() && output.id.as_deref() != resume) {
                        return Err("mismatch");
                    }
                    if pending.len() >= 16 {
                        return Err("limit");
                    }
                    pending.push(Pending {
                        rpc_id: id.clone(),
                        card: card(req),
                        stream_input: Some((self, req["input"].clone())),
                    });
                    publish(events, &pending, &output)?;
                }
                Some("control_cancel_request") => {
                    pending.retain(|e| e.rpc_id != msg["request_id"]);
                    publish(events, &pending, &output)?;
                }
                _ => {
                    if let Some(code) = stream_error(self, &msg) {
                        return Err(code);
                    }
                    output.observe(&msg)?;
                    if let (Some(expected), Some(actual)) = (resume, output.id.as_deref()) {
                        if actual != expected {
                            return Err("mismatch");
                        }
                    }
                    if output.done {
                        if output.answer.trim().is_empty() {
                            return Err("incomplete");
                        }
                        return Ok(output);
                    }
                    let event = &msg["event"];
                    let block = &event["content_block"];
                    let block = msg["message"]["content"]
                        .as_array()
                        .and_then(|items| {
                            items.iter().find(|item| {
                                item["type"] == "tool_use" || item["type"] == "thinking"
                            })
                        })
                        .unwrap_or(block);
                    let activity = match block["type"].as_str() {
                        Some("thinking" | "redacted_thinking") => Some("thinking"),
                        Some("tool_use") => match block["name"].as_str() {
                            Some("Bash") => Some("command"),
                            Some("Edit" | "MultiEdit" | "Write") => Some("editing"),
                            Some("Read") => Some("reading"),
                            Some("WebSearch" | "Glob" | "Grep") => Some("searching"),
                            _ => Some("tool"),
                        },
                        _ if event["delta"]["type"] == "thinking_delta" => continue,
                        _ if event["delta"]["type"] == "input_json_delta" => continue,
                        _ if event["type"] == "content_block_stop" => {
                            output.tool = false;
                            last = None;
                            None
                        }
                        _ if output.tool => Some("tool"),
                        _ => None,
                    };
                    progress(
                        events,
                        &output.answer,
                        output.tool,
                        activity,
                        chat::completed_changes(&msg),
                        &mut last,
                    )?;
                }
            }
        }
    }
}

fn stream_error(agent: StreamAgent, msg: &Value) -> Option<&'static str> {
    use super::super::cli_error;
    match msg["type"].as_str() {
        Some("assistant") => {
            let content = &msg["message"]["content"];
            let flagged = msg["isApiErrorMessage"] == true || !msg["error"].is_null();
            let text = content.as_str().into_iter().chain(
                content
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|b| b["text"].as_str()),
            );
            for line in text {
                let line = line.trim_start();
                if flagged
                    || match agent {
                        StreamAgent::Claude => {
                            line.starts_with("Failed to authenticate. API Error:")
                        }
                        StreamAgent::WorkBuddy => {
                            line.starts_with("Authentication required. Please use /login")
                        }
                    }
                {
                    if let Some(code) = cli_error(line) {
                        return Some(code);
                    }
                }
            }
            flagged.then_some("cli")
        }
        Some("result") if msg["is_error"] == true || msg["subtype"] != "success" => msg["result"]
            .as_str()
            .and_then(cli_error)
            .or_else(|| {
                msg["errors"]
                    .as_array()?
                    .iter()
                    .filter_map(Value::as_str)
                    .find_map(cli_error)
            })
            .or(Some("cli")),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn workbuddy_login_failure_is_not_a_chat_reply() {
        let text = "Authentication required. Please use /login command to sign in to your account";
        assert_eq!(
            stream_error(
                StreamAgent::WorkBuddy,
                &json!({"type":"assistant","message":{"content":[{"type":"text","text":text}]}})
            ),
            Some("workbuddyLogin")
        );
        assert_eq!(
            stream_error(
                StreamAgent::WorkBuddy,
                &json!({"type":"result","is_error":true,"errors":[text]})
            ),
            Some("workbuddyLogin")
        );
        assert_eq!(
            stream_error(
                StreamAgent::WorkBuddy,
                &json!({"type":"result","is_error":false,"subtype":"success","result":text})
            ),
            None
        );
    }

    #[test]
    fn claude_auth_failures_are_classified_before_publishing_text() {
        let text = "Failed to authenticate. API Error: 403 invalid";
        for event in [
            json!({"type":"assistant","message":{"content":[{"type":"text","text":text}]}}),
            json!({"type":"result","is_error":true,"errors":[text]}),
        ] {
            assert_eq!(stream_error(StreamAgent::Claude, &event), Some("forbidden"));
        }
        let reply = json!({"type":"assistant","message":{"content":"An API Error: 403 can occur"}});
        assert_eq!(stream_error(StreamAgent::Claude, &reply), None);
    }
    #[tokio::test]
    async fn cancelled_prompt_cannot_be_answered_and_turn_can_finish() {
        let run = Uuid::new_v4();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let events = Channel::new(move |body| {
            let event = body.deserialize::<Value>().unwrap();
            if let Some(cards) = event.get("cards") {
                tx.send(cards.clone()).unwrap();
            }
            Ok(())
        });
        let (app, cli) = tokio::io::duplex(16384);
        let (app_read, mut app_write) = tokio::io::split(app);
        let (cli_read, mut cli_write) = tokio::io::split(cli);
        let mut reader = tokio::io::BufReader::new(cli_read);
        let turn = StreamAgent::Claude.run(
            &mut app_write,
            tokio::io::BufReader::new(app_read),
            &events,
            run,
            None,
            "hello",
            &[],
        );
        let peer = async {
            let mut line = Vec::new();
            let init = read(&mut reader, &mut line).await.unwrap();
            write(&mut cli_write,json!({"type":"control_response","response":{"request_id":init["request_id"],"subtype":"success"}})).await.unwrap();
            assert_eq!(
                read(&mut reader, &mut line).await.unwrap()["message"]["content"][0]["text"],
                "hello"
            );
            write(
                &mut cli_write,
                json!({"type":"system","subtype":"init","session_id":"session"}),
            )
            .await
            .unwrap();
            write(&mut cli_write,json!({"type":"control_request","request_id":"r1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"cargo test"}}})).await.unwrap();
            let id = serde_json::from_value(rx.recv().await.unwrap()[0]["id"].clone()).unwrap();
            write(
                &mut cli_write,
                json!({"type":"control_cancel_request","request_id":"r1"}),
            )
            .await
            .unwrap();
            assert_eq!(rx.recv().await.unwrap(), json!([]));
            assert_eq!(decide(run, id, "accept".into(), vec![]).await, Err(EXPIRED));
            write(
                &mut cli_write,
                json!({"type":"result","subtype":"success","result":"done"}),
            )
            .await
            .unwrap();
        };
        let (result, _) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::join!(turn, peer)
        })
        .await
        .unwrap();
        assert_eq!(result.unwrap().answer, "done");
    }

    #[test]
    fn only_original_tool_input_is_returned_and_secrets_cannot_be_approved() {
        let mut req = json!({"tool_name":"Bash","input":{"command":"cargo test"}});
        let id = json!("approval");
        let result = card(&req).response("accept", &[]).unwrap();
        let reply = StreamAgent::Claude.response(&id, &req["input"], "accept", result);
        assert_eq!(reply["response"]["response"]["updatedInput"], req["input"]);
        req["input"]["command"] = json!("password=hidden");
        let c = card(&req);
        assert!(c.response("accept", &[]).is_err());
        assert!(!serde_json::to_string(&c).unwrap().contains("hidden"));
        assert_eq!(
            StreamAgent::Claude.response(&id, &req["input"], "decline", Value::Null)["response"]
                ["response"]["behavior"],
            "deny"
        );
    }
    #[test]
    fn workbuddy_requires_explicit_allowed_and_only_echoes_approved_input() {
        let input = json!({"file_path":"note.txt","content":"example"});
        let reply = |choice| {
            StreamAgent::WorkBuddy.response(&json!("tool-1"), &input, choice, Value::Null)
                ["response"]["response"]
                .clone()
        };
        assert_eq!(
            reply("accept"),
            json!({"allowed":true,"updatedInput":input})
        );
        for choice in ["decline", "cancel", "skip"] {
            let denied = reply(choice);
            assert_eq!(denied["allowed"], false);
            assert_eq!(denied["interrupt"], choice == "cancel");
            assert!(denied.get("updatedInput").is_none());
        }
    }

    #[test]
    fn answers_are_keyed_by_question_text() {
        let req = json!({"tool_name":"AskUserQuestion","input":{"questions":[{"question":"Which?","options":[{"label":"A","description":"first"}]}]}});
        let result = card(&req).response("answer", &["A".into()]).unwrap();
        let reply = StreamAgent::Claude.response(&json!("r1"), &req["input"], "answer", result);
        assert_eq!(
            reply["response"]["response"]["updatedInput"]["answers"]["Which?"],
            "A"
        );
    }
}
