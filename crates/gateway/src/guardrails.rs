//! Guardrails: a [`RequestPolicy`] that stops spending before it happens.
//!
//! Two independent checks, both off unless configured:
//!
//! - **Budget** — refuse new requests once today's token use (overall, or for
//!   the request's project) has reached its cap.
//! - **Loop guard** — refuse a request whose current turn keeps repeating
//!   the same tool calls and getting the same results back.
//!
//! The gateway sits in the request path, so unlike a monitor these can act.
//! They only ever *refuse*: nothing is rewritten, and a refusal is logged.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use agentacle_core::options::Guardrails;
use chrono::{DateTime, Local, TimeZone, Utc};
use serde_json::Value;

use crate::policy::{PolicyDecision, PolicyRequest, RequestPolicy};

/// Where the budget check learns what has been used. Implemented by the
/// host against its request log.
pub trait UsageSource: Send + Sync {
    /// Tokens used since `since`, overall (`None`) or for one project.
    fn tokens_since(&self, since: DateTime<Utc>, project_id: Option<&str>) -> Option<i64>;
}

/// How long a usage figure is reused. Agents fire requests in bursts; the
/// budget does not need to be exact to the request.
const USAGE_CACHE: Duration = Duration::from_secs(5);

struct CachedUsage {
    at: Instant,
    project_id: Option<String>,
    tokens: i64,
}

/// How long limits loaded through [`GuardrailPolicy::live`] are reused.
const LIMITS_CACHE: Duration = Duration::from_secs(3);

type LimitsLoader = Box<dyn Fn() -> Guardrails + Send + Sync>;

enum Limits {
    Fixed(Guardrails),
    /// Re-read from the host's settings, so changing a limit applies to
    /// sessions that are already running.
    Live {
        load: LimitsLoader,
        cached: Mutex<Option<(Instant, Guardrails)>>,
    },
}

pub struct GuardrailPolicy<U> {
    limits: Limits,
    usage: U,
    cache: Mutex<Vec<CachedUsage>>,
}

impl<U: UsageSource> GuardrailPolicy<U> {
    pub fn new(limits: Guardrails, usage: U) -> Self {
        Self {
            limits: Limits::Fixed(limits),
            usage,
            cache: Mutex::new(Vec::new()),
        }
    }

    /// Like [`new`](Self::new), but the limits are whatever `load` currently
    /// returns (checked at most every few seconds).
    pub fn live(load: impl Fn() -> Guardrails + Send + Sync + 'static, usage: U) -> Self {
        Self {
            limits: Limits::Live {
                load: Box::new(load),
                cached: Mutex::new(None),
            },
            usage,
            cache: Mutex::new(Vec::new()),
        }
    }

    fn limits(&self) -> Guardrails {
        match &self.limits {
            Limits::Fixed(limits) => limits.clone(),
            Limits::Live { load, cached } => {
                let Ok(mut cached) = cached.lock() else {
                    return load();
                };
                match cached.as_ref() {
                    Some((at, limits)) if at.elapsed() < LIMITS_CACHE => limits.clone(),
                    _ => {
                        let limits = load();
                        *cached = Some((Instant::now(), limits.clone()));
                        limits
                    }
                }
            }
        }
    }

    fn used_today(&self, project_id: Option<&str>) -> Option<i64> {
        let mut cache = self.cache.lock().ok()?;
        cache.retain(|entry| entry.at.elapsed() < USAGE_CACHE);
        if let Some(entry) = cache
            .iter()
            .find(|entry| entry.project_id.as_deref() == project_id)
        {
            return Some(entry.tokens);
        }
        let tokens = self.usage.tokens_since(start_of_local_day(), project_id)?;
        cache.push(CachedUsage {
            at: Instant::now(),
            project_id: project_id.map(str::to_string),
            tokens,
        });
        Some(tokens)
    }

