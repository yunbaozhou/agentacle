//! Always-on-top runtime monitor widget.
//!
//! The widget reports normalized, content-free lifecycle events discovered from
//! local agent sessions plus recent Gateway failures. Historical sessions do
//! not participate in the live status light.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use std::time::Instant;

use agentacle_core::{
    discover_local_sessions, find_project_root, AgentSessionActivity, AgentSessionState,
    LocalSession, ProviderStore, RequestLog,
};
use agentacle_gateway::{ClaudeHookEvent, CodexHookEvent};
use chrono::{DateTime, Utc};
use serde::Serialize;
use tauri::{
    window::{Color, Monitor},
    AppHandle, LogicalSize, Manager, PhysicalPosition, PhysicalSize, WebviewUrl,
    WebviewWindowBuilder,
};

use crate::{gateway_integration, tray, v2};

mod status;
mod window;
pub use status::*;
pub use window::*;

pub const WINDOW_LABEL: &str = "monitor_widget";

const STANDARD_WIDTH: f64 = 340.0;
const STANDARD_HEIGHT: f64 = 356.0;
const STANDARD_MIN_HEIGHT: f64 = 272.0;
const STANDARD_MAX_HEIGHT: f64 = 640.0;
const STRIP_SHORT_SIDE: f64 = 64.0;
const STRIP_LAMP_SIZE: f64 = 48.0;
const STRIP_LAMP_GAP: f64 = 10.0;
const STRIP_STACK_PADDING: f64 = 10.0;
const STRIP_CHROME: f64 = 58.0;
const RUNNING_VISIBILITY_SECONDS: i64 = 5 * 60;
const WAITING_VISIBILITY_SECONDS: i64 = 60 * 60;
const RETRYING_VISIBILITY_SECONDS: i64 = 5 * 60;
const COMPLETED_VISIBILITY_SECONDS: i64 = 60 * 60;
const ERROR_VISIBILITY_SECONDS: i64 = 10 * 60;
const CANCELLED_VISIBILITY_SECONDS: i64 = 15;
const COMPLETED_ATTENTION_DURATION: Duration = Duration::from_secs(10);
// Errors keep flashing for their entire visible lifetime. A later running or
// waiting state clears the alert immediately in `apply_attention_windows`.
const ERROR_ATTENTION_DURATION: Duration = Duration::from_secs(ERROR_VISIBILITY_SECONDS as u64);
const CANCELLED_ATTENTION_DURATION: Duration = Duration::from_secs(8);
const MAX_PROJECTS_PER_AGENT: usize = 3;
const SNAP_DISTANCE_LOGICAL: f64 = 28.0;
/// Small movement needed before a snapped widget is treated as an intentional
/// pull away from the edge. Keeping this tiny makes edge strips feel movable
/// while still ignoring one-pixel move noise from `set_position`.
const SNAP_DRAG_RELEASE_DISTANCE_LOGICAL: f64 = 3.0;
const SNAP_RESTICK_DISTANCE_LOGICAL: f64 = 1.0;
const MONITORED_AGENT_IDS: [&str; 6] = [
    "claude",
    "codex",
    "workbuddy",
    "deepseek-harness",
    "deepseek",
    "codebuddy",
];

fn compute_strip_long_side(agent_count: usize) -> f64 {
    let count = agent_count.max(1) as f64;
    STRIP_CHROME
        + 2.0 * STRIP_STACK_PADDING
        + count * STRIP_LAMP_SIZE
        + (count - 1.0) * STRIP_LAMP_GAP
}

fn cached_agent_count() -> usize {
    AGENT_COUNT_CACHE.load(Ordering::Relaxed) as usize
}

static POSITION_SAVE_GENERATION: AtomicU64 = AtomicU64::new(0);
static HEIGHT_SAVE_GENERATION: AtomicU64 = AtomicU64::new(0);
static AGENT_COUNT_CACHE: AtomicU64 = AtomicU64::new(2);
/// Tracks which edge the widget is currently "stuck" to, using a sentinel
/// encoding: 0 = none, 1 = Left, 2 = Right, 3 = Top, 4 = Bottom.
static STICKY_EDGE: AtomicU64 = AtomicU64::new(0);
/// Ignores the edge a strip just transferred away from until it no longer
/// touches that edge. This prevents resize-generated move events at a corner
/// from immediately rotating the strip back.
static TRANSFERRED_FROM_EDGE: AtomicU64 = AtomicU64::new(0);
/// Temporarily ignores the edge the user is pulling away from. Without this,
/// the normal snap threshold immediately pulls the strip back and fights the
/// OS drag loop.
static SUPPRESSED_SNAP_EDGE: AtomicU64 = AtomicU64::new(0);
static SESSION_ACTIVITY_CACHE: OnceLock<Mutex<Option<(Instant, Vec<LocalSession>)>>> =
    OnceLock::new();
const SESSION_ACTIVITY_CACHE_TTL: Duration = Duration::from_secs(30);
static CLAUDE_HOOK_ACTIVITY: OnceLock<Mutex<HashMap<String, AgentSessionActivity>>> =
    OnceLock::new();
static CODEX_HOOK_ACTIVITY: OnceLock<Mutex<HashMap<String, AgentSessionActivity>>> =
    OnceLock::new();
