//! Request policy: the one place a host can refuse a request before it is
//! sent upstream (budget caps, runaway-loop breakers). The gateway owns the
//! hook; the host owns the rules, because only the host knows the store.

use axum::http::StatusCode;
use serde_json::Value;

/// What a policy may look at. Deliberately the parsed request the gateway
/// already holds, never anything it would have to persist.
#[derive(Debug, Clone, Copy)]
pub struct PolicyRequest<'a> {
    pub agent_id: &'a str,
    pub project_id: Option<&'a str>,
    pub model: Option<&'a str>,
    pub body: &'a Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyDecision {
    Allow,
    /// Refuse the request. `message` is shown to the user by the agent, so it
    /// should say what tripped and how to lift it.
    Deny {
        status: StatusCode,
        message: String,
    },
}

impl PolicyDecision {
    pub fn deny(message: impl Into<String>) -> Self {
        // 400 rather than 429: agents retry rate-limit responses, which would
        // turn a tripped guardrail into exactly the loop it is meant to stop.
        PolicyDecision::Deny {
            status: StatusCode::BAD_REQUEST,
            message: message.into(),
        }
    }
}

#[async_trait::async_trait]
pub trait RequestPolicy: Send + Sync {
    async fn admit(&self, request: PolicyRequest<'_>) -> PolicyDecision;
}