    fn over_budget(&self, limits: &Guardrails, project_id: Option<&str>) -> Option<String> {
        if let Some(cap) = limits.daily_token_budget {
            // If usage cannot be read the request is allowed: a broken log
            // must not lock the user out of their own agent.
            if let Some(used) = self.used_today(None) {
                if used >= cap as i64 {
                    return Some(format!(
                        "Agentacle guardrail: today's token budget is used up ({} of {}). \
                         Raise or clear the daily budget in Agentacle › Settings › Guardrails to continue.",
                        group_digits(used),
                        group_digits(cap as i64)
                    ));
                }
            }
        }
        if let (Some(cap), Some(project_id)) = (limits.project_daily_token_budget, project_id) {
            if let Some(used) = self.used_today(Some(project_id)) {
                if used >= cap as i64 {
                    return Some(format!(
                        "Agentacle guardrail: this project's token budget for today is used up ({} of {}). \
                         Raise or clear the per-project budget in Agentacle › Settings › Guardrails to continue.",
                        group_digits(used),
                        group_digits(cap as i64)
                    ));
                }
            }
        }
        None
    }
}

#[async_trait::async_trait]
impl<U: UsageSource> RequestPolicy for GuardrailPolicy<U> {
    async fn admit(&self, request: PolicyRequest<'_>) -> PolicyDecision {
        let limits = self.limits();
        if !limits.is_active() {
            return PolicyDecision::Allow;
        }
        if let Some(message) = self.over_budget(&limits, request.project_id) {
            return PolicyDecision::deny(message);
        }
        if limits.loop_guard {
            let threshold = limits.effective_loop_threshold();
            if let Some(repeats) = repeated_tool_steps(request.body, threshold) {
                return PolicyDecision::deny(format!(
                    "Agentacle guardrail: the agent repeated the same tool step {repeats} times in a row \
                     with identical results, so this turn was stopped. Send a new message to redirect it, \
                     or turn off the loop guard in Agentacle › Settings › Guardrails."
                ));
            }
        }
        PolicyDecision::Allow
    }
}

fn start_of_local_day() -> DateTime<Utc> {
    let now = Local::now();
    now.date_naive()
        .and_hms_opt(0, 0, 0)
        .and_then(|midnight| Local.from_local_datetime(&midnight).earliest())
        .map(|midnight| midnight.with_timezone(&Utc))
        // A day with no local midnight (DST edge): fall back to 24h ago.
        .unwrap_or_else(|| now.with_timezone(&Utc) - chrono::Duration::hours(24))
}

fn group_digits(value: i64) -> String {
    let digits = value.abs().to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    if value < 0 {
        out.insert(0, '-');
    }
    out
}

// ── Loop detection ──────────────────────────────────────────────────────

/// One tool step of the current turn: what was called and what came back.
/// Compared as canonical JSON text, so the content itself is never stored.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ToolStep {
    call: String,
    result: Option<String>,
}

/// If the current turn ends in a block of tool steps repeated at least
/// `threshold` times, return how many times it repeated.
///
/// Only the current turn counts (everything after the user's last real
/// message), so a new message from the user always clears a tripped guard.
/// Results must match as well as calls: polling a build that keeps printing
/// new output is progress, not a loop.
pub fn repeated_tool_steps(body: &Value, threshold: usize) -> Option<usize> {
    let steps = current_turn_tool_steps(body);
    // Period 1 catches "same call again"; 2 and 3 catch short cycles such as
    // edit → test → edit → test with identical outcomes.
    (1..=3).find_map(|period| {
        let repeats = trailing_repeats(&steps, period);
        (repeats >= threshold).then_some(repeats)
    })
}

/// How many times the last `period` steps repeat back-to-back at the end.
fn trailing_repeats(steps: &[ToolStep], period: usize) -> usize {
    if period == 0 || steps.len() < period {
        return 0;
    }
    let pattern = &steps[steps.len() - period..];
    // Every step in the pattern must have come back with a result; a call
    // still in flight is not evidence of anything.
    if pattern.iter().any(|step| step.result.is_none()) {
        return 0;
    }
    steps
        .rchunks_exact(period)
        .take_while(|chunk| *chunk == pattern)
        .count()
}

