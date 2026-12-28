//! End-to-end gateway tests: a real loopback gateway in front of a fake
//! upstream provider. These pin the externally visible behaviour of every
//! entry point (what the agent gets back, what the provider receives, what
//! is logged) so the request pipeline can be refactored safely.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agentacle_core::session_link::{
    SessionInput, SessionScreen, SESSION_INPUT_PATH, SESSION_SCREEN_PATH,
};
use agentacle_gateway::{
    Gateway, ModelRoutes, PolicyDecision, PolicyRequest, RequestLogSink, RequestOutcome,
    RequestPolicy, RuntimeResolver, RuntimeTarget, SessionControl, TargetProtocol, TokenUsage,
};
use axum::{
    body::Body,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};
use serde_json::{json, Value};

const PROVIDER_KEY: &str = "sk-provider-secret";
const GATEWAY_TOKEN: &str = "agt-test-token";

// ── Fake upstream provider ──────────────────────────────────────────────

#[derive(Clone, Debug)]
struct Seen {
    path: &'static str,
    headers: HeaderMap,
    body: Value,
}

#[derive(Clone, Default)]
struct Upstream {
    seen: Arc<Mutex<Vec<Seen>>>,
    /// Models that answer 429 instead of succeeding.
    rate_limited: Arc<Mutex<Vec<String>>>,
}

impl Upstream {
    fn requests(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }

    fn record(&self, path: &'static str, headers: HeaderMap, body: &Value) -> Option<Response> {
        self.seen.lock().unwrap().push(Seen {
            path,
            headers,
            body: body.clone(),
        });
        let model = body["model"].as_str().unwrap_or_default().to_string();
        self.rate_limited.lock().unwrap().contains(&model).then(|| {
            (
                StatusCode::TOO_MANY_REQUESTS,
                Json(json!({"error": "busy"})),
            )
                .into_response()
        })
    }
}

fn sse(events: &[String]) -> Response {
    Response::builder()
        .header("content-type", "text/event-stream")
        .body(Body::from(events.concat()))
        .unwrap()
}

async fn anthropic_messages(
    State(upstream): State<Upstream>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Some(rejection) = upstream.record("/v1/messages", headers, &body) {
        return rejection;
    }
    if body["stream"] == true {
        let event = |name: &str, data: Value| format!("event: {name}\ndata: {data}\n\n");
        return sse(&[
            event(
                "message_start",
                json!({"type":"message_start","message":{"id":"msg_1","type":"message","role":"assistant","model":body["model"],"content":[],"usage":{"input_tokens":11,"output_tokens":1}}}),
            ),
            event(
                "content_block_delta",
                json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"streamed hello"}}),
            ),
            event(
                "message_delta",
                json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":7}}),
            ),
            event("message_stop", json!({"type":"message_stop"})),
        ]);
    }
    Json(json!({
        "id": "msg_1",
        "type": "message",
        "role": "assistant",
        "model": body["model"],
        "content": [{"type": "text", "text": "hello from anthropic"}],
        "stop_reason": "end_turn",
        "usage": {"input_tokens": 12, "output_tokens": 5}
    }))
    .into_response()
}

async fn chat_completions(
    State(upstream): State<Upstream>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Some(rejection) = upstream.record("/chat/completions", headers, &body) {
        return rejection;
    }
    if body["stream"] == true {
        let chunk = |data: Value| format!("data: {data}\n\n");
        return sse(&[
            chunk(
                json!({"id":"c1","object":"chat.completion.chunk","model":body["model"],"choices":[{"index":0,"delta":{"role":"assistant","content":"streamed "}}]}),
            ),
            chunk(
                json!({"id":"c1","object":"chat.completion.chunk","model":body["model"],"choices":[{"index":0,"delta":{"content":"hello"},"finish_reason":"stop"}]}),
            ),
            chunk(
                json!({"id":"c1","object":"chat.completion.chunk","model":body["model"],"choices":[],"usage":{"prompt_tokens":21,"completion_tokens":9,"total_tokens":30}}),
            ),
            "data: [DONE]\n\n".to_string(),
        ]);
    }
    Json(json!({
        "id": "c1",
        "object": "chat.completion",
        "model": body["model"],
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": "hello from openai"},
            "finish_reason": "stop"
        }],
        "usage": {"prompt_tokens": 20, "completion_tokens": 8, "total_tokens": 28}
    }))
    .into_response()
}

