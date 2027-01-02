use super::{
    chat, interactive, progress, route, Channel, ChatModel, Command, Output, Plan, Progress, Result,
};
use agentacle_agent_adapters::JsonAgentAdapter;
use agentacle_core::{Model, ProviderInstance, ProviderStore, RuntimeStore};
use std::{io::Write, path::Path};
use tokio::io::{AsyncBufRead, AsyncWriteExt};

pub(super) const ID: &str = "deepseek-harness";

pub(super) async fn plans(project: &str) -> Vec<Plan> {
    let Ok(store) = crate::v2::cached_open_store() else {
        return vec![];
    };
    available_plans(&store, store.project_plan(project, ID).ok().flatten()).await
}

async fn available_plans(
    store: &(impl ProviderStore + RuntimeStore),
    pinned: Option<String>,
) -> Vec<Plan> {
    let runtimes = store.list_runtimes(ID).await.unwrap_or_default();
    let mut plans = Vec::new();
    for p in store.list_instances(ID).await.unwrap_or_default() {
        if !p.enabled {
            continue;
        }
        let models: Vec<_> = store
            .list_models(&p.id)
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|m| m.enabled && !m.model_name.trim().is_empty())
            .map(|m| ChatModel {
                id: m.id,
                name: m.display_name,
                code: m.model_name,
            })
            .collect();
        if !models.is_empty() {
            for runtime in runtimes
                .iter()
                .filter(|r| r.enabled && r.provider_instance_id == p.id)
            {
                let Some(primary) = models
                    .iter()
                    .find(|m| Some(&m.id) == runtime.model_id.as_ref())
                else {
                    continue;
                };
                plans.push(Plan {
                    id: runtime.id.clone(),
                    name: runtime.name.clone(),
                    provider_id: p.id.clone(),
                    provider: p.name.clone(),
                    is_default: runtime.is_default,
                    automatic: pinned
                        .as_ref()
                        .map_or(runtime.is_default, |id| id == &runtime.id),
                    primary_model: Some(primary.code.clone()),
                    models: vec![primary.clone()],
                });
            }
            // Keep manual model selection and pre-plan session bindings available.
            plans.push(Plan {
                id: p.id.clone(),
                provider_id: p.id,
                name: p.name.clone(),
                provider: p.name,
                primary_model: None,
                automatic: false,
                is_default: false,
                models,
            });
        }
    }
    plans
}

pub(super) async fn configure(
    command: &mut Command,
    choice: &route::Choice,
    resume: Option<&str>,
) -> Result<tempfile::TempDir> {
    let store = crate::v2::cached_open_store().map_err(|_| "runtimeUnavailable")?;
    let p = store
        .get_instance(&choice.provider_id)
        .await
        .map_err(|_| "runtimeUnavailable")?;
    let model = store
        .list_models(&p.id)
        .await
        .map_err(|_| "runtimeUnavailable")?
        .into_iter()
        .find(|m| m.enabled && Some(&m.id) == choice.model_id.as_ref())
        .ok_or("runtimeUnavailable")?;
    let key = crate::v2::harness_key(store.secret_store_ref(), &p)
        .await
        .map_err(|_| "runtimeUnavailable")?;
    let home = dirs::home_dir().ok_or("directory")?;
    prepare(command, &home, &p, &model, &key, resume)
}

fn prepare(
    command: &mut Command,
    home: &Path,
    provider: &ProviderInstance,
    model: &Model,
    key: &str,
    resume: Option<&str>,
) -> Result<tempfile::TempDir> {
    let root = home.join(".agentacle/harness/sessions");
    let patch = JsonAgentAdapter::harness_chat_patch(provider, model, &root)
        .map_err(|_| "runtimeUnavailable")?;
    // Load a clean headless profile per turn. Only native transcripts persist.
    let temp = tempfile::tempdir().map_err(|_| "directory")?;
    let file = temp.path().join("route.yml");
    std::fs::File::create_new(&file)
        .and_then(|mut f| f.write_all(&patch))
        .map_err(|_| "directory")?;
    command
        .env("DSH_HOME", temp.path())
        .env("AGENTACLE_DSH_API_KEY", key)
        .args(["headless", "--patch"])
        .arg(file)
        .args(chat::arguments(ID, resume).ok_or("unavailable")?);
    Ok(temp)
}

