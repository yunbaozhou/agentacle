//! Session control routes: type into the agent session this gateway fronts
//! and read back what its terminal shows. Only mounted when the host supplies
//! a [`SessionControl`] (the `agt` terminal bridge); behind the same guard as
//! every other route, so the per-session token is required.

use std::sync::Arc;

use agentacle_core::session_link::{SessionInput, SessionScreen};
use axum::{extract::State, http::StatusCode, response::IntoResponse, Json};

#[async_trait::async_trait]
pub trait SessionControl: Send + Sync {
    /// Type `input` into the session's terminal.
    async fn send(&self, input: SessionInput) -> Result<(), String>;
    /// The terminal's current visible text.
    fn screen(&self) -> SessionScreen;
}

pub(crate) async fn handle_input(
    State(control): State<Arc<dyn SessionControl>>,
    Json(input): Json<SessionInput>,
) -> axum::response::Response {
    if input.is_empty() {
        return crate::error_response(StatusCode::BAD_REQUEST, "nothing to send");
    }
    if !input.within_limits() {
        return crate::error_response(StatusCode::PAYLOAD_TOO_LARGE, "message is too long");
    }
    match control.send(input).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(message) => crate::error_response(StatusCode::CONFLICT, &message),
    }
}

pub(crate) async fn handle_screen(
    State(control): State<Arc<dyn SessionControl>>,
) -> Json<SessionScreen> {
    Json(control.screen())
}