async fn responses(
    State(upstream): State<Upstream>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if let Some(rejection) = upstream.record("/responses", headers, &body) {
        return rejection;
    }
    Json(json!({
        "id": "resp_1",
        "object": "response",
        "status": "completed",
        "model": body["model"],
        "output": [{"type":"message","role":"assistant","content":[{"type":"output_text","text":"hello from responses"}]}],
        "usage": {"input_tokens": 30, "output_tokens": 4, "total_tokens": 34}
    }))
    .into_response()
}

async fn spawn(app: Router) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    addr
}

async fn spawn_upstream() -> (Upstream, String) {
    let upstream = Upstream::default();
    let app = Router::new()
        .route("/v1/messages", post(anthropic_messages))
        .route("/chat/completions", post(chat_completions))
        .route("/responses", post(responses))
        .with_state(upstream.clone());
    let addr = spawn(app).await;
    (upstream, format!("http://{addr}"))
}

// ── Gateway hosts ───────────────────────────────────────────────────────

struct FixedResolver(Option<RuntimeTarget>);

#[async_trait::async_trait]
impl RuntimeResolver for FixedResolver {
    async fn resolve(
        &self,
        _agent_id: &str,
        _incoming_model: Option<&str>,
    ) -> Option<RuntimeTarget> {
        self.0.clone()
    }
}

fn target(base_url: &str, protocol: TargetProtocol) -> RuntimeTarget {
    RuntimeTarget {
        identity: Default::default(),
        base_url: base_url.to_string(),
        protocol,
        auth_header: match protocol {
            TargetProtocol::Anthropic => "x-api-key".into(),
            TargetProtocol::OpenAiCompatible => "Authorization".into(),
        },
        api_key: Some(PROVIDER_KEY.into()),
        model_name: Some("provider-model".into()),
        routes: ModelRoutes::default(),
        extra_headers: vec![("x-extra".into(), "1".into())],
        supports_responses_api: false,
    }
}

#[derive(Default)]
struct Logs {
    outcomes: Mutex<Vec<RequestOutcome>>,
    token_updates: Mutex<Vec<(String, TokenUsage)>>,
}

#[async_trait::async_trait]
impl RequestLogSink for Logs {
    async fn record(&self, outcome: RequestOutcome) {
        self.outcomes.lock().unwrap().push(outcome);
    }

    async fn record_with_id(&self, outcome: RequestOutcome) -> Option<String> {
        let mut outcomes = self.outcomes.lock().unwrap();
        outcomes.push(outcome);
        Some(format!("log-{}", outcomes.len()))
    }

    async fn update_tokens(&self, log_id: &str, usage: TokenUsage) {
        self.token_updates
            .lock()
            .unwrap()
            .push((log_id.to_string(), usage));
    }
}

impl Logs {
    fn only(&self) -> RequestOutcome {
        let outcomes = self.outcomes.lock().unwrap();
        assert_eq!(outcomes.len(), 1, "expected exactly one logged request");
        outcomes[0].clone()
    }