pub(super) async fn run(
    mut stdin: tokio::process::ChildStdin,
    mut reader: impl AsyncBufRead + Unpin,
    events: &Channel<Progress>,
    resume: Option<&str>,
    prompt: &str,
    bind: impl Fn(&str) -> Result<()>,
) -> Result<Output> {
    stdin
        .write_all(prompt.as_bytes())
        .await
        .map_err(|_| "failed")?;
    drop(stdin);
    let mut output = Output::default();
    let mut line = Vec::new();
    let mut last = None;
    loop {
        let event = interactive::read(&mut reader, &mut line).await?;
        match event["type"].as_str() {
            Some("session") => {
                let id = event["sessionId"].as_str().ok_or("failed")?;
                if resume.is_some_and(|expected| id != expected)
                    || chat::arguments(ID, Some(id)).is_none()
                {
                    return Err("unavailable");
                }
                bind(id)?;
                output.id = Some(id.to_owned());
            }
            Some("text") => {
                output
                    .answer
                    .push_str(event["text"].as_str().ok_or("failed")?);
                if output.answer.len() > 1024 * 1024 {
                    return Err("limit");
                }
                progress(events, &output.answer, false, None, vec![], &mut last)?;
            }
            Some("final") => {
                if output.id.is_none()
                    || output.id.as_deref() != event["sessionId"].as_str()
                    || event["reason"]["kind"] != "completed"
                {
                    return Err("failed");
                }
                output.answer = event["text"].as_str().ok_or("incomplete")?.to_owned();
                return Ok(output);
            }
            Some("error") => return Err("cli"),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Stdio;
    use tokio::io::{AsyncReadExt, BufReader};

    #[tokio::test]
    async fn harness_default_project_override_and_direct_models_stay_distinct() {
        use agentacle_core::{Agent, NewModel, NewProviderInstance, NewRuntime, ProtocolType};
        let store = agentacle_store::SqliteStore::in_memory(
            agentacle_secret_store::MemorySecretStore::default(),
        )
        .unwrap();
        store
            .upsert_agent(&Agent {
                id: ID.into(),
                name: ID.into(),
                command: String::new(),
                protocol_type: ProtocolType::OpenaiCompatible,
                base_url_env: String::new(),
                api_key_env: None,
                enabled: true,
            })
            .unwrap();
        let p = store
            .create_instance(NewProviderInstance {
                agent_id: ID.into(),
                agent_ids: None,
                template_id: None,
                name: "Test".into(),
                remark: None,
                base_url: "https://example.invalid/v1".into(),
                protocol_type: ProtocolType::OpenaiCompatible,
                auth_type: "api-key".into(),
                auth_header: "Authorization".into(),
                api_key: None,
                extra_headers: None,
                responses_api: None,
            })
            .await
            .unwrap();
        let mut ids = vec![];
        for name in ["one", "two"] {
            let model = store
                .add_model(NewModel {
                    provider_instance_id: p.id.clone(),
                    display_name: name.into(),
                    model_name: name.into(),
                    capability_tags: vec![],
                    context_window: None,
                    support_stream: true,
                    support_tool: true,
                    support_vision: false,
                })
                .await
                .unwrap();
            let plan = store
                .create_runtime(NewRuntime {
                    agent_id: ID.into(),
                    name: name.into(),
                    provider_instance_id: p.id.clone(),
                    model_id: Some(model.id),
                    role_models: Default::default(),
                    is_default: name == "one",
                })
                .await
                .unwrap();
            ids.push(plan.id);
        }
        let plans = available_plans(&store, None).await;
        assert_eq!(plans.iter().find(|p| p.automatic).unwrap().id, ids[0]);
        assert_eq!(
            plans
                .iter()
                .find(|plan| plan.id == p.id)
                .unwrap()
                .models
                .len(),
            2
        );
        let pinned = available_plans(&store, Some(ids[1].clone())).await;
        assert_eq!(
            pinned
                .iter()
                .find(|p| p.automatic)
                .unwrap()
                .primary_model
                .as_deref(),
            Some("two")
        );
        store.set_default_runtime(&ids[1]).await.unwrap();
        assert_eq!(
            available_plans(&store, None)
                .await
                .iter()
                .find(|p| p.automatic)
                .unwrap()
                .id,
            ids[1]
        );
        store.toggle_instance(&p.id, false).await.unwrap();
        assert!(available_plans(&store, None).await.is_empty());
    }

    #[tokio::test]
    #[ignore = "requires DeepSeek Harness on PATH"]
    async fn harness_sends_and_resumes_against_loopback() {
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/v1", server.local_addr().unwrap());
        let mock = tokio::spawn(async move {
            while let Ok((mut socket, _)) = server.accept().await {
                let mut request = Vec::new();
                loop {
                    if socket.read_buf(&mut request).await.unwrap() == 0 {
                        break;
                    }
                    let Some(i) = request.windows(4).position(|w| w == b"\r\n\r\n") else {
                        continue;
                    };
                    let Ok(body) = serde_json::from_slice::<serde_json::Value>(&request[i + 4..])
                    else {
                        continue;
                    };
                    assert!(body["model"] == "probe");
                    let response = concat!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
                        r#"data: {"id":"chatcmpl-1","model":"probe","choices":[{"index":0,"delta":{"role":"assistant","content":"reply"},"finish_reason":null}]}"#,
                        "\n\n",r#"data: {"id":"chatcmpl-1","model":"probe","choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}"#,
                        "\n\ndata: [DONE]\n\n");
                    socket.write_all(response.as_bytes()).await.unwrap();
                    break;
                }
            }
        });
        let provider = ProviderInstance {
            id: "ac-01".into(),
            agent_id: ID.into(),
            agent_ids: vec![ID.into()],
            name: "Local".into(),
            base_url: url,
            protocol_type: agentacle_core::ProtocolType::OpenaiCompatible,
            auth_type: "api-key".into(),
            auth_header: "Authorization".into(),
            key_ref: "fixture".into(),
            enabled: true,
            template_id: None,
            remark: None,
            headers_ref: None,
            responses_api: None,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
        };
        let model = Model {
            id: "1".into(),
            provider_instance_id: provider.id.clone(),
            model_name: "probe".into(),
            display_name: "Probe".into(),
            enabled: true,
            capability_tags: vec![],
            context_window: None,
            support_stream: true,
            support_tool: true,
            support_vision: false,
        };
        let home = tempfile::tempdir().unwrap();
        let cwd = home.path().join("project");
        std::fs::create_dir(&cwd).unwrap();
        let mut resume = None;
        for prompt in ["first", "follow up"] {
            let mut command = super::super::projects::executable(ID).unwrap();
            let _profile = prepare(
                &mut command,
                home.path(),
                &provider,
                &model,
                "dummy",
                resume.as_deref(),
            )
            .unwrap();
            let mut child = command
                .current_dir(&cwd)
                .env_remove("DEEPSEEK_API_KEY")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            let bound = std::sync::OnceLock::new();
            let result = tokio::time::timeout(
                std::time::Duration::from_secs(30),
                run(
                    child.stdin.take().unwrap(),
                    BufReader::new(child.stdout.take().unwrap()),
                    &Channel::new(|_| Ok(())),
                    resume.as_deref(),
                    prompt,
                    |id| bound.set(id.to_owned()).map_err(|_| "mismatch"),
                ),
            )
            .await
            .unwrap()
            .unwrap();
            assert!(child.wait().await.unwrap().success());
            assert!(result.answer == "reply");
            assert_eq!(bound.get(), result.id.as_ref());
            resume = result.id;
        }
        mock.abort();
        let sessions = agentacle_core::discover_local_sessions(home.path());
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].activity.session_id, resume.unwrap());
        let view = chat::history(home.path(), &sessions[0]).unwrap();
        assert_eq!(view.messages.len(), 4);
        let trace = agentacle_core::session_trace::read(home.path(), &sessions[0]).unwrap();
        assert_eq!(trace.turns.len(), 2);
        for turn in trace.turns {
            let row = serde_json::to_value(turn).unwrap();
            assert_eq!(row["steps"][0]["kind"], "model");
            assert_eq!(row["steps"][0]["name"], "probe");
            assert_eq!(row["steps"][1]["kind"], "finish");
        }
    }
}