/// Monotonically increasing counters bumped on each conversation-turn
/// boundary (UserPromptSubmit / SessionStart) so the attention tracker
/// can distinguish "same old error" from "new error, new turn".
static CLAUDE_HOOK_GENERATION: AtomicU64 = AtomicU64::new(0);
static CODEX_HOOK_GENERATION: AtomicU64 = AtomicU64::new(0);
static ATTENTION_TRACKER: OnceLock<Mutex<HashMap<String, TrackedProjectState>>> = OnceLock::new();

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workbench_separates_sibling_threads_and_checks_local_evidence() {
        use crate::workbench::SessionAction;
        use std::fs;
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("repo");
        let cwd = project.join("nested");
        fs::create_dir_all(&cwd).unwrap();
        fs::create_dir_all(project.join(".git")).unwrap();
        let dir = temp.path().join(".codex/sessions");
        fs::create_dir_all(&dir).unwrap();
        let desktop = "019ea111-1111-7111-8111-111111111111";
        let cli = "019ea111-1111-7111-8111-111111111112";
        for (id, source) in [(desktop, "vscode"), (cli, "cli")] {
            let meta = serde_json::json!({
                "type": "session_meta",
                "payload": {"cwd": cwd, "id": id, "source": source}
            });
            fs::write(dir.join(format!("{id}.jsonl")), meta.to_string()).unwrap();
        }
        let local = discover_local_sessions(temp.path());
        let now = Utc::now();
        let mut events: Vec<_> = local.iter().map(|s| s.activity.clone()).collect();
        for event in &mut events {
            event.state = AgentSessionState::Completed;
            event.last_activity_at = now - chrono::Duration::seconds(5);
        }
        let mut hook = events
            .iter()
            .find(|s| s.session_id == desktop)
            .unwrap()
            .clone();
        hook.state = AgentSessionState::WaitingPermission;
        hook.last_activity_at = now;
        #[cfg(windows)]
        {
            hook.project_path = std::path::PathBuf::from(
                hook.project_path
                    .to_string_lossy()
                    .replace('\\', "/")
                    .to_uppercase(),
            );
        }
        events.push(hook.clone());
        hook.agent_id = "claude".into();
        events.push(hook);

        let rows = workbench_sessions("codex", &events, &local, &[], now);
        assert_eq!(rows.len(), 2);
        let thread = rows.iter().find(|r| r.session_id == desktop).unwrap();
        assert_eq!(thread.action, SessionAction::OpenThread);
        assert_eq!(
            thread.thread_url(),
            Some(format!("codex://threads/{desktop}"))
        );
        assert_eq!(thread.health, "amber");
        assert_eq!(thread.phase, "waiting_for_permission");
        let other = rows.iter().find(|r| r.session_id == cli).unwrap();
        assert_eq!(other.health, "green");
        assert_eq!(other.project_id, thread.project_id);
        assert_eq!(other.local.as_ref().unwrap().1, cwd);
        #[cfg(windows)]
        assert_eq!(other.action, SessionAction::Resume);
        let wire = serde_json::to_value(thread).unwrap();
        assert_eq!(wire["action"], "openThread");
        assert_eq!(wire["sessionId"], desktop);
        assert!(wire.get("local").is_none());
        let claude = workbench_sessions("claude", &events, &local, &[], now);
        assert_eq!(claude.len(), 1);
        assert_eq!(claude[0].action, SessionAction::Unavailable);
    }

    #[test]
    fn workbench_titles_use_agent_scoped_metadata_and_ignore_sensitive_names() {
        use std::fs;
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path();
        let cwd = home.join("repo");
        fs::create_dir_all(&cwd).unwrap();
        for path in [
            ".workbuddy/projects/p",
            ".claude/projects/p",
            ".codex/sessions",
        ] {
            let dir = home.join(path);
            fs::create_dir_all(&dir).unwrap();
            let meta = serde_json::json!({"cwd":cwd,"sessionId":"shared"});
            let title = serde_json::json!({"type":"custom-title","sessionId":"shared","customTitle":"CLI title"});
            fs::write(dir.join("shared.jsonl"), format!("{meta}\n{title}\n")).unwrap();
        }
        let db = rusqlite::Connection::open(home.join(".workbuddy/workbuddy.db")).unwrap();
        db.execute_batch(
            "CREATE TABLE sessions(id TEXT, custom_title TEXT, title TEXT);
             INSERT INTO sessions VALUES('shared','Renamed','Generated');",
        )
        .unwrap();
        fs::write(home.join(".codex/session_index.jsonl"),
            "{\"id\":\"shared\",\"thread_name\":\"Old\"}\n{\"id\":\"shared\",\"thread_name\":\"Desktop title\"}\n"
        ).unwrap();
        let mut local = discover_local_sessions(home);
        crate::workbench::load_session_titles(home, &mut local);
        let title = |agent: &str| {
            local
                .iter()
                .find(|s| s.activity.agent_id == agent)
                .unwrap()
                .title
                .clone()
        };
        assert_eq!(title("codex").as_deref(), Some("Desktop title"));
        assert_eq!(title("claude").as_deref(), Some("CLI title"));
        assert_eq!(title("workbuddy").as_deref(), Some("Renamed"));
        db.execute("UPDATE sessions SET custom_title = 'Bearer example'", [])
            .unwrap();
        crate::workbench::load_session_titles(home, &mut local);
        let wb = local
            .iter()
            .find(|s| s.activity.agent_id == "workbuddy")
            .unwrap();
        assert!(wb.title.is_none());
        assert!(!home.join(".codex/state_5.sqlite").exists());
    }

    #[test]
    fn workbench_routes_each_workbuddy_chat_by_its_own_local_session() {
        use crate::workbench::SessionAction;
        use std::fs;

        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().join("repo");
        let dir = temp.path().join(".workbuddy/projects/repo");
        fs::create_dir_all(&cwd).unwrap();
        fs::create_dir_all(&dir).unwrap();
        let first = "019ea111-1111-7111-8111-111111111111";
        let second = "019ea111-1111-7111-8111-111111111112";
        for id in [first, second, "invalid"] {
            let meta = serde_json::json!({"cwd": cwd, "sessionId": id});
            fs::write(dir.join(format!("{id}.jsonl")), meta.to_string()).unwrap();
        }
        let local = discover_local_sessions(temp.path());
        let now = Utc::now();
        let mut events: Vec<_> = local.iter().map(|s| s.activity.clone()).collect();
        for event in &mut events {
            event.state = if event.session_id == first {
                AgentSessionState::WaitingInput
            } else {
                AgentSessionState::Completed
            };
            event.last_activity_at = now;
        }
        let rows = workbench_sessions("workbuddy", &events, &local, &[], now);
        assert_eq!(rows.len(), 3);
        for id in [first, second] {
            let row = rows.iter().find(|row| row.session_id == id).unwrap();
            assert_eq!(row.action, SessionAction::OpenThread);
            assert_eq!(row.thread_url(), Some(format!("workbuddy://chat/{id}")));
        }
        let invalid = rows.iter().find(|row| row.session_id == "invalid").unwrap();
        assert_eq!(invalid.action, SessionAction::Unavailable);
        assert_eq!(invalid.thread_url(), None);
        let unbound = workbench_sessions("workbuddy", &events, &[], &[], now);
        assert!(unbound.iter().all(|row| row.thread_url().is_none()));
    }

    #[test]
    fn workbench_does_not_resume_live_claude_prompts_or_invalid_ids() {
        use crate::workbench::SessionAction;
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().join("repo");
        let dir = temp.path().join(".claude/projects/repo");
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        for id in ["019ea111-1111-7111-8111-111111111111", "--continue"] {
            let meta = serde_json::json!({"cwd": cwd, "sessionId": id});
            std::fs::write(dir.join(format!("{id}.jsonl")), meta.to_string()).unwrap();
        }
        let local = discover_local_sessions(temp.path());
        let now = Utc::now();
        let mut events: Vec<_> = local.iter().map(|s| s.activity.clone()).collect();
        for event in &mut events {
            event.state = AgentSessionState::WaitingInput;
            event.last_activity_at = now;
        }
        let rows = workbench_sessions("claude", &events, &local, &[], now);
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|s| s.action == SessionAction::Unavailable));
        for event in &mut events {
            event.state = AgentSessionState::Completed;
        }
        let rows = workbench_sessions("claude", &events, &local, &[], now);
        for row in rows {
            let expected = if cfg!(windows) && row.session_id != "--continue" {
                SessionAction::Resume
            } else {
                SessionAction::Unavailable
            };
            assert_eq!(row.action, expected);
        }
    }

    /// Serializes tests that mutate the global ATTENTION_TRACKER.
    static ATTENTION_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn reset_attention_tracker_for_test() {
        if let Ok(mut tracked) = ATTENTION_TRACKER
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
        {
            tracked.clear();
        }
    }

    #[test]
    fn recent_auth_failure_is_red() {
        let status = classify_request_error(Some(401), 10).unwrap();
        assert_eq!(status.health, "red");
        assert_eq!(status.phase, "authentication_error");
    }

    #[test]
    fn rate_limit_without_explicit_retry_is_red() {
        let status = classify_request_error(Some(429), 10).unwrap();
        assert_eq!(status.health, "red");
        assert_eq!(status.phase, "rate_limited");
    }

    #[test]
    fn successful_gateway_request_has_no_artificial_running_delay() {
        let fresh = classify_request_status(Some(200), 1).unwrap();
        assert_eq!(fresh.health, "green");
        assert_eq!(fresh.phase, "completed");

        let completed = classify_request_status(Some(200), 10).unwrap();
        assert_eq!(completed.health, "green");
        assert_eq!(completed.phase, "completed");

        assert_eq!(
            classify_request_error(Some(500), ERROR_VISIBILITY_SECONDS + 1),
            None
        );
    }

    #[test]
    fn active_lifecycle_is_not_ended_by_an_individual_request_error() {
        let now = Utc::now();
        let running = (
            ClassifiedStatus {
                health: "blue",
                phase: "running_tool",
            },
            now,
            None,
        );
        let later_error = (
            ClassifiedStatus {
                health: "red",
                phase: "provider_error",
            },
            now + chrono::Duration::seconds(1),
            Some(500),
        );
        let selected = select_project_candidate(Some(running), Some(later_error)).unwrap();
        assert_eq!(selected.0.health, "blue");

        let completed = (
            ClassifiedStatus {
                health: "green",
                phase: "completed",
            },
            now,
            None,
        );
        let selected = select_project_candidate(Some(completed), Some(later_error)).unwrap();
        assert_eq!(selected.0.health, "red");
    }

    #[test]
    fn newer_successful_request_overrides_previous_error() {
        let now = Utc::now();
        let older_error = (
            ClassifiedStatus {
                health: "red",
                phase: "provider_error",
            },
            now,
            Some(500),
        );
        let newer_success = (
            ClassifiedStatus {
                health: "green",
                phase: "completed",
            },
            now + chrono::Duration::seconds(10),
            Some(200),
        );

        let selected = select_project_candidate(Some(older_error), Some(newer_success)).unwrap();
        assert_eq!(selected.0.health, "green");
        assert_eq!(selected.0.phase, "completed");
    }

    #[test]
    fn successful_intermediate_request_does_not_end_a_running_turn() {
        let now = Utc::now();
        let running = (
            ClassifiedStatus {
                health: "blue",
                phase: "running",
            },
            now,
            None,
        );
        let success = (
            ClassifiedStatus {
                health: "green",
                phase: "completed",
            },
            now + chrono::Duration::seconds(10),
            Some(200),
        );

        let selected = select_project_candidate(Some(running), Some(success)).unwrap();
        assert_eq!(selected.0.health, "blue");
        assert_eq!(selected.0.phase, "running");
    }

    #[test]
    fn explicit_session_states_have_distinct_colors() {
        let active = classify_session_status(AgentSessionState::Running, "running", 30).unwrap();
        assert_eq!(active.health, "blue");
        assert_eq!(active.phase, "running");

        let waiting =
            classify_session_status(AgentSessionState::WaitingInput, "waiting_for_input", 180)
                .unwrap();
        assert_eq!(waiting.health, "amber");
        assert_eq!(waiting.phase, "waiting_for_input");

        let completed =
            classify_session_status(AgentSessionState::Completed, "completed", 180).unwrap();
        assert_eq!(completed.health, "green");
        assert_eq!(completed.phase, "completed");

        let retrying =
            classify_session_status(AgentSessionState::Retrying, "retrying", 30).unwrap();
        assert_eq!(retrying.health, "blue");
        assert_eq!(retrying.phase, "retrying");
    }

    #[test]
    fn workbuddy_pending_tools_keep_the_lamp_and_chat_active_for_thirty_minutes() {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().join("repo");
        std::fs::create_dir_all(&cwd).unwrap();
        let dir = temp.path().join(".workbuddy/projects/repo");
        std::fs::create_dir_all(&dir).unwrap();
        let call = serde_json::json!({
            "cwd": cwd, "type": "function_call", "callId": "a"
        });
        std::fs::write(dir.join("session.jsonl"), call.to_string()).unwrap();
        let local = discover_local_sessions(temp.path());
        let activity = &local[0].activity;
        let rows = |age| {
            workbench_sessions(
                "workbuddy",
                std::slice::from_ref(activity),
                &local,
                &[],
                activity.last_activity_at + chrono::Duration::seconds(age),
            )
        };
        for age in [13 * 60, 30 * 60] {
            let lamp = classify_session_status(activity.state, &activity.phase, age).unwrap();
            assert_eq!((lamp.health, lamp.phase), ("blue", "running_tool"));
            assert_eq!(rows(age)[0].phase, "running_tool");
        }
        assert!(rows(30 * 60 + 1).is_empty());
        assert!(classify_session_status(AgentSessionState::Running, "running_tool", 301).is_none());
    }

    #[test]
    fn silence_never_changes_running_into_waiting() {
        assert_eq!(
            classify_session_status(
                AgentSessionState::Running,
                "running",
                RUNNING_VISIBILITY_SECONDS + 1,
            ),
            None
        );
    }

    #[test]
    fn completed_project_remains_visible_for_one_hour() {
        assert!(classify_session_status(
            AgentSessionState::Completed,
            "completed",
            COMPLETED_VISIBILITY_SECONDS,
        )
        .is_some());
        assert_eq!(
            classify_session_status(
                AgentSessionState::Completed,
                "completed",
                COMPLETED_VISIBILITY_SECONDS + 1,
            ),
            None
        );
    }

    #[test]
    fn user_attention_remains_visible_for_one_hour() {
        assert!(classify_session_status(
            AgentSessionState::WaitingPermission,
            "waiting_for_permission",
            WAITING_VISIBILITY_SECONDS,
        )
        .is_some());
        assert_eq!(
            classify_session_status(
                AgentSessionState::WaitingPermission,
                "waiting_for_permission",
                WAITING_VISIBILITY_SECONDS + 1,
            ),
            None
        );
    }

    #[test]
    fn msep_activity_uses_native_visibility_windows() {
        use agentacle_core::monitor_protocol::MonitorHealth;

        assert!(msep_activity_is_visible(
            MonitorHealth::Blue,
            "running",
            RUNNING_VISIBILITY_SECONDS,
        ));
        assert!(!msep_activity_is_visible(
            MonitorHealth::Blue,
            "running",
            RUNNING_VISIBILITY_SECONDS + 1,
        ));
        assert!(msep_activity_is_visible(
            MonitorHealth::Amber,
            "waiting_for_input",
            WAITING_VISIBILITY_SECONDS,
        ));
        assert!(!msep_activity_is_visible(
            MonitorHealth::Green,
            "completed",
            COMPLETED_VISIBILITY_SECONDS + 1,
        ));
        assert!(!msep_activity_is_visible(
            MonitorHealth::Red,
            "provider_error",
            ERROR_VISIBILITY_SECONDS + 1,
        ));
    }

    #[test]
    fn msep_cancelled_activity_expires_before_other_inactive_activity() {
        use agentacle_core::monitor_protocol::MonitorHealth;

        assert!(!msep_activity_is_visible(
            MonitorHealth::Gray,
            "cancelled",
            CANCELLED_VISIBILITY_SECONDS + 1,
        ));
        assert!(msep_activity_is_visible(
            MonitorHealth::Gray,
            "inactive",
            CANCELLED_VISIBILITY_SECONDS + 1,
        ));
        assert!(!msep_activity_is_visible(
            MonitorHealth::Gray,
            "inactive",
            RUNNING_VISIBILITY_SECONDS + 1,
        ));
    }

    #[test]
    fn msep_fallback_ignores_refreshed_checked_at_heartbeats() {
        use agentacle_core::monitor_protocol::{MonitorHealth, MonitorStatusPayload};
        use chrono::TimeZone;

        let activity_observed_at = Utc.with_ymd_and_hms(2026, 9, 8, 1, 0, 0).unwrap();
        let cached = crate::monitor_protocol::CachedStatus {
            payload: MonitorStatusPayload {
                protocol_version: "1.0".into(),
                agent_id: "remote-agent".into(),
                health: MonitorHealth::Gray,
                phase: "inactive".into(),
                projects: None,
                checked_at: Utc.with_ymd_and_hms(2026, 9, 8, 2, 0, 0).unwrap(),
            },
            received_at: Instant::now(),
            activity_observed_at,
        };

        assert_eq!(msep_last_activity_at(&cached, None), activity_observed_at);
    }

    #[test]
    fn claude_permission_hooks_require_user_attention() {
        let permission = ClaudeHookEvent {
            event_name: "PermissionRequest".into(),
            session_id: "session-1".into(),
            cwd: "C:\\work\\repo".into(),
            tool_name: Some("Bash".into()),
            notification_type: None,
        };
        assert_eq!(
            classify_claude_hook_event(&permission),
            Some((
                AgentSessionState::WaitingPermission,
                "waiting_for_permission"
            ))
        );

        let notification = ClaudeHookEvent {
            event_name: "Notification".into(),
            notification_type: Some("permission_prompt".into()),
            ..permission
        };
        assert_eq!(
            classify_claude_hook_event(&notification),
            Some((
                AgentSessionState::WaitingPermission,
                "waiting_for_permission"
            ))
        );

        let stop = ClaudeHookEvent {
            event_name: "Stop".into(),
            notification_type: None,
            ..notification.clone()
        };
        assert_eq!(classify_claude_hook_event(&stop), None);

        let session_end = ClaudeHookEvent {
            event_name: "SessionEnd".into(),
            ..stop
        };
        assert_eq!(
            classify_claude_hook_event(&session_end),
            Some((AgentSessionState::Completed, "completed"))
        );

        let tool_failure = ClaudeHookEvent {
            event_name: "PostToolUseFailure".into(),
            ..session_end
        };
        assert_eq!(
            classify_claude_hook_event(&tool_failure),
            Some((AgentSessionState::Running, "running_tool"))
        );
    }

    #[test]
    fn strip_long_side_scales_with_agent_count() {
        // 2 agents = default (matches 2-agent layout)
        assert_eq!(compute_strip_long_side(2), 184.0);
        // 1 agent = shorter
        assert_eq!(compute_strip_long_side(1), 126.0);
        // 3 agents = taller (the case that was clipping)
        assert_eq!(compute_strip_long_side(3), 242.0);
        // 0 agents clamped to 1
        assert_eq!(compute_strip_long_side(0), 126.0);
    }

    #[test]
    fn aggregate_priority_keeps_completion_below_active_work() {
        assert!(health_severity("red") > health_severity("amber"));
        assert!(health_severity("amber") > health_severity("blue"));
        assert!(health_severity("blue") > health_severity("green"));
        assert!(health_severity("green") > health_severity("gray"));
    }

    #[test]
    fn completed_attention_updates_agent_lamp_to_green() {
        let _lock = ATTENTION_TEST_LOCK.lock().unwrap();
        reset_attention_tracker_for_test();

        let pid = format!("completed-lamp-test-{}", std::process::id());
        let mut groups = vec![MonitorAgentGroup {
            agent_id: "codex".into(),
            name: "Codex".into(),
            category_name: "Codex".into(),
            category_icon_b64: None,
            health: "blue".into(),
            phase: "running".into(),
            projects: vec![MonitorProjectStatus {
                project_id: pid,
                name: "repo".into(),
                path: None,
                health: "green".into(),
                phase: "completed".into(),
                status_code: None,
                last_activity_at: String::new(),
                activity_age_seconds: 1,
                session_count: 1,
                total_tokens: 0,
                attention: None,
                attention_elapsed_ms: 0,
                hook_generation: 1,
            }],
            hidden_project_count: 0,
            total_tokens: 0,
            attention: None,
            attention_elapsed_ms: 0,
        }];

        let sound = apply_attention_windows(&mut groups);

        assert_eq!(sound, None);
        assert_eq!(groups[0].health, "green");
        assert_eq!(groups[0].phase, "completed");
        assert_eq!(groups[0].attention.as_deref(), Some("completed"));
    }

    #[test]
    fn screen_order_matches_the_taskbar_order() {
        assert_eq!(
            MONITORED_AGENT_IDS.map(agent_display_name),
            [
                "Claude Code",
                "Codex",
                "WorkBuddy",
                "DeepSeek Harness",
                "DeepSeek",
                "CodeBuddy"
            ]
        );
    }

    #[test]
    fn terminal_attention_only_starts_after_active_work() {
        let completed = terminal_attention_transition("blue", "green", "completed").unwrap();
        assert_eq!(completed.0, "completed");
        assert_eq!(completed.1, Duration::from_secs(10));

        let error = terminal_attention_transition("amber", "red", "request_error").unwrap();
        assert_eq!(error.0, "error");
        assert_eq!(error.1, Duration::from_secs(10 * 60));

        let cancelled = terminal_attention_transition("blue", "gray", "cancelled").unwrap();
        assert_eq!(cancelled.0, "cancelled");
        assert_eq!(cancelled.1, Duration::from_secs(8));

        assert!(terminal_attention_transition("green", "green", "completed").is_none());
        assert!(terminal_attention_transition("red", "red", "request_error").is_none());
        assert!(terminal_attention_transition("blue", "blue", "running").is_none());
    }

    #[test]
    fn audible_statuses_only_fire_on_real_color_transitions() {
        use crate::monitor_sound::MonitorSound;

        assert_eq!(
            audible_status_transition("blue", "amber", "waiting_for_input"),
            Some(MonitorSound::Waiting)
        );
        assert_eq!(
            audible_status_transition("amber", "green", "completed"),
            Some(MonitorSound::Completed)
        );
        assert_eq!(
            audible_status_transition("green", "red", "request_error"),
            Some(MonitorSound::Error)
        );
        assert_eq!(
            audible_status_transition("gray", "blue", "running"),
            Some(MonitorSound::Running)
        );
        assert_eq!(
            audible_status_transition("blue", "gray", "cancelled"),
            Some(MonitorSound::Cancelled)
        );
        assert_eq!(
            audible_status_transition("red", "red", "request_error"),
            None
        );
        assert_eq!(audible_status_transition("blue", "gray", "inactive"), None);
    }

    #[test]
    fn recent_terminal_state_resumes_finite_attention_after_reload() {
        let completed = recent_terminal_attention("green", "completed", 1).unwrap();
        assert_eq!(completed.0, "completed");
        assert_eq!(completed.2, Duration::from_secs(1));
        assert!(recent_terminal_attention("green", "completed", 9).is_some());
        assert!(recent_terminal_attention("green", "completed", 10).is_none());

        let error = recent_terminal_attention("red", "request_error", 5).unwrap();
        assert_eq!(error.0, "error");
        assert!(recent_terminal_attention("red", "request_error", 599).is_some());
        assert!(recent_terminal_attention("red", "request_error", 600).is_none());

        assert!(recent_terminal_attention("gray", "cancelled", 7).is_some());
        assert!(recent_terminal_attention("gray", "cancelled", 8).is_none());
    }

    #[test]
    fn snaps_to_all_work_area_edges() {
        let work_area_position = PhysicalPosition::new(0, 0);
        let work_area_size = PhysicalSize::new(1920, 1040);
        let window_size = PhysicalSize::new(450, 324);
        assert_eq!(
            snap_position(
                PhysicalPosition::new(20, 100),
                window_size,
                work_area_position,
                work_area_size,
                1.5,
                None,
            )
            .position,
            PhysicalPosition::new(0, 100),
        );
        assert_eq!(
            snap_position(
                PhysicalPosition::new(1500, 100),
                window_size,
                work_area_position,
                work_area_size,
                1.5,
                None,
            )
            .position,
            PhysicalPosition::new(1470, 100),
        );
        assert_eq!(
            snap_position(
                PhysicalPosition::new(600, 20),
                window_size,
                work_area_position,
                work_area_size,
                1.5,
                None,
            )
            .position,
            PhysicalPosition::new(600, 0),
        );
        assert_eq!(
            snap_position(
                PhysicalPosition::new(600, 700),
                window_size,
                work_area_position,
                work_area_size,
                1.5,
                None,
            )
            .position,
            PhysicalPosition::new(600, 716),
        );
    }

    #[test]
    fn bottom_snap_stays_above_the_taskbar() {
        let window_size = PhysicalSize::new(64, 168);
        assert_eq!(
            snap_position(
                PhysicalPosition::new(1800, 900),
                window_size,
                PhysicalPosition::new(0, 0),
                PhysicalSize::new(1920, 1040),
                1.0,
                None,
            )
            .position,
            PhysicalPosition::new(1800, 872),
        );
    }

    #[test]
    fn top_and_bottom_edges_use_horizontal_strip_layout() {
        let work_area_position = PhysicalPosition::new(0, 0);
        let work_area_size = PhysicalSize::new(1920, 1040);
        let vertical_strip = PhysicalSize::new(64, 168);

        assert_eq!(
            snap_position(
                PhysicalPosition::new(600, 12),
                vertical_strip,
                work_area_position,
                work_area_size,
                1.0,
                None,
            )
            .edge,
            Some(DockEdge::Top),
        );
        assert_eq!(
            snap_position(
                PhysicalPosition::new(600, 880),
                vertical_strip,
                work_area_position,
                work_area_size,
                1.0,
                None,
            )
            .edge,
            Some(DockEdge::Bottom),
        );
        assert!(DockEdge::Top.is_horizontal());
        assert!(DockEdge::Bottom.is_horizontal());
        assert!(!DockEdge::Left.is_horizontal());
        assert!(!DockEdge::Right.is_horizontal());

        assert_eq!(
            position_on_edge(
                DockEdge::Bottom,
                PhysicalPosition::new(600, 872),
                PhysicalSize::new(168, 64),
                work_area_position,
                work_area_size,
            ),
            PhysicalPosition::new(600, 976),
        );
    }

    #[test]
    fn settled_strip_rotates_near_each_perpendicular_edge_without_corner_bounce() {
        let origin = PhysicalPosition::new(0, 0);
        let work_area = PhysicalSize::new(2560, 1528);
        let vertical = PhysicalSize::new(96, 363);
        let horizontal = PhysicalSize::new(363, 96);
        for (x, y, size, expected) in [
            (1159, 10, vertical, Some(DockEdge::Top)),
            (1159, 1155, vertical, Some(DockEdge::Bottom)),
            (10, 500, horizontal, Some(DockEdge::Left)),
            (2187, 500, horizontal, Some(DockEdge::Right)),
            (0, 0, vertical, None),
            (0, 0, horizontal, None),
            (600, 400, horizontal, None),
        ] {
            assert_eq!(
                settled_strip_rotation(PhysicalPosition::new(x, y), size, origin, work_area, 1.5),
                expected,
            );
        }
    }

    #[test]
    fn snapped_edge_strip_releases_when_dragged_inward() {
        let work_area_position = PhysicalPosition::new(0, 0);
        let work_area_size = PhysicalSize::new(1920, 1040);
        let strip_size = PhysicalSize::new(64, 168);
        let target = snap_position(
            PhysicalPosition::new(8, 100),
            strip_size,
            work_area_position,
            work_area_size,
            1.0,
            None,
        );

        assert_eq!(target.edge, Some(DockEdge::Left));
        let (effective, sticky, suppressed) = smooth_snap_target(
            PhysicalPosition::new(8, 100),
            strip_size,
            work_area_position,
            work_area_size,
            target,
            Some(DockEdge::Left),
            None,
            3,
            1,
            true,
            false,
        );

        assert_eq!(effective.edge, None);
        assert_eq!(effective.position, PhysicalPosition::new(8, 100));
        assert_eq!(sticky, None);
        assert_eq!(suppressed, Some(DockEdge::Left));
    }

    #[test]
    fn suppressed_edge_does_not_snap_back_inside_threshold() {
        let work_area_position = PhysicalPosition::new(0, 0);
        let work_area_size = PhysicalSize::new(1920, 1040);
        let strip_size = PhysicalSize::new(64, 168);
        let target = snap_position(
            PhysicalPosition::new(12, 100),
            strip_size,
            work_area_position,
            work_area_size,
            1.0,
            None,
        );

        assert_eq!(target.edge, Some(DockEdge::Left));
        let (effective, sticky, suppressed) = smooth_snap_target(
            PhysicalPosition::new(12, 100),
            strip_size,
            work_area_position,
            work_area_size,
            target,
            None,
            Some(DockEdge::Left),
            3,
            1,
            true,
            false,
        );

        assert_eq!(effective.edge, None);
        assert_eq!(effective.position, PhysicalPosition::new(12, 100));
        assert_eq!(sticky, None);
        assert_eq!(suppressed, Some(DockEdge::Left));
    }

    #[test]
    fn vertical_strip_moves_between_opposite_edges_from_all_corners() {
        let work_area_position = PhysicalPosition::new(0, 0);
        let work_area_size = PhysicalSize::new(1920, 1040);
        let strip_size = PhysicalSize::new(64, 168);
        let right = 1920 - strip_size.width as i32;
        let bottom = 1040 - strip_size.height as i32;

        for (from, to, destination) in [
            (
                DockEdge::Left,
                DockEdge::Right,
                PhysicalPosition::new(right, 0),
            ),
            (
                DockEdge::Left,
                DockEdge::Right,
                PhysicalPosition::new(right, bottom),
            ),
            (DockEdge::Right, DockEdge::Left, PhysicalPosition::new(0, 0)),
            (
                DockEdge::Right,
                DockEdge::Left,
                PhysicalPosition::new(0, bottom),
            ),
        ] {
            let travel_position = PhysicalPosition::new(960, destination.y);
            let travel_target = snap_position(
                travel_position,
                strip_size,
                work_area_position,
                work_area_size,
                1.0,
                Some(false),
            );
            assert!(travel_target.edge.is_some_and(DockEdge::is_horizontal));

            let (travel_effective, _, travel_suppressed) = smooth_snap_target(
                travel_position,
                strip_size,
                work_area_position,
                work_area_size,
                travel_target,
                None,
                Some(from),
                3,
                1,
                true,
                false,
            );
            assert_eq!(travel_effective.edge, None);
            assert_eq!(travel_suppressed, Some(from));

            let destination_target = snap_position(
                destination,
                strip_size,
                work_area_position,
                work_area_size,
                1.0,
                Some(false),
            );
            assert_eq!(destination_target.edge, Some(to));

            let (destination_effective, sticky, suppressed) = smooth_snap_target(
                destination,
                strip_size,
                work_area_position,
                work_area_size,
                destination_target,
                None,
                Some(from),
                3,
                1,
                true,
                false,
            );
            assert_eq!(destination_effective.edge, Some(to));
            assert_eq!(sticky, Some(to));
            assert_eq!(suppressed, None);
        }
    }

    #[test]
    fn strip_rotates_when_its_border_touches_each_perpendicular_screen_edge() {
        let work_area_position = PhysicalPosition::new(0, 0);
        let work_area_size = PhysicalSize::new(1920, 1040);
        let vertical_size = PhysicalSize::new(64, 168);
        let horizontal_size = PhysicalSize::new(168, 64);

        for (active_edge, destination_edge, position, size, rotated_size) in [
            (
                DockEdge::Left,
                DockEdge::Bottom,
                PhysicalPosition::new(0, 1040 - vertical_size.height as i32),
                vertical_size,
                horizontal_size,
            ),
            (
                DockEdge::Right,
                DockEdge::Top,
                PhysicalPosition::new(1920 - vertical_size.width as i32, 0),
                vertical_size,
                horizontal_size,
            ),
            (
                DockEdge::Top,
                DockEdge::Right,
                PhysicalPosition::new(1920 - horizontal_size.width as i32, 0),
                horizontal_size,
                vertical_size,
            ),
            (
                DockEdge::Bottom,
                DockEdge::Left,
                PhysicalPosition::new(0, 1040 - horizontal_size.height as i32),
                horizontal_size,
                vertical_size,
            ),
        ] {
            let (transfer_edge, transferred_from) = strip_edge_transfer(
                Some(active_edge),
                None,
                position,
                size,
                work_area_position,
                work_area_size,
                1,
            );
            assert_eq!(transfer_edge, Some(destination_edge));
            assert_eq!(transferred_from, None);

            let rotated_position = position_on_edge(
                destination_edge,
                position,
                rotated_size,
                work_area_position,
                work_area_size,
            );
            let (bounce_edge, retained_transfer_lock) = strip_edge_transfer(
                Some(destination_edge),
                Some(active_edge),
                rotated_position,
                rotated_size,
                work_area_position,
                work_area_size,
                1,
            );
            assert_eq!(bounce_edge, None);
            assert_eq!(retained_transfer_lock, Some(active_edge));

            let away_from_old_edge = match active_edge {
                DockEdge::Left => PhysicalPosition::new(20, rotated_position.y),
                DockEdge::Right => {
                    PhysicalPosition::new(rotated_position.x - 20, rotated_position.y)
                }
                DockEdge::Top => PhysicalPosition::new(rotated_position.x, 20),
                DockEdge::Bottom => {
                    PhysicalPosition::new(rotated_position.x, rotated_position.y - 20)
                }
            };
            let (_, released_transfer_lock) = strip_edge_transfer(
                Some(destination_edge),
                Some(active_edge),
                away_from_old_edge,
                rotated_size,
                work_area_position,
                work_area_size,
                1,
            );
            assert_eq!(released_transfer_lock, None);
        }
    }

    #[test]
    fn expansion_stays_inside_the_attached_monitor_edge() {
        let monitor_position = PhysicalPosition::new(0, 0);
        let monitor_size = PhysicalSize::new(1920, 1080);
        let strip_size = PhysicalSize::new(64, 168);
        let expanded_size = PhysicalSize::new(340, 356);

        assert_eq!(
            anchored_resize_position(
                PhysicalPosition::new(1856, 912),
                strip_size,
                expanded_size,
                monitor_position,
                monitor_size,
                1.0,
            ),
            PhysicalPosition::new(1580, 724),
        );
        assert_eq!(
            anchored_resize_position(
                PhysicalPosition::new(0, 100),
                strip_size,
                expanded_size,
                monitor_position,
                monitor_size,
                1.0,
            ),
            PhysicalPosition::new(0, 100),
        );
    }

    #[test]
    fn minimizing_does_not_snap_or_persist_transient_widget_geometry() {
        use tauri::WindowEvent::{Moved, Resized};

        let parked = Moved(PhysicalPosition::new(-32000, -32000));
        let empty = Resized(PhysicalSize::new(0, 0));
        let restored = Moved(PhysicalPosition::new(-1920, 294));
        let normal_size = Resized(PhysicalSize::new(510, 534));

        for event in [&parked, &empty, &restored, &normal_size] {
            assert!(!usable_widget_geometry(event, true));
        }
        assert!(!usable_widget_geometry(&parked, false));
        assert!(!usable_widget_geometry(&empty, false));
        assert!(usable_widget_geometry(&restored, false));
        assert!(usable_widget_geometry(&normal_size, false));
    }

    #[test]
    fn restored_strip_is_clamped_inside_the_available_work_area() {
        assert_eq!(
            clamped_position(
                PhysicalPosition::new(-41, 740),
                PhysicalSize::new(64, 126),
                PhysicalPosition::new(0, 0),
                PhysicalSize::new(1680, 1072),
            ),
            PhysicalPosition::new(0, 740),
        );
    }

    #[test]
    fn negative_position_selects_the_existing_left_monitor() {
        let saved_position = PhysicalPosition::new(-41, 740);

        assert!(physical_rect_contains(
            saved_position,
            PhysicalPosition::new(-1920, 294),
            PhysicalSize::new(1920, 1080),
        ));
        assert!(!physical_rect_contains(
            saved_position,
            PhysicalPosition::new(0, 0),
            PhysicalSize::new(1680, 1072),
        ));
    }

    #[test]
    fn attention_re_triggers_after_intermediate_active_state() {
        let _lock = ATTENTION_TEST_LOCK.lock().unwrap();
        reset_attention_tracker_for_test();
        use crate::monitor_sound::MonitorSound;

        // Use a unique project ID to avoid interference from parallel tests.
        static CTR: AtomicU64 = AtomicU64::new(0);
        let pid = format!(
            "retrigger-test-{}-{}",
            std::process::id(),
            CTR.fetch_add(1, Ordering::SeqCst)
        );

        fn make_groups(health: &str, phase: &str, pid: &str, gen: u64) -> Vec<MonitorAgentGroup> {
            vec![MonitorAgentGroup {
                agent_id: "claude".into(),
                name: "Claude".into(),
                category_name: "Claude".into(),
                category_icon_b64: None,
                health: health.into(),
                phase: phase.into(),
                projects: vec![MonitorProjectStatus {
                    project_id: pid.into(),
                    name: "test".into(),
                    path: None,
                    health: health.into(),
                    phase: phase.into(),
                    status_code: None,
                    last_activity_at: String::new(),
                    activity_age_seconds: 1,
                    session_count: 1,
                    total_tokens: 0,
                    attention: None,
                    attention_elapsed_ms: 0,
                    hook_generation: gen,
                }],
                hidden_project_count: 0,
                total_tokens: 0,
                attention: None,
                attention_elapsed_ms: 0,
            }]
        }

        // 1. Running → first poll (entry created, no terminal transition)
        let mut groups = make_groups("blue", "running", &pid, 1);
        let sound = apply_attention_windows(&mut groups);
        assert_eq!(sound, None);

        // 2. Error occurs → should trigger
        let mut groups = make_groups("red", "request_error", &pid, 1);
        let sound = apply_attention_windows(&mut groups);
        assert_eq!(sound, Some(MonitorSound::Error));
        assert!(groups[0].projects[0].attention.is_some());

        // 3. Same error persists → should NOT re-trigger
        let mut groups = make_groups("red", "request_error", &pid, 1);
        let sound = apply_attention_windows(&mut groups);
        assert_eq!(sound, None);

        // 4. User starts new conversation → running (clears alerted_health)
        let mut groups = make_groups("blue", "running", &pid, 2);
        let _ = apply_attention_windows(&mut groups);
        assert!(groups[0].projects[0].attention.is_none());

        // 5. Second error → should RE-TRIGGER (health transition blue→red)
        let mut groups = make_groups("red", "request_error", &pid, 2);
        let sound = apply_attention_windows(&mut groups);
        assert_eq!(sound, Some(MonitorSound::Error));
        assert!(groups[0].projects[0].attention.is_some());
    }

    #[test]
    fn attention_does_not_re_trigger_for_same_persistent_error() {
        let _lock = ATTENTION_TEST_LOCK.lock().unwrap();
        reset_attention_tracker_for_test();
        use crate::monitor_sound::MonitorSound;

        static CTR: AtomicU64 = AtomicU64::new(0);
        let pid = format!(
            "sticky-test-{}-{}",
            std::process::id(),
            CTR.fetch_add(1, Ordering::SeqCst)
        );

        fn make_groups(health: &str, phase: &str, pid: &str, gen: u64) -> Vec<MonitorAgentGroup> {
            vec![MonitorAgentGroup {
                agent_id: "claude".into(),
                name: "Claude".into(),
                category_name: "Claude".into(),
                category_icon_b64: None,
                health: health.into(),
                phase: phase.into(),
                projects: vec![MonitorProjectStatus {
                    project_id: pid.into(),
                    name: "stuck".into(),
                    path: None,
                    health: health.into(),
                    phase: phase.into(),
                    status_code: None,
                    last_activity_at: String::new(),
                    activity_age_seconds: 1,
                    session_count: 1,
                    total_tokens: 0,
                    attention: None,
                    attention_elapsed_ms: 0,
                    hook_generation: gen,
                }],
                hidden_project_count: 0,
                total_tokens: 0,
                attention: None,
                attention_elapsed_ms: 0,
            }]
        }

        // 1. Running
        let mut groups = make_groups("blue", "running", &pid, 1);
        let _ = apply_attention_windows(&mut groups);

        // 2. Error
        let mut groups = make_groups("red", "request_error", &pid, 1);
        let sound = apply_attention_windows(&mut groups);
        assert_eq!(sound, Some(MonitorSound::Error));

        // 3. Same error persists (no generation bump) → no re-trigger
        let mut groups = make_groups("red", "request_error", &pid, 1);
        let sound = apply_attention_windows(&mut groups);
        assert_eq!(sound, None);

        // 4. Same error still persists → still no re-trigger
        let mut groups = make_groups("red", "request_error", &pid, 1);
        let sound = apply_attention_windows(&mut groups);
        assert_eq!(sound, None);
    }

    #[test]
    fn new_red_project_after_monitor_is_running_plays_error_sound() {
        let _lock = ATTENTION_TEST_LOCK.lock().unwrap();
        reset_attention_tracker_for_test();
        use crate::monitor_sound::MonitorSound;

        let seed_pid = format!("seed-running-{}", std::process::id());
        let red_pid = format!("new-red-{}", std::process::id());

        fn make_group(pid: &str, health: &str, phase: &str, at: &str) -> Vec<MonitorAgentGroup> {
            vec![MonitorAgentGroup {
                agent_id: "codex".into(),
                name: "Codex".into(),
                category_name: "Codex".into(),
                category_icon_b64: None,
                health: health.into(),
                phase: phase.into(),
                projects: vec![MonitorProjectStatus {
                    project_id: pid.into(),
                    name: "repo".into(),
                    path: None,
                    health: health.into(),
                    phase: phase.into(),
                    status_code: Some(500),
                    last_activity_at: at.into(),
                    activity_age_seconds: 0,
                    session_count: 1,
                    total_tokens: 0,
                    attention: None,
                    attention_elapsed_ms: 0,
                    hook_generation: 0,
                }],
                hidden_project_count: 0,
                total_tokens: 0,
                attention: None,
                attention_elapsed_ms: 0,
            }]
        }

        let mut groups = make_group(&seed_pid, "blue", "running", "2026-08-03T01:00:00Z");
        assert_eq!(apply_attention_windows(&mut groups), None);

        let mut groups = make_group(&red_pid, "red", "provider_error", "2026-08-03T01:00:05Z");
        assert_eq!(
            apply_attention_windows(&mut groups),
            Some(MonitorSound::Error)
        );
        assert_eq!(groups[0].attention.as_deref(), Some("error"));
    }

    #[test]
    fn repeated_codex_request_errors_retrigger_from_activity_time() {
        let _lock = ATTENTION_TEST_LOCK.lock().unwrap();
        reset_attention_tracker_for_test();
        use crate::monitor_sound::MonitorSound;

        let pid = format!("codex-repeat-error-{}", std::process::id());

        fn make_groups(
            pid: &str,
            health: &str,
            phase: &str,
            status_code: Option<i64>,
            at: &str,
        ) -> Vec<MonitorAgentGroup> {
            vec![MonitorAgentGroup {
                agent_id: "codex".into(),
                name: "Codex".into(),
                category_name: "Codex".into(),
                category_icon_b64: None,
                health: health.into(),
                phase: phase.into(),
                projects: vec![MonitorProjectStatus {
                    project_id: pid.into(),
                    name: "repo".into(),
                    path: None,
                    health: health.into(),
                    phase: phase.into(),
                    status_code,
                    last_activity_at: at.into(),
                    activity_age_seconds: 0,
                    session_count: 1,
                    total_tokens: 0,
                    attention: None,
                    attention_elapsed_ms: 0,
                    hook_generation: 0,
                }],
                hidden_project_count: 0,
                total_tokens: 0,
                attention: None,
                attention_elapsed_ms: 0,
            }]
        }

        let mut groups = make_groups(&pid, "blue", "running", None, "2026-08-03T01:00:00Z");
        assert_eq!(apply_attention_windows(&mut groups), None);

        let mut groups = make_groups(
            &pid,
            "red",
            "provider_error",
            Some(500),
            "2026-08-03T01:00:10Z",
        );
        assert_eq!(
            apply_attention_windows(&mut groups),
            Some(MonitorSound::Error)
        );

        let mut groups = make_groups(
            &pid,
            "red",
            "provider_error",
            Some(500),
            "2026-08-03T01:00:10Z",
        );
        assert_eq!(apply_attention_windows(&mut groups), None);

        let mut groups = make_groups(
            &pid,
            "red",
            "provider_error",
            Some(500),
            "2026-08-03T01:00:20Z",
        );
        assert_eq!(
            apply_attention_windows(&mut groups),
            Some(MonitorSound::Error)
        );
        assert_eq!(groups[0].projects[0].attention.as_deref(), Some("error"));
    }

    #[test]
    fn attention_re_triggers_via_hook_generation_bump() {
        let _lock = ATTENTION_TEST_LOCK.lock().unwrap();
        reset_attention_tracker_for_test();
        use crate::monitor_sound::MonitorSound;

        static CTR: AtomicU64 = AtomicU64::new(0);
        let pid = format!(
            "gen-test-{}-{}",
            std::process::id(),
            CTR.fetch_add(1, Ordering::SeqCst)
        );

        fn make_groups(health: &str, phase: &str, pid: &str, gen: u64) -> Vec<MonitorAgentGroup> {
            vec![MonitorAgentGroup {
                agent_id: "claude".into(),
                name: "Claude".into(),
                category_name: "Claude".into(),
                category_icon_b64: None,
                health: health.into(),
                phase: phase.into(),
                projects: vec![MonitorProjectStatus {
                    project_id: pid.into(),
                    name: "gen".into(),
                    path: None,
                    health: health.into(),
                    phase: phase.into(),
                    status_code: None,
                    last_activity_at: String::new(),
                    activity_age_seconds: 1,
                    session_count: 1,
                    total_tokens: 0,
                    attention: None,
                    attention_elapsed_ms: 0,
                    hook_generation: gen,
                }],
                hidden_project_count: 0,
                total_tokens: 0,
                attention: None,
                attention_elapsed_ms: 0,
            }]
        }

        // 1. Running (generation 1)
        let mut groups = make_groups("blue", "running", &pid, 1);
        let _ = apply_attention_windows(&mut groups);

        // 2. Error (generation 1) → triggers
        let mut groups = make_groups("red", "request_error", &pid, 1);
        let sound = apply_attention_windows(&mut groups);
        assert_eq!(sound, Some(MonitorSound::Error));

        // 3. Same error, but generation bumped (UserPromptSubmit happened)
        // Health stayed red, but the generation change signals a new turn.
        let mut groups = make_groups("red", "request_error", &pid, 2);
        let sound = apply_attention_windows(&mut groups);
        assert_eq!(
            sound,
            Some(MonitorSound::Error),
            "generation bump should re-trigger error attention"
        );
        assert!(groups[0].projects[0].attention.is_some());

        // 4. Same error, same generation → no re-trigger
        let mut groups = make_groups("red", "request_error", &pid, 2);
        let sound = apply_attention_windows(&mut groups);
        assert_eq!(sound, None);

        // 5. Another generation bump → re-trigger again
        let mut groups = make_groups("red", "request_error", &pid, 3);
        let sound = apply_attention_windows(&mut groups);
        assert_eq!(
            sound,
            Some(MonitorSound::Error),
            "second generation bump should also re-trigger"
        );
    }
}