    async fn wait_for_token_update(&self) -> (String, TokenUsage) {
        for _ in 0..100 {
            if let Some(update) = self.token_updates.lock().unwrap().first().cloned() {
                return update;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("stream finished without a token update");
    }
}

struct Harness {
    url: String,
    logs: Arc<Logs>,
    client: reqwest::Client,
}

impl Harness {
    async fn start(target: Option<RuntimeTarget>) -> Self {
        Self::start_with(target, |gateway| gateway).await
    }

    async fn start_with(
        target: Option<RuntimeTarget>,
        configure: impl FnOnce(Gateway) -> Gateway,
    ) -> Self {
        let logs = Arc::new(Logs::default());
        let gateway = Gateway::new(Arc::new(FixedResolver(target)))
            .log_sink(logs.clone())
            .auth_token(GATEWAY_TOKEN);
        let (addr, _handle) = configure(gateway).serve(0).await.unwrap();
        Self {
            url: format!("http://{addr}"),
            logs,
            client: reqwest::Client::new(),
        }
    }

    fn post(&self, path: &str, body: &Value) -> reqwest::RequestBuilder {
        self.client
            .post(format!("{}{path}", self.url))
            .header("x-api-key", GATEWAY_TOKEN)
            .json(body)
    }
}

fn claude_request(stream: bool) -> Value {
    json!({
        "model": "claude-sonnet-4-5",
        "max_tokens": 64,
        "stream": stream,
        "messages": [{"role": "user", "content": "Summarise the failing test output"}]
    })
}

#[tokio::test]
async fn models_returns_the_active_claude_model() {
    let gateway = Harness::start(Some(target(
        "http://127.0.0.1:1",
        TargetProtocol::Anthropic,
    )))
    .await;
    let url = format!("{}/v1/models", gateway.url);
    let unauthorized = gateway.client.get(&url).send().await.unwrap();
    assert_eq!(unauthorized.status(), 401);
    let response = gateway
        .client
        .get(&url)
        .header("x-api-key", GATEWAY_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.unwrap();
    assert!(!body.to_string().contains(PROVIDER_KEY));
    assert_eq!(body["has_more"], false);
    assert_eq!(body["data"][0]["type"], "model");
    assert_eq!(body["data"][0]["id"], "provider-model");
}

// ── /v1/messages ────────────────────────────────────────────────────────

#[tokio::test]
async fn messages_pass_through_to_an_anthropic_provider() {
    let (upstream, base) = spawn_upstream().await;
    let gateway = Harness::start(Some(target(&base, TargetProtocol::Anthropic))).await;

    let response = gateway
        .post("/v1/messages", &claude_request(false))
        .header("anthropic-version", "2023-06-01")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let body: Value = response.json().await.unwrap();
    assert_eq!(body["content"][0]["text"], "hello from anthropic");

    let seen = upstream.requests();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].path, "/v1/messages");
    // The provider gets its real key and the runtime's model; the gateway
    // token the agent presented must never travel upstream.
    assert_eq!(seen[0].headers["x-api-key"], PROVIDER_KEY);
    assert_eq!(seen[0].headers["x-extra"], "1");
    assert_eq!(seen[0].body["model"], "provider-model");
    assert!(!format!("{:?}", seen[0].headers).contains(GATEWAY_TOKEN));

    let outcome = gateway.logs.only();
    assert_eq!(outcome.agent_id.as_deref(), Some("claude"));
    assert_eq!(outcome.request_path, "/v1/messages");
    assert_eq!(outcome.status_code, 200);
    assert_eq!(outcome.model_name.as_deref(), Some("provider-model"));
    assert_eq!(outcome.error_message, None);
    let usage = outcome
        .usage
        .expect("non-streaming usage is logged immediately");
    assert_eq!(usage.input_tokens, Some(12));
    assert_eq!(usage.output_tokens, Some(5));
}

#[tokio::test]
async fn messages_are_translated_for_an_openai_compatible_provider() {
    let (upstream, base) = spawn_upstream().await;
    let gateway = Harness::start(Some(target(&base, TargetProtocol::OpenAiCompatible))).await;

    let body: Value = gateway
        .post("/v1/messages", &claude_request(false))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    // The agent still gets an Anthropic-shaped message back.
    assert_eq!(body["type"], "message");
    assert_eq!(body["role"], "assistant");
    assert_eq!(body["content"][0]["text"], "hello from openai");

    let seen = upstream.requests();
    assert_eq!(seen[0].path, "/chat/completions");
    assert_eq!(
        seen[0].headers["authorization"],
        format!("Bearer {PROVIDER_KEY}")
    );
    assert_eq!(seen[0].body["model"], "provider-model");
    assert_eq!(seen[0].body["messages"][0]["role"], "user");

    let usage = gateway.logs.only().usage.unwrap();
    assert_eq!(usage.input_tokens, Some(20));
    assert_eq!(usage.output_tokens, Some(8));
}

#[tokio::test]
async fn streaming_messages_relay_events_and_log_tokens_when_the_stream_ends() {
    let (_upstream, base) = spawn_upstream().await;
    let gateway = Harness::start(Some(target(&base, TargetProtocol::Anthropic))).await;

    let response = gateway
        .post("/v1/messages", &claude_request(true))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let text = response.text().await.unwrap();
    assert!(text.contains("streamed hello"));
    assert!(text.contains("message_stop"));

    // Phase 1 logs the request without tokens; phase 2 fills them in.
    let outcome = gateway.logs.only();
    assert_eq!(outcome.status_code, 200);
    let (log_id, usage) = gateway.logs.wait_for_token_update().await;
    assert_eq!(log_id, "log-1");
    assert_eq!(usage.input_tokens, Some(11));
    assert_eq!(usage.output_tokens, Some(7));
}

#[tokio::test]
async fn streaming_messages_are_converted_from_openai_chunks() {
    let (_upstream, base) = spawn_upstream().await;
    let gateway = Harness::start(Some(target(&base, TargetProtocol::OpenAiCompatible))).await;

    let text = gateway
        .post("/v1/messages", &claude_request(true))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    assert!(text.contains("event: message_start"));
    assert!(text.contains("streamed "));
    assert!(text.contains("event: message_stop"));

    let (_, usage) = gateway.logs.wait_for_token_update().await;
    assert_eq!(usage.input_tokens, Some(21));
    assert_eq!(usage.output_tokens, Some(9));
}

// ── Other entry points ──────────────────────────────────────────────────

#[tokio::test]
async fn chat_completions_pass_through_with_the_runtime_model() {
    let (upstream, base) = spawn_upstream().await;
    let gateway = Harness::start(Some(target(&base, TargetProtocol::OpenAiCompatible))).await;

    let body: Value = gateway
        .post(
            "/v1/chat/completions",
            &json!({"model":"gpt-x","messages":[{"role":"user","content":"hi there friend"}]}),
        )
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        body["choices"][0]["message"]["content"],
        "hello from openai"
    );
    assert_eq!(upstream.requests()[0].body["model"], "provider-model");

