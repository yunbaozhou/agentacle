//! Monitor Status Endpoint Protocol (MSEP) — types shared across the codebase.
//!
//! Any AI agent platform that exposes a GET endpoint returning a
//! [`MonitorStatusPayload`] can be monitored by the Agentacle traffic-light
//! widget without writing a platform-specific adapter.
//!
//! Protocol version: **1.0**

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Current protocol version. Incremented when breaking changes are made to the
/// payload shape or semantics.
pub const PROTOCOL_VERSION: &str = "1.0";

/// Semantic health color — mirrors the existing monitor widget palette.
///
/// The agent decides the mapping from its internal states to these colors;
/// Agentacle renders them as-is without reinterpretation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MonitorHealth {
    /// Agent is actively executing a task.
    Blue,
    /// Agent is waiting for user input or permission.
    Amber,
    /// Last task completed successfully.
    Green,
    /// Agent encountered an error (auth, rate-limit, provider, etc.).
    Red,
    /// Agent is inactive, idle, or cancelled.
    Gray,
}

impl MonitorHealth {
    /// Severity ordering for aggregation — higher = more urgent.
    pub fn severity(self) -> u8 {
        match self {
            Self::Gray => 0,
            Self::Green => 1,
            Self::Blue => 2,
            Self::Amber => 3,
            Self::Red => 4,
        }
    }

    /// Return the more severe of two health values.
    pub fn worst(self, other: Self) -> Self {
        if self.severity() >= other.severity() {
            self
        } else {
            other
        }
    }

    /// Convert to the string representation used in JSON and the UI.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Blue => "blue",
            Self::Amber => "amber",
            Self::Green => "green",
            Self::Red => "red",
            Self::Gray => "gray",
        }
    }

    /// Parse from the string representation. Returns `Gray` for unknown values.
    pub fn from_str_loose(value: &str) -> Self {
        match value {
            "blue" => Self::Blue,
            "amber" => Self::Amber,
            "green" => Self::Green,
            "red" => Self::Red,
            _ => Self::Gray,
        }
    }
}

/// Top-level payload returned by an agent's status endpoint or pushed to the
/// Gateway's ingest endpoint.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorStatusPayload {
    /// Protocol version (e.g. `"1.0"`).
    #[serde(default = "default_protocol_version")]
    pub protocol_version: String,

    /// Unique identifier for the agent platform (e.g. `"openclaw"`).
    pub agent_id: String,

    /// Overall health color.
    pub health: MonitorHealth,

    /// Human-readable phase description (e.g. `"running"`, `"waiting_for_input"`).
    pub phase: String,

    /// Optional per-project breakdown. Simple agents may omit this.
    #[serde(default)]
    pub projects: Option<Vec<MonitorProjectPayload>>,

    /// When this status was computed.
    pub checked_at: DateTime<Utc>,
}

fn default_protocol_version() -> String {
    PROTOCOL_VERSION.to_string()
}

/// Per-project status within a [`MonitorStatusPayload`].
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorProjectPayload {
    /// Project identifier (typically the working directory or git root).
    pub project_id: String,

    /// Human-readable project name.
    pub name: String,

    /// Health color for this specific project.
    pub health: MonitorHealth,

    /// Phase description for this project.
    pub phase: String,

    /// Number of active sessions for this project.
    #[serde(default)]
    pub session_count: Option<u32>,

    /// Last activity timestamp for this project.
    #[serde(default)]
    pub last_activity_at: Option<DateTime<Utc>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn health_severity_ordering() {
        assert!(MonitorHealth::Red.severity() > MonitorHealth::Amber.severity());
        assert!(MonitorHealth::Amber.severity() > MonitorHealth::Blue.severity());
        assert!(MonitorHealth::Blue.severity() > MonitorHealth::Green.severity());
        assert!(MonitorHealth::Green.severity() > MonitorHealth::Gray.severity());
    }

    #[test]
    fn worst_health_wins() {
        assert_eq!(
            MonitorHealth::Blue.worst(MonitorHealth::Red),
            MonitorHealth::Red
        );
        assert_eq!(
            MonitorHealth::Red.worst(MonitorHealth::Blue),
            MonitorHealth::Red
        );
        assert_eq!(
            MonitorHealth::Green.worst(MonitorHealth::Green),
            MonitorHealth::Green
        );
    }

    #[test]
    fn roundtrip_serialization() {
        let payload = MonitorStatusPayload {
            protocol_version: "1.0".into(),
            agent_id: "openclaw".into(),
            health: MonitorHealth::Blue,
            phase: "running".into(),
            projects: Some(vec![MonitorProjectPayload {
                project_id: "my-project".into(),
                name: "My Project".into(),
                health: MonitorHealth::Blue,
                phase: "running".into(),
                session_count: Some(2),
                last_activity_at: Some(Utc::now()),
            }]),
            checked_at: Utc::now(),
        };
        let json = serde_json::to_string(&payload).unwrap();
        let deserialized: MonitorStatusPayload = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.agent_id, "openclaw");
        assert_eq!(deserialized.health, MonitorHealth::Blue);
        assert_eq!(deserialized.projects.as_ref().unwrap().len(), 1);
    }

    #[test]
    fn parses_minimal_payload() {
        let json = r#"{"agentId":"test","health":"green","phase":"completed","checkedAt":"2026-07-27T10:00:00Z"}"#;
        let payload: MonitorStatusPayload = serde_json::from_str(json).unwrap();
        assert_eq!(payload.protocol_version, "1.0");
        assert_eq!(payload.health, MonitorHealth::Green);
        assert!(payload.projects.is_none());
    }
}
