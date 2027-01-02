//! Monitor status engine: turns hook events, session files and recent
//! gateway requests into one health/phase per project, and decides when a
//! change deserves the user's attention. Nothing here touches a window.

use super::*;

// A CLI can fail before creating a transcript or reaching the gateway.
// Keep only temporary lifecycle metadata for these turns.
static CHAT_ACTIVITY: Mutex<Vec<AgentSessionActivity>> = Mutex::new(Vec::new());

pub(crate) fn record_chat_activity(
    agent: &str,
    project: &str,
    target: &str,
    id: &str,
    state: AgentSessionState,
    phase: &str,
) {
    if let Ok(mut entries) = CHAT_ACTIVITY.lock() {
        update_chat_activity(&mut entries, agent, project, target, id, state, phase);
    }
    notify_changed();
}

fn update_chat_activity(
    entries: &mut Vec<AgentSessionActivity>,
    agent: &str,
    project: &str,
    target: &str,
    id: &str,
    state: AgentSessionState,
    phase: &str,
) {
    let project_path = std::path::PathBuf::from(project);
    let activity = AgentSessionActivity {
        agent_id: agent.into(),
        session_id: id.into(),
        project_name: project_path
            .file_name()
            .map_or_else(|| project.to_owned(), |s| s.to_string_lossy().into_owned()),
        project_path,
        state,
        phase: phase.into(),
        last_activity_at: Utc::now(),
        hook_generation: 0,
    };
    entries.retain(|s| {
        s.agent_id != agent
            || s.project_path != activity.project_path
            || (s.session_id != target && s.session_id != id)
    });
    entries.push(activity);
}

#[test]
fn harness_lamp_follows_the_same_turn_from_draft_to_transcript() {
    use AgentSessionState::*;
    let project = tempfile::tempdir().unwrap();
    let path = project.path().to_str().unwrap();
    let agent = "deepseek-harness";
    assert!(MONITORED_AGENT_IDS.contains(&agent));
    let mut entries = Vec::new();
    update_chat_activity(
        &mut entries,
        agent,
        path,
        "draft",
        "draft",
        Running,
        "running",
    );
    for (state, phase, color) in [
        (Running, "running", "blue"),
        (Completed, "completed", "green"),
        (Failed, "request_error", "red"),
    ] {
        update_chat_activity(
            &mut entries,
            agent,
            path,
            "draft",
            "session-a",
            state,
            phase,
        );
        let rows = workbench_sessions(agent, &entries, &[], &[], Utc::now());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].health, color);
        assert_eq!(rows[0].session_id, "session-a");
    }
    update_chat_activity(
        &mut entries,
        agent,
        path,
        "draft-2",
        "session-b",
        Running,
        "running",
    );
    assert_eq!(
        workbench_sessions(agent, &entries, &[], &[], Utc::now()).len(),
        2
    );
}

#[test]
fn chat_failure_and_retry_reach_the_monitor_without_a_transcript() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().to_str().unwrap();
    let mut current = Vec::new();
    let mut snapshot = |id, state, phase| {
        update_chat_activity(&mut current, "claude", project, "draft", id, state, phase);
        workbench_sessions("claude", &current, &[], &[], Utc::now())
    };
    use AgentSessionState::*;
    let failed = snapshot("draft", Failed, "authentication_error");
    assert_eq!(failed[0].health, "red");
    assert_eq!(failed[0].phase, "authentication_error");
    assert_eq!(snapshot("draft", Running, "running")[0].health, "blue");
    let completed = snapshot("created", Completed, "completed");
    assert_eq!(completed.len(), 1);
    assert_eq!(completed[0].session_id, "created");
    assert_eq!(completed[0].health, "green");
}

#[derive(Debug, Clone)]
pub(crate) struct AttentionWindow {
    pub(crate) kind: &'static str,
    pub(crate) started_at: Instant,
    pub(crate) duration: Duration,
}