    let outcome = gateway.logs.only();
    assert_eq!(outcome.request_path, "/v1/chat/completions");
    assert_eq!(outcome.status_code, 200);
    assert_eq!(outcome.usage.unwrap().output_tokens, Some(8));
}

#[tokio::test]
async fn responses_are_translated_through_chat_completions_when_unsupported() {
    let (upstream, base) = spawn_upstream().await;
    let gateway = Harness::start(Some(target(&base, TargetProtocol::OpenAiCompatible))).await;

    let body: Value = gateway
        .post(
            "/v1/responses",
            &json!({"model":"gpt-x","input":[{"role":"user","content":[{"type":"input_text","text":"refactor the parser"}]}]}),
        )
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(body["object"], "response");
    assert!(body.to_string().contains("hello from openai"));
    assert_eq!(upstream.requests()[0].path, "/chat/completions");

    let outcome = gateway.logs.only();
    assert_eq!(outcome.agent_id.as_deref(), Some("codex"));
    assert_eq!(outcome.request_path, "/v1/responses");
    assert_eq!(outcome.status_code, 200);
}

#[tokio::test]
async fn codex_additional_tools_round_trip_through_chat() {
    let upstream = Upstream::default();
    let app = Router::new()
        .route("/chat/completions", post(codex_tool_reply))
        .with_state(upstream.clone());
    let base = format!("http://{}", spawn(app).await);
    let gateway = Harness::start(Some(target(&base, TargetProtocol::OpenAiCompatible))).await;
    let mut request = json!({
        "model":"gpt-x","input":[
            {"type":"additional_tools","role":"developer","tools":[
                {"type":"namespace","name":"functions","tools":[
                    {"type":"custom","name":"exec","description":"Run JavaScript"},
                    {"type":"function","name":"wait","parameters":{"type":"object"}}
                ]},
                {"type":"namespace","name":"other","tools":[{"type":"function","name":"wait"}]}
            ]},
            {"type":"message","role":"user","content":"check"}
        ]
    });
    for stream in [false, true] {
        request["stream"] = json!(stream);
        let response = gateway
            .post("/v1/responses", &request)
            .send()
            .await
            .unwrap();
        let body: Value = if stream {
            let text = response.text().await.unwrap();
            let events: Vec<Value> = text
                .lines()
                .filter_map(|line| serde_json::from_str(line.strip_prefix("data: ")?).ok())
                .collect();
            let done = events
                .iter()
                .find(|e| e["type"] == "response.output_item.done")
                .unwrap();
            assert_eq!(done["item"]["type"], "custom_tool_call");
            assert_eq!(done["item"]["input"], "text('测试')");
            events.last().unwrap()["response"].clone()
        } else {
            response.json().await.unwrap()
        };
        let call = &body["output"][0];
        assert_eq!(call["name"], "exec");
        assert_eq!(call["namespace"], "functions");
        assert_eq!(call["type"], "custom_tool_call");
        assert_eq!(call["input"], "text('测试')");
        assert!(call.get("arguments").is_none());
        let sent = upstream.requests().pop().unwrap().body;
        let tools = sent["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 3);
        assert_eq!(tools[0]["function"]["name"], "functions__exec");
        assert_eq!(
            tools[0]["function"]["parameters"]["required"],
            json!(["input"])
        );
        assert_ne!(tools[1]["function"]["name"], tools[2]["function"]["name"]);
        if !stream {
            let items = request["input"].as_array_mut().unwrap();
            items.push(call.clone());
            items.push(json!({"type":"custom_tool_call_output","call_id":call["call_id"],
                "output":[{"type":"input_text","text":"result: "},{"type":"input_text","text":"42"}]}));
        } else {
            let messages = &sent["messages"];
            let replay = &messages[1]["tool_calls"][0];
            assert_eq!(replay["function"]["name"], "functions__exec");
            assert_eq!(
                replay["function"]["arguments"],
                json!({"input":"text('测试')"}).to_string()
            );
            assert_eq!(messages[2]["tool_call_id"], replay["id"]);
            assert_eq!(messages[2]["content"], "result: 42");
        }
    }
}

async fn codex_tool_reply(
    State(upstream): State<Upstream>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    upstream.record("/chat/completions", headers, &body);
    let args = json!({"input":"text('测试')"}).to_string();
    let mut call = json!({"id":"call_test","type":"function",
        "function":{"name":"functions__exec","arguments":args}});
    if body["stream"] == true {
        let chunk = |tc: Value| {
            let data = json!({"choices":[{"delta":{"tool_calls":[tc]}}]});
            format!("data: {data}\n\n")
        };
        call["index"] = json!(0);
        call["function"]["arguments"] = json!(&args[..12]);
        return sse(&[
            chunk(call),
            chunk(json!({"index":0,"function":{"arguments":&args[12..]}})),
            "data: [DONE]\n\n".into(),
        ]);
    }
    Json(json!({"choices":[{"message":{"role":"assistant","tool_calls":[call]}}]})).into_response()
}

#[tokio::test]
async fn responses_pass_through_when_the_provider_supports_them() {
    let (upstream, base) = spawn_upstream().await;
    let mut native = target(&base, TargetProtocol::OpenAiCompatible);
    native.supports_responses_api = true;
    let gateway = Harness::start(Some(native)).await;

    let body: Value = gateway
        .post(
            "/v1/responses",
            &json!({"model":"gpt-x","input":"refactor the parser"}),
        )
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(body.to_string().contains("hello from responses"));
    assert_eq!(upstream.requests()[0].path, "/responses");
    assert_eq!(gateway.logs.only().usage.unwrap().input_tokens, Some(30));
}

#[tokio::test]
async fn gemini_requests_are_translated_both_ways() {
    let (upstream, base) = spawn_upstream().await;
    let gateway = Harness::start(Some(target(&base, TargetProtocol::OpenAiCompatible))).await;

    let body: Value = gateway
        .post(
            "/v1beta/models/gemini-2.5-pro:generateContent",
            &json!({"contents":[{"role":"user","parts":[{"text":"explain this module"}]}]}),
        )
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        body["candidates"][0]["content"]["parts"][0]["text"],
        "hello from openai"
    );
    assert_eq!(upstream.requests()[0].path, "/chat/completions");

    let outcome = gateway.logs.only();
    assert_eq!(outcome.agent_id.as_deref(), Some("gemini"));
    assert_eq!(outcome.status_code, 200);
}