fn current_turn_tool_steps(body: &Value) -> Vec<ToolStep> {
    let mut steps: Vec<(Option<String>, ToolStep)> = Vec::new();
    let call =
        |steps: &mut Vec<(Option<String>, ToolStep)>, id: Option<&str>, signature: String| {
            steps.push((
                id.map(str::to_string),
                ToolStep {
                    call: signature,
                    result: None,
                },
            ));
        };
    let result =
        |steps: &mut Vec<(Option<String>, ToolStep)>, id: Option<&str>, content: &Value| {
            let slot = match id {
                Some(id) => steps
                    .iter_mut()
                    .rev()
                    .find(|(step_id, _)| step_id.as_deref() == Some(id)),
                // No id (Gemini): results answer calls in order.
                None => steps.iter_mut().find(|(_, step)| step.result.is_none()),
            };
            if let Some((_, step)) = slot {
                step.result = Some(content.to_string());
            }
        };

    // Anthropic Messages and OpenAI Chat Completions.
    for message in body
        .get("messages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let role = message.get("role").and_then(Value::as_str).unwrap_or("");
        let content = message.get("content");
        match role {
            "user" => {
                let blocks = content.and_then(Value::as_array);
                let tool_results: Vec<&Value> = blocks
                    .into_iter()
                    .flatten()
                    .filter(|block| block["type"] == "tool_result")
                    .collect();
                if tool_results.is_empty() {
                    // A real message from the user starts a new turn.
                    steps.clear();
                }
                for block in tool_results {
                    result(
                        &mut steps,
                        block.get("tool_use_id").and_then(Value::as_str),
                        &block["content"],
                    );
                }
            }
            "assistant" => {
                for block in content.and_then(Value::as_array).into_iter().flatten() {
                    if block["type"] == "tool_use" {
                        call(
                            &mut steps,
                            block.get("id").and_then(Value::as_str),
                            format!("{}:{}", block["name"], block["input"]),
                        );
                    }
                }
                for tool_call in message
                    .get("tool_calls")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    call(
                        &mut steps,
                        tool_call.get("id").and_then(Value::as_str),
                        format!(
                            "{}:{}",
                            tool_call["function"]["name"], tool_call["function"]["arguments"]
                        ),
                    );
                }
            }
            "tool" => result(
                &mut steps,
                message.get("tool_call_id").and_then(Value::as_str),
                content.unwrap_or(&Value::Null),
            ),
            _ => {}
        }
    }

    // OpenAI Responses API.
    for item in body
        .get("input")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        match item.get("type").and_then(Value::as_str) {
            Some("function_call") => call(
                &mut steps,
                item.get("call_id").and_then(Value::as_str),
                format!("{}:{}", item["name"], item["arguments"]),
            ),
            Some("function_call_output") => result(
                &mut steps,
                item.get("call_id").and_then(Value::as_str),
                &item["output"],
            ),
            _ if item["role"] == "user" => steps.clear(),
            _ => {}
        }
    }

    // Gemini GenerateContent.
    for content in body
        .get("contents")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let parts: Vec<&Value> = content
            .get("parts")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .collect();
        let is_user = content["role"] == "user";
        if is_user
            && !parts
                .iter()
                .any(|part| part.get("functionResponse").is_some())
        {
            steps.clear();
        }
        for part in parts {
            if let Some(function_call) = part.get("functionCall") {
                call(
                    &mut steps,
                    None,
                    format!("{}:{}", function_call["name"], function_call["args"]),
                );
            }
            if let Some(response) = part.get("functionResponse") {
                result(&mut steps, None, &response["response"]);
            }
        }
    }

    steps.into_iter().map(|(_, step)| step).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn anthropic_turn(steps: &[(&str, &str)]) -> Value {
        let mut messages = vec![json!({"role": "user", "content": "make the build pass"})];
        for (index, (command, output)) in steps.iter().enumerate() {
            let id = format!("call-{index}");
            messages.push(json!({"role": "assistant", "content": [
                {"type": "text", "text": "trying again"},
                {"type": "tool_use", "id": id, "name": "Bash", "input": {"command": command}}
            ]}));
            messages.push(json!({"role": "user", "content": [
                {"type": "tool_result", "tool_use_id": id, "content": output}
            ]}));
        }
        json!({ "messages": messages })
    }

    #[test]
    fn identical_steps_with_identical_results_trip_the_guard() {
        let stuck = anthropic_turn(&[("cargo build", "error[E0425]"); 6]);
        assert_eq!(repeated_tool_steps(&stuck, 5), Some(6));
        assert_eq!(repeated_tool_steps(&stuck, 7), None);
    }

    #[test]
    fn polling_that_makes_progress_is_not_a_loop() {
        let outputs = ["10%", "35%", "60%", "85%", "100%", "done"];
        let steps: Vec<(&str, &str)> = outputs.iter().map(|out| ("check build", *out)).collect();
        assert_eq!(repeated_tool_steps(&anthropic_turn(&steps), 5), None);
    }

    #[test]
    fn a_short_cycle_is_detected() {
        let cycle = [("edit lib.rs", "ok"), ("cargo test", "1 failed")];
        let steps: Vec<(&str, &str)> = cycle.iter().copied().cycle().take(8).collect();
        assert_eq!(repeated_tool_steps(&anthropic_turn(&steps), 4), Some(4));
    }

    #[test]
    fn a_new_user_message_clears_a_tripped_guard() {
        let mut stuck = anthropic_turn(&[("cargo build", "error"); 6]);
        assert!(repeated_tool_steps(&stuck, 5).is_some());
        stuck["messages"]
            .as_array_mut()
            .unwrap()
            .push(json!({"role": "user", "content": "stop, read the error first"}));
        assert_eq!(repeated_tool_steps(&stuck, 5), None);
    }

    #[test]
    fn an_unanswered_call_is_not_counted_as_a_repeat() {
        let mut body = anthropic_turn(&[("cargo build", "error"); 5]);
        body["messages"].as_array_mut().unwrap().push(json!({"role": "assistant", "content": [
            {"type": "tool_use", "id": "pending", "name": "Bash", "input": {"command": "cargo build"}}
        ]}));
        assert_eq!(repeated_tool_steps(&body, 5), None);
    }

    #[test]
    fn the_other_wire_formats_are_understood() {
        let chat = json!({"messages": [
            {"role": "user", "content": "go"},
            {"role": "assistant", "tool_calls": [{"id": "a", "function": {"name": "sh", "arguments": "{\"c\":\"ls\"}"}}]},
            {"role": "tool", "tool_call_id": "a", "content": "x"},
            {"role": "assistant", "tool_calls": [{"id": "b", "function": {"name": "sh", "arguments": "{\"c\":\"ls\"}"}}]},
            {"role": "tool", "tool_call_id": "b", "content": "x"},
            {"role": "assistant", "tool_calls": [{"id": "c", "function": {"name": "sh", "arguments": "{\"c\":\"ls\"}"}}]},
            {"role": "tool", "tool_call_id": "c", "content": "x"}
        ]});
        assert_eq!(repeated_tool_steps(&chat, 3), Some(3));

        let responses = json!({"input": [
            {"role": "user", "content": "go"},
            {"type": "function_call", "call_id": "a", "name": "sh", "arguments": "ls"},
            {"type": "function_call_output", "call_id": "a", "output": "x"},
            {"type": "function_call", "call_id": "b", "name": "sh", "arguments": "ls"},
            {"type": "function_call_output", "call_id": "b", "output": "x"},
            {"type": "function_call", "call_id": "c", "name": "sh", "arguments": "ls"},
            {"type": "function_call_output", "call_id": "c", "output": "x"}
        ]});
        assert_eq!(repeated_tool_steps(&responses, 3), Some(3));

        let gemini_step = |_: usize| {
            [
                json!({"role": "model", "parts": [{"functionCall": {"name": "sh", "args": {"c": "ls"}}}]}),
                json!({"role": "user", "parts": [{"functionResponse": {"name": "sh", "response": {"out": "x"}}}]}),
            ]
        };
        let mut contents = vec![json!({"role": "user", "parts": [{"text": "go"}]})];
        contents.extend((0..3).flat_map(gemini_step));
        assert_eq!(
            repeated_tool_steps(&json!({ "contents": contents }), 3),
            Some(3)
        );
    }

    struct FixedUsage {
        overall: i64,
        project: i64,
    }

    impl UsageSource for FixedUsage {
        fn tokens_since(&self, _since: DateTime<Utc>, project_id: Option<&str>) -> Option<i64> {
            Some(if project_id.is_some() {
                self.project
            } else {
                self.overall
            })
        }
    }

    struct BrokenUsage;

    impl UsageSource for BrokenUsage {
        fn tokens_since(&self, _since: DateTime<Utc>, _project_id: Option<&str>) -> Option<i64> {
            None
        }
    }

    fn request<'a>(body: &'a Value, project_id: Option<&'a str>) -> PolicyRequest<'a> {
        PolicyRequest {
            agent_id: "claude",
            project_id,
            model: None,
            body,
        }
    }

    #[tokio::test]
    async fn budgets_refuse_once_reached_and_say_how_to_continue() {
        let body = json!({});
        let limits = Guardrails {
            daily_token_budget: Some(1_000_000),
            project_daily_token_budget: Some(200_000),
            ..Default::default()
        };

        let under = GuardrailPolicy::new(
            limits.clone(),
            FixedUsage {
                overall: 999_999,
                project: 10,
            },
        );
        assert_eq!(
            under.admit(request(&body, Some("/work/app"))).await,
            PolicyDecision::Allow
        );

        let project_over = GuardrailPolicy::new(
            limits.clone(),
            FixedUsage {
                overall: 500_000,
                project: 200_000,
            },
        );
        let PolicyDecision::Deny { status, message } =
            project_over.admit(request(&body, Some("/work/app"))).await
        else {
            panic!("the project budget must refuse");
        };
        // Not 429: an agent would retry that and loop on the guardrail itself.
        assert_eq!(status, axum::http::StatusCode::BAD_REQUEST);
        assert!(message.contains("200,000") && message.contains("Settings"));
        // A request with no project is only subject to the overall budget.
        assert_eq!(
            project_over.admit(request(&body, None)).await,
            PolicyDecision::Allow
        );

        let overall_over = GuardrailPolicy::new(
            limits.clone(),
            FixedUsage {
                overall: 1_000_000,
                project: 0,
            },
        );
        assert!(matches!(
            overall_over.admit(request(&body, None)).await,
            PolicyDecision::Deny { .. }
        ));

        // An unreadable log never locks the user out.
        let broken = GuardrailPolicy::new(limits, BrokenUsage);
        assert_eq!(
            broken.admit(request(&body, Some("/work/app"))).await,
            PolicyDecision::Allow
        );
    }

    #[tokio::test]
    async fn the_loop_guard_only_runs_when_enabled() {
        let stuck = anthropic_turn(&[("cargo build", "error"); 12]);
        let off = GuardrailPolicy::new(Guardrails::default(), BrokenUsage);
        assert_eq!(
            off.admit(request(&stuck, None)).await,
            PolicyDecision::Allow
        );

        let on = GuardrailPolicy::new(
            Guardrails {
                loop_guard: true,
                ..Default::default()
            },
            BrokenUsage,
        );
        let PolicyDecision::Deny { message, .. } = on.admit(request(&stuck, None)).await else {
            panic!("the loop guard must refuse");
        };
        assert!(message.contains("12 times"));
    }

    #[tokio::test]
    async fn live_limits_apply_to_a_running_session() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        let enabled = Arc::new(AtomicBool::new(false));
        let flag = enabled.clone();
        let policy = GuardrailPolicy::live(
            move || Guardrails {
                daily_token_budget: flag.load(Ordering::Relaxed).then_some(1),
                ..Default::default()
            },
            FixedUsage {
                overall: 5,
                project: 0,
            },
        );
        let body = json!({});
        assert_eq!(
            policy.admit(request(&body, None)).await,
            PolicyDecision::Allow
        );

        enabled.store(true, Ordering::Relaxed);
        // Force the cached limits to expire instead of sleeping.
        if let Limits::Live { cached, .. } = &policy.limits {
            *cached.lock().unwrap() = None;
        }
        assert!(matches!(
            policy.admit(request(&body, None)).await,
            PolicyDecision::Deny { .. }
        ));
    }

    #[test]
    fn digits_are_grouped_for_reading() {
        assert_eq!(group_digits(0), "0");
        assert_eq!(group_digits(999), "999");
        assert_eq!(group_digits(1_000), "1,000");
        assert_eq!(group_digits(12_345_678), "12,345,678");
    }
}