#[derive(Debug, Clone)]
pub(crate) struct TrackedProjectState {
    pub(crate) health: String,
    pub(crate) last_activity_at: String,
    pub(crate) attention: Option<AttentionWindow>,
    /// Tracks which terminal health color we have already alerted for.
    /// `None` means no alert has been fired yet (or it was cleared by an
    /// intermediate non-terminal state).  This prevents duplicate alerts
    /// for the same terminal state while allowing re-trigger when the
    /// project cycles through an active state (e.g. red → blue → red).
    pub(crate) alerted_health: Option<String>,
    /// The last-seen `hook_generation` from the contributing session.
    /// When a new hook event bumps the generation, the attention system
    /// re-evaluates even if health hasn't changed (e.g. two consecutive
    /// errors separated by a UserPromptSubmit).
    pub(crate) last_hook_generation: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorSnapshot {
    pub gateway_running: bool,
    pub agents: Vec<MonitorAgentGroup>,
    pub sessions: Vec<crate::workbench::WorkbenchSession>,
    pub summary: MonitorSummary,
    pub checked_at: String,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorSummary {
    pub blue: usize,
    pub green: usize,
    pub amber: usize,
    pub red: usize,
    pub gray: usize,
    pub total_tokens: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorAgentGroup {
    pub agent_id: String,
    pub name: String,
    /// Category display name for settings page grouping. Falls back to `name` when absent.
    pub category_name: String,
    /// Optional base64-encoded category icon (from MSEP endpoint config).
    /// Frontend renders this as a data URL inside the StatusLamp.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category_icon_b64: Option<String>,
    pub health: String,
    pub phase: String,
    pub projects: Vec<MonitorProjectStatus>,
    pub hidden_project_count: usize,
    pub total_tokens: i64,
    pub attention: Option<String>,
    pub attention_elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorProjectStatus {
    pub project_id: String,
    pub name: String,
    pub path: Option<String>,
    pub health: String,
    pub phase: String,
    pub status_code: Option<i64>,
    pub last_activity_at: String,
    pub activity_age_seconds: i64,
    pub session_count: usize,
    pub total_tokens: i64,
    pub attention: Option<String>,
    pub attention_elapsed_ms: u64,
    /// Highest hook_generation from contributing sessions; 0 for file-scan only.
    #[serde(default)]
    pub hook_generation: u64,
}

#[derive(Debug, Default)]
pub(crate) struct ProjectAggregate<'a> {
    pub(crate) project_id: String,
    pub(crate) name: String,
    pub(crate) path: Option<String>,
    pub(crate) latest_session: Option<SessionCandidate>,
    pub(crate) session_ids: HashSet<String>,
    pub(crate) logs: Vec<&'a RequestLog>,
}

#[derive(Debug, Clone)]
pub(crate) struct SessionCandidate {
    pub(crate) state: AgentSessionState,
    pub(crate) phase: String,
    pub(crate) at: DateTime<Utc>,
    pub(crate) hook_generation: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ClassifiedStatus {
    pub(crate) health: &'static str,
    pub(crate) phase: &'static str,
}

pub(crate) type StatusCandidate = (ClassifiedStatus, DateTime<Utc>, Option<i64>);

pub(crate) fn classify_request_error(
    status_code: Option<i64>,
    age: i64,
) -> Option<ClassifiedStatus> {
    if age > ERROR_VISIBILITY_SECONDS {
        return None;
    }
    match status_code {
        Some(401 | 403) => Some(ClassifiedStatus {
            health: "red",
            phase: "authentication_error",
        }),
        Some(429) => Some(ClassifiedStatus {
            health: "red",
            phase: "rate_limited",
        }),
        Some(code) if code >= 500 => Some(ClassifiedStatus {
            health: "red",
            phase: "provider_error",
        }),
        Some(code) if code >= 400 => Some(ClassifiedStatus {
            health: "red",
            phase: "request_error",
        }),
        _ => None,
    }
}

pub(crate) fn classify_request_status(
    status_code: Option<i64>,
    age: i64,
) -> Option<ClassifiedStatus> {
    if matches!(status_code, Some(200..=399)) && age <= COMPLETED_VISIBILITY_SECONDS {
        return Some(ClassifiedStatus {
            health: "green",
            phase: "completed",
        });
    }
    classify_request_error(status_code, age)
}

fn running_visibility_seconds(phase: &str) -> i64 {
    if phase == "workbuddy_pending_tool" {
        30 * 60
    } else {
        RUNNING_VISIBILITY_SECONDS
    }
}

pub(crate) fn classify_session_status(
    state: AgentSessionState,
    phase: &str,
    age: i64,
) -> Option<ClassifiedStatus> {
    let status = match state {
        AgentSessionState::Running
            if age <= running_visibility_seconds(phase) || phase == "chat_running" =>
        {
            ClassifiedStatus {
                health: "blue",
                phase: if matches!(phase, "running_tool" | "workbuddy_pending_tool") {
                    "running_tool"
                } else {
                    "running"
                },
            }
        }
        AgentSessionState::WaitingInput if age <= WAITING_VISIBILITY_SECONDS => ClassifiedStatus {
            health: "amber",
            phase: "waiting_for_input",
        },
        AgentSessionState::WaitingPermission if age <= WAITING_VISIBILITY_SECONDS => {
            ClassifiedStatus {
                health: "amber",
                phase: "waiting_for_permission",
            }
        }
        AgentSessionState::Retrying if age <= RETRYING_VISIBILITY_SECONDS => ClassifiedStatus {
            health: "blue",
            phase: "retrying",
        },
        AgentSessionState::Completed if age <= COMPLETED_VISIBILITY_SECONDS => ClassifiedStatus {
            health: "green",
            phase: "completed",
        },
        AgentSessionState::Failed if age <= ERROR_VISIBILITY_SECONDS => ClassifiedStatus {
            health: "red",
            phase: match phase {
                "authentication_error" | "gateway_authentication_error" => "authentication_error",
                "provider_error" => "provider_error",
                _ => "request_error",
            },
        },
        AgentSessionState::Cancelled if age <= CANCELLED_VISIBILITY_SECONDS => ClassifiedStatus {
            health: "gray",
            phase: "cancelled",
        },
        // Unknown state: the session file exists but no events matched the
        // classifier.  Show as gray rather than hiding — at least the agent
        // is visible, which helps diagnose scanner issues.
        AgentSessionState::Unknown if age <= RUNNING_VISIBILITY_SECONDS => ClassifiedStatus {
            health: "gray",
            phase: "unknown",
        },
        _ => return None,
    };
    Some(status)
}

pub(crate) fn msep_activity_is_visible(
    health: agentacle_core::monitor_protocol::MonitorHealth,
    phase: &str,
    age: i64,
) -> bool {
    let visibility_seconds = match health {
        agentacle_core::monitor_protocol::MonitorHealth::Blue => RUNNING_VISIBILITY_SECONDS,
        agentacle_core::monitor_protocol::MonitorHealth::Amber => WAITING_VISIBILITY_SECONDS,
        agentacle_core::monitor_protocol::MonitorHealth::Green => COMPLETED_VISIBILITY_SECONDS,
        agentacle_core::monitor_protocol::MonitorHealth::Red => ERROR_VISIBILITY_SECONDS,
        agentacle_core::monitor_protocol::MonitorHealth::Gray if phase == "cancelled" => {
            CANCELLED_VISIBILITY_SECONDS
        }
        agentacle_core::monitor_protocol::MonitorHealth::Gray => RUNNING_VISIBILITY_SECONDS,
    };
    age <= visibility_seconds
}

pub(crate) fn msep_last_activity_at(
    cached: &crate::monitor_protocol::CachedStatus,
    explicit_last_activity_at: Option<DateTime<Utc>>,
) -> DateTime<Utc> {
    explicit_last_activity_at
        .unwrap_or_else(|| cached.activity_observed_at.min(cached.payload.checked_at))
}

/// Short-lived cache for `monitor_snapshot()` results.
///
/// The front-end polls this every few seconds; without a cache, each poll runs
/// a full SQLite query (list_agents + 200-row request_logs) and a filesystem
/// scan. A 2-second TTL collapses rapid-fire calls into a single query.
pub(crate) static SNAPSHOT_CACHE: OnceLock<Mutex<Option<(Instant, MonitorSnapshot)>>> =
    OnceLock::new();
pub(crate) const SNAPSHOT_CACHE_TTL: Duration = Duration::from_millis(750);

#[tauri::command]
pub async fn monitor_snapshot() -> Result<MonitorSnapshot, String> {
    // ── Check cache first ──
    let cache = SNAPSHOT_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock() {
        if let Some((checked_at, snapshot)) = guard.as_ref() {
            if checked_at.elapsed() < SNAPSHOT_CACHE_TTL {
                return Ok(snapshot.clone());
            }
        }
    }

    let store = v2::open_store().map_err(|err| err.to_string())?;
    let agents = store.list_agents().await.map_err(|err| err.to_string())?;
    let request_logs = store
        .list_request_logs(200, 0, None, None, None, None)
        .map_err(|err| err.to_string())?;
    let gateway_running = gateway_integration::is_running();
    let now = Utc::now();
    let mut local = session_activity_snapshot();
    // CLI sessions outside the chat window can finish without a hook.
    // Recheck just their active tails instead of rescanning every project.
    if let Some(home) = dirs::home_dir() {
        for s in &mut local {
            if !agentacle_core::session_chat::idle(s.activity.state)
                && s.activity.state != AgentSessionState::Unknown
                && (now - s.activity.last_activity_at).num_seconds()
                    <= running_visibility_seconds(&s.activity.phase)
            {
                if let Some(current) = agentacle_core::session_chat::recheck(&home, s) {
                    s.activity = current.activity;
                }
            }
        }
    }
    let mut discovered_sessions: Vec<_> = local.iter().map(|s| s.activity.clone()).collect();
    discovered_sessions.extend(claude_hook_activity_snapshot());
    discovered_sessions.extend(codex_hook_activity_snapshot());
    let mut active_chats = HashSet::new();
    if let Ok(mut entries) = CHAT_ACTIVITY.lock() {
        entries.retain(|s| {
            let age = (now - s.last_activity_at).num_seconds();
            if s.state == AgentSessionState::Running && age <= 1800 {
                active_chats.insert((s.agent_id.clone(), s.project_path.clone()));
                return true;
            }
            classify_session_status(s.state, &s.phase, age).is_some()
        });
        // A transcript can contain multiple completed model messages before
        // the CLI reports the end of the turn. Preserve approval requests.
        discovered_sessions.retain(|s| {
            !active_chats.contains(&(s.agent_id.clone(), s.project_path.clone()))
                || !entries.iter().any(|e| {
                    e.state == AgentSessionState::Running
                        && e.agent_id == s.agent_id
                        && e.project_path == s.project_path
                        && e.session_id == s.session_id
                })
                || matches!(
                    s.state,
                    AgentSessionState::WaitingInput | AgentSessionState::WaitingPermission
                )
        });
        discovered_sessions.extend(entries.iter().cloned().map(|mut entry| {
            // Long chat turns have an explicit timeout and terminal event.
            if entry.state == AgentSessionState::Running {
                entry.phase = "chat_running".into();
            }
            entry
        }));
    }

    let mut sessions = Vec::new();
    let mut agent_groups = Vec::with_capacity(MONITORED_AGENT_IDS.len());
    for agent_id in MONITORED_AGENT_IDS {
        let mut grouped: HashMap<String, ProjectAggregate<'_>> = HashMap::new();
        for session in discovered_sessions
            .iter()
            .filter(|session| session.agent_id == agent_id)
        {
            let path = session.project_path.to_string_lossy().to_string();
            let key = normalize_project_key(&path);
            let project = grouped.entry(key).or_insert_with(|| ProjectAggregate {
                project_id: path.clone(),
                name: session.project_name.clone(),
                path: Some(path),
                ..Default::default()
            });
            project.session_ids.insert(session.session_id.clone());
            let in_flight =
                active_chats.contains(&(session.agent_id.clone(), session.project_path.clone()));
            if in_flight
                && matches!(
                    session.state,
                    AgentSessionState::Completed | AgentSessionState::Cancelled
                )
            {
                continue;
            }
            if project
                .latest_session
                .as_ref()
                .is_none_or(|candidate| session.last_activity_at > candidate.at)
            {
                project.latest_session = Some(SessionCandidate {
                    state: session.state,
                    phase: session.phase.clone(),
                    at: session.last_activity_at,
                    hook_generation: session.hook_generation,
                });
            }
        }

        let has_discovered_projects = !grouped.is_empty();
        let agent_logs = request_logs
            .iter()
            .filter(|log| log.agent_id.as_deref() == Some(agent_id))
            .collect::<Vec<_>>();
        for log in &agent_logs {
            let explicit_path = log.project_path.as_deref().or(log.project_id.as_deref());
            let key = if let Some(path) = explicit_path {
                normalize_project_key(path)
            } else if has_discovered_projects && agent_id == "codex" {
                // Codex request logs lack project context (no hook system to
                // provide cwd).  Attribute to the most recently active Codex
                // project — Codex typically has only one active session.
                grouped
                    .iter()
                    .max_by_key(|(_, p)| {
                        p.latest_session.as_ref().map(|s| s.at).unwrap_or_default()
                    })
                    .map(|(k, _)| k.clone())
                    .unwrap_or_else(|| "__unattributed__".to_string())
            } else if explicit_path.is_none() && has_discovered_projects {
                continue;
            } else {
                "__unattributed__".to_string()
            };
            let project = grouped.entry(key).or_insert_with(|| ProjectAggregate {
                project_id: log
                    .project_id
                    .clone()
                    .or_else(|| log.project_path.clone())
                    .unwrap_or_else(|| "__unattributed__".to_string()),
                name: log
                    .project_name
                    .clone()
                    .unwrap_or_else(|| "__unattributed__".to_string()),
                path: log.project_path.clone(),
                ..Default::default()
            });
            project.logs.push(log);
            if let Some(session_id) = log
                .correlation_id
                .as_deref()
                .and_then(|id| id.strip_prefix("thread:"))
                .or(log.conversation_id.as_deref())
                .or(log.session_id.as_deref())
            {
                project.session_ids.insert(session_id.to_owned());
            }
        }

        sessions.extend(workbench_sessions(
            agent_id,
            &discovered_sessions,
            &local,
            &agent_logs,
            now,
        ));
        let mut projects = grouped
            .into_values()
            .filter_map(|project| build_project_status(project, now))
            .collect::<Vec<_>>();
        projects.sort_by(|a, b| {
            let a_inactive = a.health == "gray";
            let b_inactive = b.health == "gray";
            a_inactive
                .cmp(&b_inactive)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        let worst = projects
            .iter()
            .max_by_key(|project| health_severity(&project.health));
        let Some(worst) = worst else {
            continue;
        };
        let health = worst.health.clone();
        let phase = worst.phase.clone();
        let hidden_project_count = projects.len().saturating_sub(MAX_PROJECTS_PER_AGENT);
        agent_groups.push(MonitorAgentGroup {
            agent_id: agent_id.to_string(),
            name: agents
                .iter()
                .find(|agent| agent.id == agent_id)
                .map(|agent| agent.name.clone())
                .unwrap_or_else(|| agent_display_name(agent_id).to_string()),
            category_name: agents
                .iter()
                .find(|agent| agent.id == agent_id)
                .map(|agent| agent.name.clone())
                .unwrap_or_else(|| agent_display_name(agent_id).to_string()),
            category_icon_b64: None,
            health,
            phase,
            projects,
            hidden_project_count,
            total_tokens: sum_tokens(&agent_logs),
            attention: None,
            attention_elapsed_ms: 0,
        });
    }

    #[cfg(windows)]
    crate::workbench::bind_claude_ide(&mut sessions);

    // ── Protocol endpoints (MSEP) — OpenClaw, future agents ──
    // Pre-group cached entries by the endpoint config's agent_id (the user's
    // category), not the payload's self-reported agent_id. This ensures
    // multiple endpoints under the same category merge into one group.
    let mut msep_by_agent: HashMap<String, Vec<(String, crate::monitor_protocol::CachedStatus)>> =
        HashMap::new();
    for (endpoint_agent_id, endpoint_name, cached) in
        crate::monitor_protocol::registry().get_all_cached_by_endpoint()
    {
        msep_by_agent
            .entry(endpoint_agent_id)
            .or_default()
            .push((endpoint_name, cached));
    }
    for (msep_agent_id, entries) in msep_by_agent {
        // Skip if a native agent already covers this agent_id.
        if agent_groups.iter().any(|g| g.agent_id == msep_agent_id) {
            continue;
        }
        let now_ts = Utc::now();
        let mut projects = Vec::new();
        for (endpoint_name, cached) in &entries {
            let payload = &cached.payload;
            if let Some(ref proj_payloads) = payload.projects {
                for proj in proj_payloads {
                    let last_activity = msep_last_activity_at(cached, proj.last_activity_at);
                    let age = now_ts
                        .signed_duration_since(last_activity)
                        .num_seconds()
                        .max(0);
                    if !msep_activity_is_visible(proj.health, &proj.phase, age) {
                        continue;
                    }
                    projects.push(MonitorProjectStatus {
                        project_id: proj.project_id.clone(),
                        name: proj.name.clone(),
                        path: None,
                        health: proj.health.as_str().to_string(),
                        phase: proj.phase.clone(),
                        status_code: None,
                        last_activity_at: last_activity.to_rfc3339(),
                        activity_age_seconds: age,
                        session_count: proj.session_count.unwrap_or(1) as usize,
                        total_tokens: 0,
                        attention: None,
                        attention_elapsed_ms: 0,
                        hook_generation: 0,
                    });
                }
            } else {
                // Endpoint doesn't provide per-project breakdown — treat
                // the endpoint itself as a single project entry so it shows
                // up under the category group.
                let last_activity = msep_last_activity_at(cached, None);
                let age = now_ts
                    .signed_duration_since(last_activity)
                    .num_seconds()
                    .max(0);
                if !msep_activity_is_visible(payload.health, &payload.phase, age) {
                    continue;
                }
                projects.push(MonitorProjectStatus {
                    project_id: format!("{}:{}", msep_agent_id, endpoint_name),
                    name: endpoint_name.clone(),
                    path: None,
                    health: payload.health.as_str().to_string(),
                    phase: payload.phase.clone(),
                    status_code: None,
                    last_activity_at: last_activity.to_rfc3339(),
                    activity_age_seconds: age,
                    session_count: 1,
                    total_tokens: 0,
                    attention: None,
                    attention_elapsed_ms: 0,
                    hook_generation: 0,
                });
            }
        }
        if projects.is_empty() {
            continue;
        }
        projects.sort_by(|a, b| {
            let a_inactive = a.health == "gray";
            let b_inactive = b.health == "gray";
            a_inactive
                .cmp(&b_inactive)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        let first_payload = &entries[0].1.payload;
        let Some(worst) = projects.iter().max_by_key(|p| health_severity(&p.health)) else {
            continue;
        };
        let health = worst.health.clone();
        let phase = worst.phase.clone();
        let hidden_project_count = projects.len().saturating_sub(MAX_PROJECTS_PER_AGENT);
        let (cat_name, cat_icon) =
            crate::monitor_protocol::registry().category_info(&msep_agent_id);
        let default_name = agent_display_name(&msep_agent_id).to_string();
        agent_groups.push(MonitorAgentGroup {
            agent_id: msep_agent_id,
            name: agents
                .iter()
                .find(|a| a.id == first_payload.agent_id)
                .map(|a| a.name.clone())
                .unwrap_or_else(|| default_name.clone()),
            category_name: cat_name.unwrap_or_else(|| {
                agents
                    .iter()
                    .find(|a| a.id == first_payload.agent_id)
                    .map(|a| a.name.clone())
                    .unwrap_or(default_name)
            }),
            category_icon_b64: cat_icon,
            health,
            phase,
            projects,
            hidden_project_count,
            total_tokens: 0,
            attention: None,
            attention_elapsed_ms: 0,
        });
    }

    if let Some(sound) = apply_attention_windows(&mut agent_groups) {
        let preferences = tray::load_preferences().monitor_widget;
        if crate::monitor_sound::enabled(&preferences, sound) {
            crate::monitor_sound::play(sound, preferences.sound_volume);
        }
    }

    let mut summary = MonitorSummary::default();
    summary.total_tokens = agent_groups.iter().map(|agent| agent.total_tokens).sum();
    for agent in &agent_groups {
        match agent.health.as_str() {
            "blue" => summary.blue += 1,
            "green" => summary.green += 1,
            "amber" => summary.amber += 1,
            "red" => summary.red += 1,
            _ => summary.gray += 1,
        }
    }

    // Cache agent count so sync_window can size the strip dynamically.
    AGENT_COUNT_CACHE.store(agent_groups.len() as u64, Ordering::Relaxed);

    let snapshot = MonitorSnapshot {
        gateway_running,
        agents: agent_groups,
        sessions,
        summary,
        checked_at: Utc::now().to_rfc3339(),
    };

    // Store in cache before returning.
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((Instant::now(), snapshot.clone()));
    }

    Ok(snapshot)
}

pub(crate) fn session_activity_snapshot() -> Vec<LocalSession> {
    session_inventory(false)
}

pub(crate) fn session_inventory(refresh: bool) -> Vec<LocalSession> {
    let cache = SESSION_ACTIVITY_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock() {
        if let Some((checked_at, activities)) = guard.as_ref() {
            if !refresh && checked_at.elapsed() < SESSION_ACTIVITY_CACHE_TTL {
                return activities.clone();
            }
        }
    }
    let activities = dirs::home_dir()
        .map(|home| {
            let mut sessions = discover_local_sessions(&home);
            crate::workbench::load_session_titles(&home, &mut sessions);
            sessions
        })
        .unwrap_or_default();
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((Instant::now(), activities.clone()));
    }
    activities
}

/// Event sent to every window when the monitor's picture of the world has
/// changed, so they refresh now instead of at their next poll.
pub const MONITOR_CHANGED_EVENT: &str = "monitor-changed";

static NOTIFY_APP: OnceLock<AppHandle> = OnceLock::new();
static NOTIFY_PENDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Give the status engine a way to reach the windows. Called once at startup.
pub fn attach_app(app: &AppHandle) {
    let _ = NOTIFY_APP.set(app.clone());
}

fn invalidate_snapshot_cache() {
    if let Some(cache) = SNAPSHOT_CACHE.get() {
        if let Ok(mut cached) = cache.lock() {
            *cached = None;
        }
    }
}

/// Something that feeds the monitor changed (a hook event, a proxied
/// request, a pushed status). Bursts are coalesced: agents emit several
/// events within milliseconds and one refresh covers them all.
pub fn notify_changed() {
    let Some(app) = NOTIFY_APP.get() else {
        // No windows yet (startup, tests): just make the next read fresh.
        invalidate_snapshot_cache();
        return;
    };
    if NOTIFY_PENDING.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(150)).await;
        // Clear the flag first so an event arriving during the refresh
        // schedules another one rather than being lost.
        NOTIFY_PENDING.store(false, Ordering::SeqCst);
        invalidate_snapshot_cache();
        let _ = tauri::Emitter::emit(&app, MONITOR_CHANGED_EVENT, ());
    });
}

/// Store a hook-derived activity and report whether it changed what the
/// monitor would show (most tool events repeat the state already known).
fn store_hook_activity(
    activities: &OnceLock<Mutex<HashMap<String, AgentSessionActivity>>>,
    session_id: String,
    activity: AgentSessionActivity,
) {
    let Ok(mut activities) = activities.get_or_init(|| Mutex::new(HashMap::new())).lock() else {
        return;
    };
    let changed = activities.get(&session_id).is_none_or(|previous| {
        previous.state != activity.state
            || previous.phase != activity.phase
            || previous.hook_generation != activity.hook_generation
    });
    activities.insert(session_id, activity);
    drop(activities);
    if changed {
        notify_changed();
    }
}

pub fn record_claude_hook_event(event: ClaudeHookEvent) {
    let Some((state, phase)) = classify_claude_hook_event(&event) else {
        return;
    };
    // Bump generation on turn-boundary events so the attention tracker
    // can distinguish "new turn, same terminal colour" from "same turn".
    if matches!(
        event.event_name.as_str(),
        "UserPromptSubmit" | "SessionStart"
    ) {
        CLAUDE_HOOK_GENERATION.fetch_add(1, Ordering::SeqCst);
    }
    let generation = CLAUDE_HOOK_GENERATION.load(Ordering::SeqCst);
    let project_path = find_project_root(std::path::Path::new(&event.cwd));
    let Some(project_name) = project_path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
    else {
        return;
    };
    let activity = AgentSessionActivity {
        agent_id: "claude".into(),
        session_id: event.session_id.clone(),
        project_path,
        project_name,
        state,
        phase: phase.into(),
        last_activity_at: Utc::now(),
        hook_generation: generation,
    };
    store_hook_activity(&CLAUDE_HOOK_ACTIVITY, event.session_id, activity);
}

pub(crate) fn classify_claude_hook_event(
    event: &ClaudeHookEvent,
) -> Option<(AgentSessionState, &'static str)> {
    match event.event_name.as_str() {
        "PermissionRequest" => Some((
            AgentSessionState::WaitingPermission,
            "waiting_for_permission",
        )),
        "Notification" if event.notification_type.as_deref() == Some("permission_prompt") => {
            Some((
                AgentSessionState::WaitingPermission,
                "waiting_for_permission",
            ))
        }
        "UserPromptSubmit" | "PostToolUse" => Some((AgentSessionState::Running, "running")),
        "PostToolUseFailure" => Some((AgentSessionState::Running, "running_tool")),
        "StopFailure" => Some((AgentSessionState::Failed, "request_error")),
        // Stop is only a candidate turn boundary; background shells and
        // monitors may continue without user input. SessionEnd is definitive.
        "SessionEnd" => Some((AgentSessionState::Completed, "completed")),
        _ => None,
    }
}

pub(crate) fn claude_hook_activity_snapshot() -> Vec<AgentSessionActivity> {
    CLAUDE_HOOK_ACTIVITY
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .map(|activities| activities.values().cloned().collect())
        .unwrap_or_default()
}

pub fn record_codex_hook_event(event: CodexHookEvent) {
    let Some((state, phase)) = classify_codex_hook_event(&event) else {
        return;
    };
    if event.event_name == "UserPromptSubmit" {
        CODEX_HOOK_GENERATION.fetch_add(1, Ordering::SeqCst);
    }
    let generation = CODEX_HOOK_GENERATION.load(Ordering::SeqCst);
    let project_path = find_project_root(std::path::Path::new(&event.cwd));
    let Some(project_name) = project_path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
    else {
        return;
    };
    let activity = AgentSessionActivity {
        agent_id: "codex".into(),
        session_id: event.session_id.clone(),
        project_path,
        project_name,
        state,
        phase: phase.into(),
        last_activity_at: Utc::now(),
        hook_generation: generation,
    };
    store_hook_activity(&CODEX_HOOK_ACTIVITY, event.session_id, activity);
}

pub(crate) fn classify_codex_hook_event(
    event: &CodexHookEvent,
) -> Option<(AgentSessionState, &'static str)> {
    match event.event_name.as_str() {
        // Opening an old thread emits SessionStart even if no turn is started.
        "UserPromptSubmit" => Some((AgentSessionState::Running, "running")),
        "PreToolUse" | "PostToolUse" => Some((AgentSessionState::Running, "running_tool")),
        "PermissionRequest" => Some((
            AgentSessionState::WaitingPermission,
            "waiting_for_permission",
        )),
        "SessionEnd" => Some((AgentSessionState::Completed, "completed")),
        _ => None,
    }
}

#[test]
fn codex_resume_alone_never_locks_the_composer() {
    let mut event = CodexHookEvent {
        event_name: "SessionStart".into(),
        session_id: "test".into(),
        cwd: "test".into(),
        tool_name: None,
    };
    assert_eq!(classify_codex_hook_event(&event), None);
    event.event_name = "UserPromptSubmit".into();
    assert_eq!(
        classify_codex_hook_event(&event),
        Some((AgentSessionState::Running, "running"))
    );
}

pub(crate) fn codex_hook_activity_snapshot() -> Vec<AgentSessionActivity> {
    CODEX_HOOK_ACTIVITY
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .map(|activities| activities.values().cloned().collect())
        .unwrap_or_default()
}

pub(crate) fn chat_busy(session: &LocalSession) -> bool {
    let a = &session.activity;
    let hooks = match a.agent_id.as_str() {
        "claude" => claude_hook_activity_snapshot(),
        "codex" => codex_hook_activity_snapshot(),
        _ => return false,
    };
    hooks
        .iter()
        .filter(|h| h.session_id == a.session_id && h.project_path == a.project_path)
        .any(|h| {
            h.last_activity_at >= a.last_activity_at && !agentacle_core::session_chat::idle(h.state)
        })
}

pub(crate) fn workbench_sessions(
    agent_id: &str,
    activities: &[AgentSessionActivity],
    local: &[LocalSession],
    logs: &[&RequestLog],
    now: DateTime<Utc>,
) -> Vec<crate::workbench::WorkbenchSession> {
    use crate::workbench::{SessionAction, WorkbenchSession};
    use agentacle_core::terminal::TerminalSession;

    // Keep the latest lifecycle event per conversation, even when another
    // conversation in this repository has a more recent event.
    #[cfg(windows)]
    let codex_paths: HashMap<_, _> = local
        .iter()
        .filter(|s| s.activity.agent_id == "codex")
        .map(|s| {
            let path = &s.activity.project_path;
            (
                (
                    s.activity.session_id.as_str(),
                    normalize_project_key(&path.to_string_lossy().replace('/', "\\")),
                ),
                path,
            )
        })
        .collect();
    let mut latest = HashMap::new();
    for activity in activities.iter().filter(|s| s.agent_id == agent_id) {
        #[cfg(windows)]
        let path = if agent_id == "codex" {
            // Codex hooks and the transcript can spell the same Windows
            // directory differently. Keep the inventory's path for targeting.
            codex_paths
                .get(&(
                    activity.session_id.as_str(),
                    normalize_project_key(
                        &activity.project_path.to_string_lossy().replace('/', "\\"),
                    ),
                ))
                .copied()
                .unwrap_or(&activity.project_path)
        } else {
            &activity.project_path
        };
        #[cfg(not(windows))]
        let path = &activity.project_path;
        let key = (path, &activity.session_id);
        let current = latest.entry(key).or_insert(activity);
        if activity.last_activity_at >= current.last_activity_at {
            *current = activity;
        }
    }
    let mut rows = Vec::new();
    for ((path, _), activity) in latest {
        let age = (now - activity.last_activity_at).num_seconds().max(0);
        let Some(status) = classify_session_status(activity.state, &activity.phase, age) else {
            continue;
        };
        let mut row = WorkbenchSession {
            agent_id: agent_id.to_owned(),
            project_id: path.to_string_lossy().into_owned(),
            trace_project_id: crate::workbench::project_key(path),
            session_id: activity.session_id.clone(),
            title: None,
            health: status.health,
            phase: status.phase,
            last_activity_at: activity.last_activity_at.to_rfc3339(),
            activity_age_seconds: age,
            action: SessionAction::Unavailable,
            local: None,
            terminal: None,
        };
        if let Some(source) = local.iter().find(|s| {
            s.activity.agent_id == agent_id
                && s.activity.project_path.as_path() == path.as_path()
                && s.activity.session_id == activity.session_id
        }) {
            row.title = source.title.clone();
            row.bind(source);
        }
        rows.push(row);
    }

    // Logs are newest first. A console can switch conversations, so only
    // its most recent explicit binding is eligible for foreground focus.
    let mut seen = HashSet::new();
    for log in logs {
        let Some(id) = log.session_id.as_deref() else {
            continue;
        };
        if !seen.insert(id) || !TerminalSession::is_live(id) {
            continue;
        }
        let Some(project) = log.project_path.as_ref().or(log.project_id.as_ref()) else {
            continue;
        };
        let key = normalize_project_key(project);
        if let Some(row) = rows.iter_mut().find(|row| {
            normalize_project_key(&row.project_id) == key
                && log
                    .correlation_id
                    .as_deref()
                    .and_then(|id| id.strip_prefix("thread:"))
                    .or(log.conversation_id.as_deref())
                    == Some(row.session_id.as_str())
        }) {
            if row.terminal.is_none() {
                row.terminal = Some(id.to_owned());
                row.action = SessionAction::Terminal;
            }
            continue;
        }
        let age = (now - log.created_at).num_seconds().max(0);
        if let Some(status) = classify_request_status(log.status_code, age) {
            rows.push(WorkbenchSession {
                agent_id: agent_id.to_owned(),
                project_id: project.clone(),
                trace_project_id: crate::workbench::project_key(std::path::Path::new(project)),
                session_id: id.to_owned(),
                title: None,
                health: status.health,
                phase: status.phase,
                last_activity_at: log.created_at.to_rfc3339(),
                activity_age_seconds: age,
                action: SessionAction::Terminal,
                terminal: Some(id.to_owned()),
                local: None,
            });
        }
    }
    rows
}

pub(crate) fn build_project_status(
    project: ProjectAggregate<'_>,
    now: DateTime<Utc>,
) -> Option<MonitorProjectStatus> {
    let session_candidate = project.latest_session.as_ref().and_then(|session| {
        let age = now.signed_duration_since(session.at).num_seconds().max(0);
        classify_session_status(session.state, &session.phase, age)
            .map(|status| (status, session.at, None))
    });
    let log_candidate = project
        .logs
        .iter()
        .copied()
        .filter_map(|log| {
            let age = now
                .signed_duration_since(log.created_at)
                .num_seconds()
                .max(0);
            classify_request_status(log.status_code, age)
                .map(|status| (status, log.created_at, log.status_code))
        })
        .max_by_key(|(_, at, _)| *at);
    let (classified, last_activity_at, status_code) =
        select_project_candidate(session_candidate, log_candidate)?;
    let age = now
        .signed_duration_since(last_activity_at)
        .num_seconds()
        .max(0);
    Some(MonitorProjectStatus {
        project_id: project.project_id,
        name: project.name,
        path: project.path,
        health: classified.health.to_string(),
        phase: classified.phase.to_string(),
        status_code,
        last_activity_at: last_activity_at.to_rfc3339(),
        activity_age_seconds: age,
        session_count: project.session_ids.len().max(1),
        total_tokens: sum_tokens(&project.logs),
        attention: None,
        attention_elapsed_ms: 0,
        hook_generation: project
            .latest_session
            .as_ref()
            .map(|s| s.hook_generation)
            .unwrap_or(0),
    })
}

pub(crate) fn select_project_candidate(
    session: Option<StatusCandidate>,
    log: Option<StatusCandidate>,
) -> Option<StatusCandidate> {
    match (session, log) {
        // A successful request can be followed by tools and further requests.
        (Some(session), Some(_)) if matches!(session.0.health, "blue" | "amber") => Some(session),
        (Some(session), Some(log)) if log.1 > session.1 => Some(log),
        (Some(session), _) => Some(session),
        (None, Some(log)) => Some(log),
        (None, None) => None,
    }
}

pub(crate) fn apply_attention_windows(
    agent_groups: &mut [MonitorAgentGroup],
) -> Option<crate::monitor_sound::MonitorSound> {
    let now = Instant::now();
    let Ok(mut tracked) = ATTENTION_TRACKER
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
    else {
        return None;
    };
    let mut visible_keys = HashSet::new();
    let mut selected_sound = None;
    let cold_start = tracked.is_empty();

    for agent in agent_groups.iter_mut() {
        for project in &mut agent.projects {
            let key = format!("{}:{}", agent.agent_id, project.project_id);
            visible_keys.insert(key.clone());
            let muted = crate::workbench::project_mute(
                project.project_id.clone(),
                agent.agent_id.clone(),
                None,
            )
            .unwrap_or(false);
            let sound_before = selected_sound;
            let initial_attention = recent_terminal_attention(
                &project.health,
                &project.phase,
                project.activity_age_seconds,
            )
            .map(|(kind, duration, elapsed)| AttentionWindow {
                kind,
                started_at: now.checked_sub(elapsed).unwrap_or(now),
                duration,
            });
            // On cold start, if the project is already in a terminal state,
            // mark it as alerted so we don't double-fire on the first poll.
            let initial_alerted = if cold_start && initial_attention.is_some() {
                Some(project.health.clone())
            } else {
                None
            };
            let entry = tracked.entry(key).or_insert_with(|| TrackedProjectState {
                health: project.health.clone(),
                last_activity_at: project.last_activity_at.clone(),
                attention: initial_attention,
                alerted_health: initial_alerted,
                last_hook_generation: project.hook_generation,
            });

            // ── Generation-based re-trigger ──
            // When a new conversation turn begins (UserPromptSubmit bumps
            // the generation), force re-evaluation even if health stayed
            // the same terminal colour (e.g. two consecutive errors).
            let generation_changed =
                project.hook_generation > 0 && project.hook_generation > entry.last_hook_generation;
            if generation_changed {
                entry.alerted_health = None;
            }
            let new_error_activity = project.health == "red"
                && !entry.last_activity_at.is_empty()
                && project.last_activity_at != entry.last_activity_at;
            if new_error_activity {
                entry.alerted_health = None;
            }

            // ── Sound: health changed → standard transition sound ──
            if let Some(sound) =
                audible_status_transition(&entry.health, &project.health, &project.phase)
            {
                if selected_sound.is_none_or(|current: crate::monitor_sound::MonitorSound| {
                    sound.priority() > current.priority()
                }) {
                    selected_sound = Some(sound);
                }
            }

            // ── Flash: standard transition from active → terminal ──
            if let Some((kind, duration)) =
                terminal_attention_transition(&entry.health, &project.health, &project.phase)
            {
                entry.attention = Some(AttentionWindow {
                    kind,
                    started_at: now,
                    duration,
                });
                entry.alerted_health = Some(project.health.clone());
            } else if matches!(project.health.as_str(), "blue" | "amber") {
                // Active work clears any lingering attention and resets
                // the alerted flag so the next terminal state re-triggers.
                entry.attention = None;
                entry.alerted_health = None;
            } else if !matches!(project.health.as_str(), "blue" | "amber")
                && entry.alerted_health.as_deref() != Some(project.health.as_str())
            {
                // Re-trigger: same terminal health returned after an
                // intermediate different state (e.g. red→blue→red) or a
                // new conversation turn bumped the hook generation.
                if let Some((kind, duration)) =
                    terminal_attention_transition("blue", &project.health, &project.phase)
                {
                    entry.attention = Some(AttentionWindow {
                        kind,
                        started_at: now,
                        duration,
                    });
                    entry.alerted_health = Some(project.health.clone());
                    // Also trigger sound for re-entry into a terminal state.
                    if let Some(sound) =
                        audible_status_transition("blue", &project.health, &project.phase)
                    {
                        if selected_sound.is_none_or(
                            |current: crate::monitor_sound::MonitorSound| {
                                sound.priority() > current.priority()
                            },
                        ) {
                            selected_sound = Some(sound);
                        }
                    }
                }
            }
            entry.health.clone_from(&project.health);
            entry.last_activity_at.clone_from(&project.last_activity_at);
            entry.last_hook_generation = project.hook_generation;
            if muted {
                selected_sound = sound_before;
                entry.attention = None;
                continue;
            }

            if let Some(attention) = entry.attention.as_ref() {
                let elapsed = now.duration_since(attention.started_at);
                if elapsed < attention.duration {
                    project.attention = Some(attention.kind.to_string());
                    project.attention_elapsed_ms = elapsed.as_millis() as u64;
                } else {
                    entry.attention = None;
                }
            }
        }

        if let Some(project) = agent
            .projects
            .iter()
            .filter(|project| project.attention.is_some())
            .max_by_key(|project| attention_priority(project.attention.as_deref()))
        {
            agent.attention = project.attention.clone();
            agent.attention_elapsed_ms = project.attention_elapsed_ms;
            agent.health.clone_from(&project.health);
            agent.phase.clone_from(&project.phase);
        }
    }

    tracked.retain(|key, _| visible_keys.contains(key));
    selected_sound
}

pub(crate) fn audible_status_transition(
    previous_health: &str,
    next_health: &str,
    next_phase: &str,
) -> Option<crate::monitor_sound::MonitorSound> {
    use crate::monitor_sound::MonitorSound;

    if previous_health == next_health {
        return None;
    }
    match (next_health, next_phase) {
        ("red", _) => Some(MonitorSound::Error),
        ("amber", _) => Some(MonitorSound::Waiting),
        ("green", _) => Some(MonitorSound::Completed),
        ("blue", _) => Some(MonitorSound::Running),
        ("gray", "cancelled") => Some(MonitorSound::Cancelled),
        _ => None,
    }
}

pub(crate) fn terminal_attention_transition(
    previous_health: &str,
    next_health: &str,
    next_phase: &str,
) -> Option<(&'static str, Duration)> {
    if !matches!(previous_health, "blue" | "amber") {
        return None;
    }
    match (next_health, next_phase) {
        ("green", _) => Some(("completed", COMPLETED_ATTENTION_DURATION)),
        ("red", _) => Some(("error", ERROR_ATTENTION_DURATION)),
        ("gray", "cancelled") => Some(("cancelled", CANCELLED_ATTENTION_DURATION)),
        _ => None,
    }
}

pub(crate) fn recent_terminal_attention(
    health: &str,
    phase: &str,
    activity_age_seconds: i64,
) -> Option<(&'static str, Duration, Duration)> {
    let elapsed = Duration::from_secs(activity_age_seconds.max(0) as u64);
    let (kind, duration) = match (health, phase) {
        ("green", _) => ("completed", COMPLETED_ATTENTION_DURATION),
        ("red", _) => ("error", ERROR_ATTENTION_DURATION),
        ("gray", "cancelled") => ("cancelled", CANCELLED_ATTENTION_DURATION),
        _ => return None,
    };
    (elapsed < duration).then_some((kind, duration, elapsed))
}

pub(crate) fn attention_priority(attention: Option<&str>) -> u8 {
    match attention {
        Some("error") => 3,
        Some("completed") => 2,
        Some("cancelled") => 1,
        _ => 0,
    }
}

pub(crate) fn normalize_project_key(path: &str) -> String {
    path.trim_end_matches(['/', '\\']).to_lowercase()
}

pub(crate) fn sum_tokens(logs: &[&agentacle_core::RequestLog]) -> i64 {
    logs.iter()
        .map(|log| log.input_tokens.unwrap_or(0) + log.output_tokens.unwrap_or(0))
        .sum()
}

pub(crate) fn health_severity(health: &str) -> u8 {
    match health {
        "red" => 5,
        "amber" => 4,
        "blue" => 3,
        "green" => 2,
        _ => 1,
    }
}

pub(crate) fn agent_display_name(agent_id: &str) -> &str {
    match agent_id {
        "claude" => "Claude Code",
        "codex" => "Codex",
        "workbuddy" => "WorkBuddy",
        "deepseek-harness" => "DeepSeek Harness",
        "deepseek" => "DeepSeek",
        "codebuddy" => "CodeBuddy",
        "openclaw" => "OpenClaw",
        "gemini" => "Gemini CLI",
        _ => agent_id,
    }
}