// ── Failure paths ───────────────────────────────────────────────────────

#[tokio::test]
async fn a_missing_runtime_or_key_is_reported_and_logged_without_calling_upstream() {
    let (upstream, base) = spawn_upstream().await;

    let no_runtime = Harness::start(None).await;
    let response = no_runtime
        .post("/v1/messages", &claude_request(false))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 503);
    assert_eq!(no_runtime.logs.only().status_code, 503);

    let mut keyless = target(&base, TargetProtocol::Anthropic);
    keyless.api_key = None;
    let no_key = Harness::start(Some(keyless)).await;
    let response = no_key
        .post("/v1/messages", &claude_request(false))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 401);
    let outcome = no_key.logs.only();
    assert_eq!(outcome.status_code, 401);
    assert!(outcome.error_message.unwrap().contains("API Key"));

    assert!(upstream.requests().is_empty());
}

#[tokio::test]
async fn upstream_errors_are_relayed_and_logged() {
    let (upstream, base) = spawn_upstream().await;
    upstream
        .rate_limited
        .lock()
        .unwrap()
        .push("provider-model".into());
    let gateway = Harness::start(Some(target(&base, TargetProtocol::Anthropic))).await;

    let response = gateway
        .post("/v1/messages", &claude_request(false))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 429);
    let outcome = gateway.logs.only();
    assert_eq!(outcome.status_code, 429);
    assert_eq!(
        outcome.error_message.as_deref(),
        Some("upstream status 429")
    );
}

