//! Lifecycle hook and monitor-status ingest endpoints. Payloads are reduced
//! to content-free events before they leave this module.

use super::*;

#[derive(Debug, serde::Deserialize)]
pub(crate) struct ClaudeHookInput {
    #[serde(default)]
    pub(crate) hook_event_name: String,
    #[serde(default)]
    pub(crate) session_id: String,
    #[serde(default)]
    pub(crate) cwd: String,
    pub(crate) tool_name: Option<String>,
    pub(crate) notification_type: Option<String>,
}

pub(crate) async fn handle_claude_hook(
    State(state): State<GatewayState>,
    Json(input): Json<ClaudeHookInput>,
) -> StatusCode {
    let Some(sink) = state.claude_hook_sink.as_ref() else {
        return StatusCode::NO_CONTENT;
    };
    if input.hook_event_name.is_empty() || input.session_id.is_empty() || input.cwd.is_empty() {
        return StatusCode::BAD_REQUEST;
    }
    let event = ClaudeHookEvent {
        event_name: input.hook_event_name,
        session_id: input.session_id,
        cwd: input.cwd,
        tool_name: input.tool_name,
        notification_type: input.notification_type,
    };
    if let Ok(mut projects) = state.claude_projects.lock() {
        projects.observe(&event);
    }
    sink.record(event).await;
    StatusCode::NO_CONTENT
}

#[derive(Debug, serde::Deserialize)]
pub(crate) struct CodexHookInput {
    #[serde(default)]
    pub(crate) hook_event_name: String,
    #[serde(default)]
    pub(crate) session_id: String,
    #[serde(default)]
    pub(crate) cwd: String,
    pub(crate) tool_name: Option<String>,
}

pub(crate) async fn handle_codex_hook(
    State(state): State<GatewayState>,
    Json(input): Json<CodexHookInput>,
) -> StatusCode {
    let Some(sink) = state.codex_hook_sink.as_ref() else {
        return StatusCode::NO_CONTENT;
    };
    if input.hook_event_name.is_empty() || input.session_id.is_empty() || input.cwd.is_empty() {
        return StatusCode::BAD_REQUEST;
    }
    let event = CodexHookEvent {
        event_name: input.hook_event_name,
        session_id: input.session_id,
        cwd: input.cwd,
        tool_name: input.tool_name,
    };
    sink.record(event).await;
    StatusCode::NO_CONTENT
}
///
/// Agents that implement the Monitor Status Endpoint Protocol can push their
/// status to this endpoint instead of (or in addition to) being polled. The
/// payload is forwarded to the host's [`MonitorStatusSink`] for caching.
pub(crate) async fn handle_monitor_ingest(
    State(state): State<GatewayState>,
    Json(payload): Json<agentacle_core::monitor_protocol::MonitorStatusPayload>,
) -> StatusCode {
    let Some(sink) = state.monitor_status_sink.as_ref() else {
        return StatusCode::NO_CONTENT;
    };
    if payload.agent_id.is_empty() {
        return StatusCode::BAD_REQUEST;
    }
    sink.record(payload).await;
    StatusCode::NO_CONTENT
}