#[tokio::test]
async fn a_rate_limited_model_falls_back_once() {
    let (upstream, base) = spawn_upstream().await;
    upstream
        .rate_limited
        .lock()
        .unwrap()
        .push("provider-model".into());
    let mut with_fallback = target(&base, TargetProtocol::Anthropic);
    with_fallback.routes = ModelRoutes::from_roles(
        &[("@fallback".to_string(), "backup-model".to_string())].into(),
        &["backup-model".to_string()],
    );
    let gateway = Harness::start(Some(with_fallback)).await;

    let response = gateway
        .post("/v1/messages", &claude_request(false))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let models: Vec<_> = upstream
        .requests()
        .iter()
        .map(|seen| seen.body["model"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(models, ["provider-model", "backup-model"]);
    assert_eq!(
        gateway.logs.only().model_name.as_deref(),
        Some("backup-model")
    );
}

// ── Guard ───────────────────────────────────────────────────────────────

#[tokio::test]
async fn requests_without_the_token_or_from_a_web_page_never_reach_the_provider() {
    let (upstream, base) = spawn_upstream().await;
    let gateway = Harness::start(Some(target(&base, TargetProtocol::Anthropic))).await;
    let url = format!("{}/v1/messages", gateway.url);
    let send = |request: reqwest::RequestBuilder| async move {
        request
            .json(&claude_request(false))
            .send()
            .await
            .unwrap()
            .status()
    };

    // No token, and the old shared placeholder, are both refused.
    assert_eq!(send(gateway.client.post(&url)).await, 401);
    assert_eq!(
        send(
            gateway
                .client
                .post(&url)
                .header("x-api-key", "runtimedeck-gateway")
        )
        .await,
        401
    );
    // A valid token does not help a cross-site or DNS-rebound request.
    let authed = || gateway.client.post(&url).header("x-api-key", GATEWAY_TOKEN);
    assert_eq!(
        send(authed().header("origin", "https://attacker.example")).await,
        403
    );
    assert_eq!(
        send(authed().header("host", "attacker.example:8788")).await,
        403
    );

    assert!(upstream.requests().is_empty());
    assert!(gateway.logs.outcomes.lock().unwrap().is_empty());

    // Each agent's own key carrier works.
    assert_eq!(send(authed()).await, 200);
    assert_eq!(
        send(gateway.client.post(&url).bearer_auth(GATEWAY_TOKEN)).await,
        200
    );
}

/// Resolves WorkBuddy by its own per-provider credential, like the desktop.
struct WorkbuddyResolver(RuntimeTarget);

#[async_trait::async_trait]
impl RuntimeResolver for WorkbuddyResolver {
    async fn resolve(&self, _: &str, _: Option<&str>) -> Option<RuntimeTarget> {
        None
    }

    async fn resolve_workbuddy(&self, token: &str, _model: &str) -> Option<RuntimeTarget> {
        (token == "provider.proof").then(|| self.0.clone())
    }
}

#[tokio::test]
async fn workbuddy_is_admitted_by_its_own_credential_but_still_only_from_loopback() {
    let (upstream, base) = spawn_upstream().await;
    let resolver = WorkbuddyResolver(target(&base, TargetProtocol::OpenAiCompatible));
    let (addr, _handle) = Gateway::new(Arc::new(resolver))
        .auth_token(GATEWAY_TOKEN)
        .serve(0)
        .await
        .unwrap();
    let client = reqwest::Client::new();
    let url = format!("http://{addr}/workbuddy/v1/chat/completions");
    let body = json!({"model": "chat", "messages": [{"role": "user", "content": "hi"}]});
    let send = |request: reqwest::RequestBuilder| {
        let body = body.clone();
        async move { request.json(&body).send().await.unwrap().status() }
    };

    // The gateway token is not a WorkBuddy binding, and no credential is no
    // credential: the route decides, and refuses.
    assert_eq!(send(client.post(&url)).await, 401);
    assert_eq!(
        send(client.post(&url).bearer_auth(GATEWAY_TOKEN)).await,
        401
    );
    // The host and origin rules apply to it like any other route.
    let bound = || client.post(&url).bearer_auth("provider.proof");
    assert_eq!(
        send(bound().header("origin", "https://attacker.example")).await,
        403
    );
    assert!(upstream.requests().is_empty());

    assert_eq!(send(bound()).await, 200);
    let seen = upstream.requests();
    assert_eq!(seen.len(), 1);
    // The provider receives its real key, never the local credential.
    let forwarded = format!("{:?}", seen[0].headers);
    assert!(forwarded.contains(PROVIDER_KEY));
    assert!(!forwarded.contains("provider.proof"));

    // Every other route still needs the gateway token.
    let messages = format!("http://{addr}/v1/messages");
    assert_eq!(
        send(client.post(&messages).bearer_auth("provider.proof")).await,
        401
    );
}

#[tokio::test]
async fn the_log_names_the_conversation_the_agent_reported() {
    let (_upstream, base) = spawn_upstream().await;
    let gateway = Harness::start(Some(target(&base, TargetProtocol::Anthropic))).await;
    let id = "b29c7052-874c-4f86-8e11-f93abbc7ad81";
    let response = gateway
        .post("/v1/messages", &claude_request(false))
        .header("x-claude-code-session-id", id)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(gateway.logs.only().agent_session_id.as_deref(), Some(id));
}

#[tokio::test]
async fn hook_endpoints_accept_the_token_in_the_url() {
    let gateway = Harness::start(None).await;
    let hook = json!({"hook_event_name":"Stop","session_id":"s1","cwd":"/work/app"});
    let post = |url: String| {
        let request = gateway.client.post(url).json(&hook);
        async move { request.send().await.unwrap().status() }
    };
    assert_eq!(
        post(format!("{}/_agentacle/claude-hook", gateway.url)).await,
        401
    );
    assert_eq!(
        post(format!(
            "{}/_agentacle/claude-hook?token={GATEWAY_TOKEN}",
            gateway.url
        ))
        .await,
        204
    );
    assert_eq!(
        post(format!(
            "{}/_agentacle/codex-hook?token={GATEWAY_TOKEN}",
            gateway.url
        ))
        .await,
        204
    );
}

// ── Policy ──────────────────────────────────────────────────────────────

struct DenyProject(&'static str);

#[async_trait::async_trait]
impl RequestPolicy for DenyProject {
    async fn admit(&self, request: PolicyRequest<'_>) -> PolicyDecision {
        if request.project_id == Some(self.0) {
            PolicyDecision::deny(format!("daily budget reached for {}", self.0))
        } else {
            PolicyDecision::Allow
        }
    }
}

#[tokio::test]
async fn a_denied_request_is_answered_locally_and_logged() {
    let (upstream, base) = spawn_upstream().await;
    let gateway = Harness::start_with(Some(target(&base, TargetProtocol::Anthropic)), |gateway| {
        gateway.policy(Arc::new(DenyProject("/work/blocked")))
    })
    .await;

    let response = gateway
        .post("/v1/messages", &claude_request(false))
        .header("x-agentacle-project-id", "/work/blocked")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 400);
    let body: Value = response.json().await.unwrap();
    assert!(body["error"]["message"]
        .as_str()
        .unwrap()
        .contains("daily budget"));
    assert!(upstream.requests().is_empty());
    let outcome = gateway.logs.only();
    assert_eq!(outcome.status_code, 400);
    assert!(outcome.error_message.unwrap().contains("daily budget"));

    // Other projects are unaffected.
    let allowed = gateway
        .post("/v1/messages", &claude_request(false))
        .header("x-agentacle-project-id", "/work/other")
        .send()
        .await
        .unwrap();
    assert_eq!(allowed.status(), 200);
    assert_eq!(upstream.requests().len(), 1);
}

// ── Privacy ─────────────────────────────────────────────────────────────

#[tokio::test]
async fn prompt_words_only_reach_the_log_when_recording_them_is_allowed() {
    let (_upstream, base) = spawn_upstream().await;
    let read_file_turn = json!({
        "model": "claude-sonnet-4-5",
        "messages": [
            {"role": "user", "content": "Rotate the Stripe webhook secret"},
            {"role": "assistant", "content": [{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"/work/app/billing/secrets.rs"}}]},
            {"role": "user", "content": [{"type":"tool_result","tool_use_id":"t1","content":"..."}]}
        ]
    });

    let default = Harness::start(Some(target(&base, TargetProtocol::Anthropic))).await;
    default
        .post("/v1/messages", &read_file_turn)
        .send()
        .await
        .unwrap();
    let labelled = format!("{:?}", default.logs.only());
    assert!(labelled.contains("Rotate the Stripe webhook secret"));
    // The step label names what the step acted on.
    assert!(labelled.contains("tool_result|Read"));

    let private = Harness::start_with(Some(target(&base, TargetProtocol::Anthropic)), |gateway| {
        gateway.record_prompt_text(false)
    })
    .await;
    private
        .post("/v1/messages", &read_file_turn)
        .send()
        .await
        .unwrap();
    let outcome = private.logs.only();
    let redacted = format!("{outcome:?}");
    assert!(!redacted.contains("Stripe"));
    assert!(!redacted.contains("|Read"));
    // Structure and accounting are untouched.
    assert_eq!(
        outcome.conversation_name.as_deref(),
        Some("Agent conversation")
    );
    assert_eq!(outcome.status_code, 200);
    assert!(outcome.usage.unwrap().input_tokens.is_some());
    assert!(outcome.activity_name.unwrap().ends_with('|'));
}

// ── Session control ─────────────────────────────────────────────────────

#[derive(Default)]
struct FakeSession {
    sent: Mutex<Vec<SessionInput>>,
}

#[async_trait::async_trait]
impl SessionControl for FakeSession {
    async fn send(&self, input: SessionInput) -> Result<(), String> {
        if input.text.as_deref() == Some("closed") {
            return Err("session has ended".into());
        }
        self.sent.lock().unwrap().push(input);
        Ok(())
    }

    fn screen(&self) -> SessionScreen {
        SessionScreen {
            rows: 24,
            cols: 80,
            lines: vec!["> ready".into()],
            cursor_row: 0,
            cursor_col: 7,
            revision: 3,
        }
    }
}

#[tokio::test]
async fn session_routes_exist_only_for_a_bridged_session_and_need_the_token() {
    let plain = Harness::start(None).await;
    let response = plain
        .client
        .get(format!("{}{SESSION_SCREEN_PATH}", plain.url))
        .header("x-agentacle-token", GATEWAY_TOKEN)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 404);

    let session = Arc::new(FakeSession::default());
    let control = session.clone();
    let bridged = Harness::start_with(None, move |gateway| gateway.session_control(control)).await;
    let screen_url = format!("{}{SESSION_SCREEN_PATH}", bridged.url);
    let input_url = format!("{}{SESSION_INPUT_PATH}", bridged.url);

    assert_eq!(
        bridged
            .client
            .get(&screen_url)
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    let screen: SessionScreen = bridged
        .client
        .get(&screen_url)
        .header("x-agentacle-token", GATEWAY_TOKEN)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(screen.lines, ["> ready"]);
    assert_eq!(screen.revision, 3);

    let send = |body: Value| {
        let request = bridged
            .client
            .post(&input_url)
            .header("x-agentacle-token", GATEWAY_TOKEN)
            .json(&body);
        async move { request.send().await.unwrap().status() }
    };
    assert_eq!(
        send(json!({"text":"run the tests","submit":true})).await,
        204
    );
    assert_eq!(send(json!({})).await, 400);
    assert_eq!(send(json!({"text":"closed"})).await, 409);
    assert_eq!(send(json!({"text":"x".repeat(20_000)})).await, 413);

    let sent = session.sent.lock().unwrap();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].text.as_deref(), Some("run the tests"));
    assert!(sent[0].submit);
}
