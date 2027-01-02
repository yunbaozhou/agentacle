use crate::monitor_widget::{chat_busy, session_activity_snapshot, session_inventory};
use agentacle_core::{
    session_chat::{self as chat, History, Output},
    session_link::{SessionInput, SessionScreen},
    AgentSessionState, LocalSession, ProviderStore, RuntimeStore,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::PathBuf,
    process::Stdio,
    sync::{LazyLock, Mutex},
    time::Duration,
};
use tauri::{ipc::Channel, AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};
use tokio::{
    io::{AsyncReadExt, BufReader},
    process::Command,
    sync::oneshot,
};

mod attachments;
mod claude_desktop;
#[cfg(windows)]
mod codex_questions;
mod codex_queue;
mod harness;
mod interactive;
mod projects;
pub mod references;
pub(crate) mod route;
pub use projects::*;
mod live;
pub(crate) use live::note_hook;
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    agent_id: String,
    project_id: String,
    session_id: String,
}

pub const WINDOW_LABEL: &str = "session_chat";
// The first request can arrive before React subscribes. Keep identifiers out of URLs and storage.
#[derive(Serialize)]
#[serde(untagged)]
pub enum ChatOpen {
    Existing(Target),
    New { create: bool },
}
static PENDING: Mutex<Option<ChatOpen>> = Mutex::new(None);

#[tauri::command]
pub async fn open_chat(app: AppHandle, target: Option<Target>, create: Option<bool>) -> Result<()> {
    *PENDING.lock().map_err(|_| "unavailable")? = if create == Some(true) {
        Some(ChatOpen::New { create: true })
    } else {
        target.map(ChatOpen::Existing)
    };
    let window = match app.get_webview_window(WINDOW_LABEL) {
        Some(window) => window,
        None => {
            let title = match crate::tray::get_locale().as_deref() {
                Some("en") => "Conversations",
                Some("ja") => "会話一覧",
                _ => "会话中心",
            };
            WebviewWindowBuilder::new(
                &app,
                WINDOW_LABEL,
                WebviewUrl::App("index.html?window=session-chat".into()),
            )
            .title(format!("{title} · Agentacle"))
            .disable_drag_drop_handler()
            .inner_size(1120.0, 760.0)
            .min_inner_size(520.0, 540.0)
            .build()
            .map_err(|_| "unavailable")?
        }
    };
    window.show().map_err(|_| "unavailable")?;
    window.unminimize().map_err(|_| "unavailable")?;
    window.set_focus().map_err(|_| "unavailable")?;
    app.emit_to(WINDOW_LABEL, "chat-open", ())
        .map_err(|_| "unavailable")
}

#[tauri::command]
pub async fn chat_target() -> Result<Option<ChatOpen>> {
    let mut pending = PENDING.lock().map_err(|_| "unavailable")?.take();
    if let Some(ChatOpen::Existing(target)) = &mut pending {
        if let Some(key) = target.project_id.strip_prefix("trace:") {
            let sessions = tauri::async_runtime::spawn_blocking(session_activity_snapshot)
                .await
                .map_err(|_| "unavailable")?;
            target.project_id = trace_project(target, key, sessions.iter().map(|s| &s.activity))?;
        }
    }
    Ok(pending)
}

// Only the conversation window resolves an opaque trace key to its local path.
fn trace_project<'a>(
    target: &Target,
    key: &str,
    sessions: impl Iterator<Item = &'a agentacle_core::AgentSessionActivity>,
) -> Result<String> {
    let mut matches = sessions.filter(|s| {
        s.agent_id == target.agent_id
            && s.session_id == target.session_id
            && crate::workbench::project_key(&s.project_path) == key
    });
    let project = &matches.next().ok_or("unavailable")?.project_path;
    if matches.next().is_some() {
        return Err("unavailable");
    }
    Ok(project.to_string_lossy().into_owned())
}

#[test]
fn trace_jump_requires_one_matching_agent_project_and_session() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("a/repo");
    let key = crate::workbench::project_key(&path);
    let target = Target {
        agent_id: "codex".into(),
        session_id: "thread".into(),
        project_id: format!("trace:{key}"),
    };
    let row = agentacle_core::AgentSessionActivity {
        agent_id: target.agent_id.clone(),
        session_id: target.session_id.clone(),
        project_path: path.clone(),
        project_name: "repo".into(),
        state: AgentSessionState::Completed,
        phase: "completed".into(),
        last_activity_at: chrono::Utc::now(),
        hook_generation: 0,
    };
    let other = agentacle_core::AgentSessionActivity {
        project_path: temp.path().join("b/repo"),
        ..row.clone()
    };
    let rows = [&other, &row];
    assert_eq!(
        trace_project(&target, &key, rows.into_iter()).unwrap(),
        path.to_string_lossy()
    );
    assert!(trace_project(&target, &key, [&other].into_iter()).is_err());
    assert!(trace_project(&target, &key, [&row, &row].into_iter()).is_err());
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    trace_project_id: Option<String>,
    #[serde(flatten)]
    target: Target,
    title: Option<String>,
    project_name: String,
    last_activity_at: String,
    outcome: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    claude_desktop: Option<claude_desktop::Source>,
    /// A terminal `agt` bridges is running this conversation: messages can
    /// be typed straight into it. The id only lets the window keep its
    /// selection when a terminal row turns into its conversation.
    terminal_id: Option<String>,
    /// The row is the terminal itself; no conversation is tied to it yet.
    terminal: bool,
}

async fn inventory(refresh: bool) -> Result<Vec<Entry>> {
    tauri::async_runtime::spawn_blocking(move || {
        let home = dirs::home_dir();
        let mut desktop = claude_desktop::Index::load();
        let mut entries = session_inventory(refresh)
            .into_iter()
            .map(|mut s| {
                let claude_desktop = desktop.link(&mut s);
                let title =
                    if s.title.is_none() || s.title.as_ref() == Some(&s.activity.project_name) {
                        home.as_deref()
                            .and_then(|home| agentacle_core::session_trace::chat_title(home, &s))
                    } else {
                        None
                    };
                let a = s.activity;
                Entry {
                    trace_project_id: Some(crate::workbench::project_key(&a.project_path)),
                    target: Target {
                        agent_id: a.agent_id,
                        project_id: a.project_path.to_string_lossy().into_owned(),
                        session_id: a.session_id,
                    },
                    title: title.or(s.title),
                    claude_desktop,
                    project_name: a.project_name,
                    last_activity_at: a.last_activity_at.to_rfc3339(),
                    // The live monitor drops old sessions after its visibility timeout.
                    outcome: match a.state {
                        agentacle_core::AgentSessionState::Completed => Some("completed"),
                        agentacle_core::AgentSessionState::Failed => Some("failed"),
                        _ => None,
                    },
                    terminal_id: None,
                    terminal: false,
                }
            })
            .collect::<Vec<Entry>>();
        entries.extend(desktop.missing());
        entries
    })
    .await
    .map_err(|_| "unavailable")
}

#[tauri::command]
pub async fn chat_sessions(refresh: bool) -> Result<Vec<Entry>> {
    // Terminals first: tying one to a conversation it has just named
    // re-reads the inventory this list is built from.
    let terminals = live::bound_terminals().await;
    let mut entries = inventory(refresh).await?;
    for terminal in terminals {
        let id = Some(terminal.descriptor.session_id.clone());
        if let Some(entry) = entries
            .iter_mut()
            .find(|entry| terminal.serves(&entry.target))
        {
            entry.terminal_id = id;
            continue;
        }
        let descriptor = terminal.descriptor;
        // Not tied to a listed conversation (nothing sent yet, an agent
        // without readable history, or one using its own login): still
        // reachable, as the terminal itself.
        let cwd = PathBuf::from(&descriptor.cwd);
        entries.push(Entry {
            trace_project_id: None,
            target: Target {
                agent_id: descriptor.agent_id,
                project_id: descriptor.project_path.unwrap_or(descriptor.cwd),
                session_id: descriptor.session_id,
            },
            title: None,
            project_name: descriptor.project_name.unwrap_or_else(|| {
                cwd.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default()
            }),
            last_activity_at: descriptor.started_at.to_rfc3339(),
            outcome: None,
            claude_desktop: None,
            terminal_id: id,
            terminal: true,
        });
    }
    Ok(entries)
}

fn resolve(target: &Target) -> Result<(PathBuf, LocalSession)> {
    let home = dirs::home_dir().ok_or("unavailable")?;
    let sessions = session_activity_snapshot();
    let mut matches = sessions.iter().filter(|s| {
        let a = &s.activity;
        a.agent_id == target.agent_id
            && a.session_id == target.session_id
            && a.project_path.to_string_lossy() == target.project_id
    });
    let source = matches.next().ok_or("unavailable")?;
    if matches.next().is_some() {
        return Err("unavailable");
    }
    let session = chat::recheck(&home, source).ok_or("unavailable")?;
    Ok((home, session))
}

pub(crate) fn workbuddy_url(project_id: String, session_id: String) -> Option<String> {
    let target = Target {
        agent_id: "workbuddy".into(),
        project_id,
        session_id,
    };
    let (_, session) = resolve(&target).ok()?;
    crate::workbench::workbuddy_thread_url(&session.activity.session_id)
}

fn native(s: &LocalSession, fresh: bool) -> Result<Command> {
    let a = &s.activity;
    if !fresh && a.agent_id == "workbuddy" {
        crate::workbench::workbuddy_thread_url(&a.session_id).ok_or("unavailable")?;
        if !s.cwd.is_absolute()
            || !s.cwd.is_dir()
            || s.file.file_stem() != Some(a.session_id.as_ref())
        {
            return Err("workbuddyOpen");
        }
        if matches!(
            a.state,
            AgentSessionState::Running | AgentSessionState::Retrying
        ) {
            return Err("busy");
        }
        if !chat::idle(a.state) {
            return Err("workbuddyOpen");
        }
        let mut command = projects::executable(&a.agent_id).map_err(|_| "workbuddyOpen")?;
        command.arg("--resume").arg(&a.session_id);
        return Ok(command);
    }
    if a.agent_id != "workbuddy"
        && chat::arguments(&a.agent_id, (!fresh).then_some(&a.session_id)).is_none()
    {
        return Err("unsupported");
    }
    if !s.cwd.is_absolute() || !s.cwd.is_dir() {
        return Err("directory");
    }
    if !fresh && (!chat::idle(a.state) || chat_busy(s)) {
        return Err("busy");
    }
    projects::executable(&a.agent_id)
}

/// `agt`, when this conversation has been running through an Agentacle
/// gateway. Continuing it with the bare official CLI would move it onto the
/// agent's own login: another provider, account and bill, or no login at
/// all. A conversation with no such record keeps starting the official CLI.
fn through_runtime(app: &AppHandle, target: &Target) -> Result<Option<PathBuf>> {
    if !matches!(target.agent_id.as_str(), "claude" | "codex") {
        return Ok(None);
    }
    let served = crate::v2::cached_open_store()
        .map_err(|_| "runtimeUnavailable")?
        .gateway_served(&target.agent_id, &target.session_id)
        .map_err(|_| "runtimeUnavailable")?;
    if served {
        return agt_exe(app).map(Some).ok_or("launcherMissing");
    }
    Ok(None)
}

fn chat_launcher(
    launcher: Option<PathBuf>,
    mode: crate::tray::AgentLaunchMode,
    selected: Option<&str>,
) -> Result<Option<PathBuf>> {
    if let Some(id) = selected {
        if mode != crate::tray::AgentLaunchMode::Agentacle || id.trim().is_empty() {
            return Err("runtimeUnavailable");
        }
    }
    if mode == crate::tray::AgentLaunchMode::Agentacle && launcher.is_none() {
        return Err("launcherMissing");
    }
    Ok(launcher)
}

/// The `agt` shipped with this app: bundled as a resource in an installed
/// build, next to the executable in a development build.
fn agt_exe(app: &AppHandle) -> Option<PathBuf> {
    let name = if cfg!(windows) { "agt.exe" } else { "agt" };
    let bundled = app
        .path()
        .resource_dir()
        .ok()
        .map(|dir| dir.join("resources").join("binaries").join(name));
    let sibling = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.join(name)));
    let shim = agentacle_takeover::shim_dir()
        .ok()
        .map(|dir| dir.join(name));
    // In development the installer resource can predate the current CLI
    // and lack support for project-specific plans.
    let candidates = if cfg!(debug_assertions) {
        [sibling, bundled, shim]
    } else {
        [bundled, sibling, shim]
    };
    candidates
        .into_iter()
        .flatten()
        .find(|path| path.is_absolute() && path.is_file())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Plan {
    id: String,
    name: String,
    provider_id: String,
    provider: String,
    is_default: bool,
    automatic: bool,
    primary_model: Option<String>,
    models: Vec<ChatModel>,
}

#[derive(Clone, Serialize)]
struct ChatModel {
    id: String,
    name: String,
    code: String,
}

impl Plan {
    fn contains_model(&self, id: &str) -> bool {
        self.models.iter().any(|model| model.id == id)
    }
}

fn reconcile_model(choice: &mut route::Choice, plans: &[Plan], name: &str) {
    let Some(plan) = plans
        .iter()
        .find(|p| p.id == choice.runtime_id && p.provider_id == choice.provider_id)
    else {
        return;
    };
    // A deleted model must stay visibly unavailable even if the name was reused.
    if choice
        .model_id
        .as_deref()
        .is_some_and(|id| !plan.contains_model(id))
        || (choice.model_id.is_none() && plan.primary_model.as_deref() == Some(name))
    {
        return;
    }
    if let Some(model) = plan.models.iter().find(|m| m.code == name) {
        choice.model_id = Some(model.id.clone());
    }
}

fn mark_automatic_plan(plans: &mut [Plan], pinned: Option<&str>) {
    let index = match pinned {
        Some(id) => plans.iter().position(|plan| plan.id == id),
        None => plans.iter().position(|plan| plan.is_default).or(Some(0)),
    };
    if let Some(plan) = index.and_then(|i| plans.get_mut(i)) {
        plan.automatic = true;
    }
}

async fn chat_plans(target: &Target) -> Vec<Plan> {
    let agent = target.agent_id.as_str();
    if agent == harness::ID {
        return harness::plans(&target.project_id).await;
    }
    if !matches!(agent, "codex" | "claude")
        || crate::tray::agent_launch_mode(agent) != crate::tray::AgentLaunchMode::Agentacle
    {
        return Vec::new();
    }
    let Ok(store) = crate::v2::cached_open_store() else {
        return Vec::new();
    };
    // agt revalidates the provider and model at launch, including after a settings change.
    let mut plans = Vec::new();
    for plan in store.list_runtimes(agent).await.unwrap_or_default() {
        if !plan.enabled {
            continue;
        }
        let Ok(provider) = store.get_instance(&plan.provider_instance_id).await else {
            continue;
        };
        if !provider.enabled || !provider.serves_agent(agent) {
            continue;
        }
        let models: Vec<_> = store
            .list_models(&provider.id)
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
        let primary_model = plan
            .role_models
            .get(agentacle_gateway::primary_role_for_agent(agent))
            .filter(|name| !name.trim().is_empty())
            .cloned()
            .or_else(|| {
                models
                    .iter()
                    .find(|m| Some(&m.id) == plan.model_id.as_ref())
                    .map(|m| m.code.clone())
            });
        let choice = Plan {
            primary_model,
            automatic: false,
            id: plan.id,
            name: plan.name,
            provider_id: provider.id,
            provider: provider.name,
            is_default: plan.is_default,
            models,
        };
        if plan.model_id.is_none_or(|id| choice.contains_model(&id)) {
            plans.push(choice);
        }
    }
    let managed = projects::is_draft(target)
        || store
            .gateway_served(agent, &target.session_id)
            .unwrap_or(false);
    if managed {
        if let Ok(pinned) = store.project_plan(&target.project_id, agent) {
            mark_automatic_plan(&mut plans, pinned.as_deref());
        }
    }
    plans
}

#[derive(Serialize)]
pub struct View {
    #[serde(rename = "completedAt", skip_serializing_if = "Option::is_none")]
    completed_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    route: Option<route::Choice>,
    #[serde(skip_serializing_if = "Option::is_none")]
    failure: Option<&'static str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    plans: Vec<Plan>,
    #[serde(flatten)]
    history: History,
    #[serde(rename = "workbuddyModels", skip_serializing_if = "Vec::is_empty")]
    workbuddy_models: Vec<String>,
    #[serde(rename = "workbuddyModel", skip_serializing_if = "Option::is_none")]
    workbuddy_model: Option<String>,
    cwd: String,
    reason: Option<&'static str>,
    fresh: bool,
    /// Messages can be typed into the terminal this conversation runs in,
    /// whatever `reason` says about resuming it in a new process.
    live: bool,
    /// Only the terminal is known; there is no history to show.
    terminal: bool,
}

#[tauri::command]
pub async fn chat_delete(
    window: tauri::WebviewWindow,
    target: Target,
    confirmed: bool,
) -> Result<()> {
    if window.label() != WINDOW_LABEL
        || !confirmed
        || projects::is_draft(&target)
        || live::is_terminal(&target)
    {
        return Err("unavailable");
    }
    let (_lease, _stop) = acquire(&target, uuid::Uuid::new_v4())?;
    if live::find(&target).await.is_some() {
        return Err("busy");
    }
    tauri::async_runtime::spawn_blocking(move || {
        let (home, session) = resolve(&target)?;
        if chat_busy(&session)
            || !chat::idle(session.activity.state)
            || (target.agent_id == "codex" && codex_queue::occupied(&home, &target.session_id))
        {
            return Err("busy");
        }
        chat::delete_transcript(&home, &session).map_err(|_| "deleteFailed")?;
        session_inventory(true);
        crate::monitor_widget::notify_changed();
        Ok(())
    })
    .await
    .map_err(|_| "deleteFailed")?
}

#[tauri::command]
pub fn chat_open_folder(
    window: tauri::WebviewWindow,
    target: Target,
    file: Option<String>,
    project: Option<bool>,
) -> Result<()> {
    if window.label() != WINDOW_LABEL {
        return Err("unavailable");
    }
    let path = if project == Some(true) && projects::is_draft(&target) {
        agentacle_core::find_project_root(&projects::directory(&target)?)
    } else if project == Some(true) {
        resolve(&target)?.1.activity.project_path
    } else if projects::is_draft(&target) {
        projects::directory(&target)?
    } else {
        resolve(&target)?.1.cwd
    };
    let reveal = file.is_some();
    let path = if let Some(name) = file {
        references::reference_file(&path, &name).ok_or("directory")?
    } else {
        path
    };
    if !path.is_absolute() || (!reveal && !path.is_dir()) {
        return Err("directory");
    }
    #[cfg(windows)]
    let program = "explorer.exe";
    #[cfg(windows)]
    let path = path
        .to_str()
        .and_then(|s| s.strip_prefix(r"\\?\"))
        .map(PathBuf::from)
        .unwrap_or(path);
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(not(any(windows, target_os = "macos")))]
    let program = "xdg-open";
    let mut command = std::process::Command::new(program);
    #[cfg(windows)]
    if reveal {
        command.arg("/select,");
    }
    #[cfg(target_os = "macos")]
    if reveal {
        command.arg("-R");
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    let path = if reveal {
        path.parent().ok_or("directory")?
    } else {
        path.as_path()
    };
    command.arg(path).spawn().map_err(|_| "directory")?;
    Ok(())
}

#[tauri::command]
pub async fn chat_trace_logs(target: Target) -> Result<Vec<agentacle_core::RequestLog>> {
    tauri::async_runtime::spawn_blocking(move || {
        let (_, session) = resolve(&target)?;
        let a = session.activity;
        let mut rows = crate::v2::cached_open_store()
            .and_then(|store| store.conversation_requests(&a.agent_id, &a.session_id))
            .map_err(|_| "unavailable")?;
        for row in &mut rows {
            row.error_message = None;
            row.turn_name = None;
            row.conversation_name = None;
            row.activity_name = None;
        }
        Ok(rows)
    })
    .await
    .map_err(|_| "unavailable")?
}

#[tauri::command]
pub async fn chat_history(target: Target) -> Result<View> {
    if projects::is_draft(&target) {
        return Ok(View {
            completed_at: None,
            plans: chat_plans(&target).await,
            route: None,
            failure: None,
            history: History::default(),
            cwd: projects::directory(&target)?.to_string_lossy().into_owned(),
            workbuddy_models: projects::models(&target.agent_id),
            workbuddy_model: None,
            reason: None,
            fresh: true,
            live: false,
            terminal: false,
        });
    }
    if live::is_terminal(&target) {
        let descriptor = live::find(&target).await.ok_or("unavailable")?;
        return Ok(View {
            completed_at: None,
            plans: Vec::new(),
            route: None,
            failure: None,
            history: History::default(),
            cwd: descriptor.cwd,
            workbuddy_models: Vec::new(),
            workbuddy_model: None,
            reason: None,
            fresh: false,
            live: true,
            terminal: true,
        });
    }
    let live = live::find(&target).await.is_some();
    let plans = chat_plans(&target).await;
    tauri::async_runtime::spawn_blocking(move || {
        let (home, s) = resolve(&target)?;
        let codex_writer =
            s.activity.agent_id == "codex" && codex_queue::occupied(&home, &s.activity.session_id);
        let reason = if codex_writer {
            native(&s, true).err().or(Some("codexLocked"))
        } else {
            native(&s, false).err()
        };
        let mut history = chat::history(&home, &s).map_err(|_| "unavailable")?;
        if !cfg!(windows) || live || s.codex_cli || !codex_writer {
            history.pending_questions.clear();
        }
        #[cfg(windows)]
        codex_questions::remove_skipped(&s.activity.session_id, &mut history);
        let workbuddy_models = projects::models(&target.agent_id);
        let workbuddy_model = history
            .workbuddy_model
            .take()
            .filter(|id| workbuddy_models.contains(id));
        let mut route = route::load(&target.agent_id, &target.session_id)?;
        if let (Some(choice), Some(name)) = (&mut route, history.client_model.as_deref()) {
            reconcile_model(choice, &plans, name);
        }
        Ok(View {
            completed_at: (s.activity.state == AgentSessionState::Completed)
                .then(|| s.activity.last_activity_at.to_rfc3339()),
            plans,
            route,
            failure: (s.activity.state == AgentSessionState::Failed).then_some(
                match s.activity.phase.as_str() {
                    "gateway_authentication_error" => "gatewayLogin",
                    "authentication_error" => "login",
                    _ => "failed",
                },
            ),
            history,
            workbuddy_models,
            workbuddy_model,
            cwd: s.cwd.to_string_lossy().into_owned(),
            reason,
            fresh: native(&s, true).is_ok(),
            live,
            terminal: false,
        })
    })
    .await
    .map_err(|_| "unavailable")?
}

/// What the terminal this conversation runs in currently shows.
#[tauri::command]
pub async fn chat_live_screen(target: Target) -> Result<SessionScreen> {
    live::screen(&target).await
}

/// Press keys in that terminal: answer a permission prompt, pick a menu
/// entry, interrupt.
#[tauri::command]
pub async fn chat_live_input(target: Target, input: SessionInput) -> Result<()> {
    live::input(&target, &input).await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveTurn {
    target: Target,
    prompt: String,
    #[serde(default)]
    attachments: Vec<attachments::File>,
    #[serde(default)]
    attachments_confirmed: bool,
}

/// Type a message into the terminal and submit it. Nothing is started: the
/// agent the user is already running receives it, so its reply arrives in
/// that terminal and in the conversation's history. Returns the redacted
/// echo to display.
#[tauri::command]
pub async fn chat_live_send(mut turn: LiveTurn) -> Result<String> {
    if turn.prompt.len() > 65536 || turn.prompt.contains('\0') {
        return Err("invalid");
    }
    let images = attachments::prepare(
        &mut turn.prompt,
        turn.attachments,
        turn.attachments_confirmed,
        &turn.target.agent_id,
    )?;
    // A terminal takes text; an image would have to be a file on disk.
    if !images.is_empty() {
        return Err("liveImages");
    }
    if turn.prompt.trim().is_empty() {
        return Err("invalid");
    }
    let message = SessionInput {
        text: Some(turn.prompt.clone()),
        submit: true,
        ..Default::default()
    };
    live::input(&turn.target, &message).await?;
    Ok(chat::mask(&turn.prompt))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Turn {
    target: Target,
    run_id: uuid::Uuid,
    prompt: String,
    trusted_cwd: Option<String>,
    after_completion: Option<String>,
    runtime_id: Option<String>,
    provider_id: Option<String>,
    model_id: Option<String>,
    workbuddy_model: Option<String>,
    fresh: bool,
    #[serde(default)]
    attachments: Vec<attachments::File>,
    #[serde(default)]
    attachments_confirmed: bool,
    #[serde(default)]
    queue_confirmed: bool,
}

#[derive(Serialize, Clone, Default)]
pub struct Progress {
    #[serde(rename = "sessionId", skip_serializing_if = "Option::is_none")]
    session_id: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    changes: Vec<chat::Activity>,
    activity: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cards: Option<Vec<interactive::Card>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    prompt: Option<String>,
    answer: String,
    tool: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Reply {
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    route_save_failed: bool,
    queued: bool,
    answer: String,
    session_id: Option<String>,
    prompt: String,
}

type Key = (String, String);
static RUNS: LazyLock<Mutex<HashMap<Key, (uuid::Uuid, oneshot::Sender<()>)>>> =
    LazyLock::new(Default::default);

struct Lease(Key);
impl Drop for Lease {
    fn drop(&mut self) {
        if let Ok(mut runs) = RUNS.lock() {
            runs.remove(&self.0);
        }
    }
}

fn acquire(target: &Target, id: uuid::Uuid) -> Result<(Lease, oneshot::Receiver<()>)> {
    let mut runs = RUNS.lock().map_err(|_| "busy")?;
    let key = (target.agent_id.clone(), target.session_id.clone());
    if runs.contains_key(&key) || runs.values().any(|(active, _)| *active == id) {
        return Err("busy");
    }
    let (tx, rx) = oneshot::channel();
    runs.insert(key.clone(), (id, tx));
    Ok((Lease(key), rx))
}

#[tauri::command]
pub async fn chat_decide(
    window: tauri::WebviewWindow,
    run_id: uuid::Uuid,
    request_id: String,
    choice: String,
    answers: Vec<String>,
    target: Option<Target>,
) -> Result<()> {
    if window.label() != WINDOW_LABEL {
        return Err("expiredDecision");
    }
    if let Some(target) = target {
        #[cfg(windows)]
        if target.agent_id == "codex"
            && target.session_id == run_id.to_string()
            && choice == "answer"
        {
            return codex_questions::submit(window, target, request_id, answers).await;
        }
        return Err("expiredDecision");
    }
    interactive::decide(
        run_id,
        request_id.parse().map_err(|_| "expiredDecision")?,
        choice,
        answers,
    )
    .await
}

#[tauri::command]
pub fn chat_stop(run_id: uuid::Uuid) {
    if let Ok(mut runs) = RUNS.lock() {
        if let Some((_, sender)) = runs.values_mut().find(|(id, _)| *id == run_id) {
            let _ = std::mem::replace(sender, oneshot::channel().0).send(());
        }
    }
}

#[tauri::command]
pub async fn chat_send(app: AppHandle, mut turn: Turn, events: Channel<Progress>) -> Result<Reply> {
    if turn.prompt.len() > 65536 || turn.prompt.contains('\0') {
        return Err("invalid");
    }
    if turn.after_completion.is_some() && !turn.attachments.is_empty() {
        return Err("deferPaused");
    }
    let images = attachments::prepare(
        &mut turn.prompt,
        turn.attachments,
        turn.attachments_confirmed,
        &turn.target.agent_id,
    )?;
    if turn.prompt.trim().is_empty() {
        return Err("invalid");
    }
    let (_lease, mut stop) = acquire(&turn.target, turn.run_id)?;
    // Render only the redacted echo, including while the agent is still starting up.
    let masked = chat::mask(&turn.prompt);
    events
        .send(Progress {
            session_id: None,
            changes: vec![],
            activity: None,
            cards: None,
            prompt: Some(masked.clone()),
            answer: String::new(),
            tool: false,
        })
        .map_err(|_| "stopped")?;
    let target = turn.target;
    let fresh = turn.fresh;
    let queue = turn.queue_confirmed;
    if turn.after_completion.is_some()
        && (fresh
            || queue
            || !app
                .get_webview_window(WINDOW_LABEL)
                .is_some_and(|window| window.is_visible().unwrap_or(false))
            || live::find(&target).await.is_some())
    {
        return Err("deferPaused");
    }
    if queue && (fresh || target.agent_id != "codex" || turn.runtime_id.is_some()) {
        return Err("invalid");
    }
    let runtime_id = turn.runtime_id;
    let harness = target.agent_id == harness::ID;
    if harness && (runtime_id.is_none() || turn.model_id.is_none() || turn.provider_id.is_none()) {
        return Err("runtimeUnavailable");
    }
    if runtime_id.is_some() && !harness && !matches!(target.agent_id.as_str(), "claude" | "codex") {
        return Err("invalid");
    }
    let mut codex_model = None;
    let choice = if let Some(id) = &runtime_id {
        let plan = chat_plans(&target)
            .await
            .into_iter()
            .find(|plan| {
                &plan.id == id
                    && turn
                        .provider_id
                        .as_ref()
                        .is_none_or(|p| p == &plan.provider_id)
                    && turn
                        .model_id
                        .as_ref()
                        .is_none_or(|m| plan.contains_model(m))
            })
            .ok_or("runtimeUnavailable")?;
        if target.agent_id == "codex" {
            codex_model = plan
                .models
                .iter()
                .find(|m| Some(&m.id) == turn.model_id.as_ref())
                .map(|m| m.code.clone())
                .or(plan.primary_model);
        }
        Some(route::Choice {
            runtime_id: plan.id,
            provider_id: plan.provider_id,
            model_id: turn.model_id.clone(),
        })
    } else if turn.model_id.is_some() {
        return Err("runtimeUnavailable");
    } else {
        None
    };
    let selected = runtime_id.clone();
    let (cwd, target, exe, agt) = tauri::async_runtime::spawn_blocking(move || {
        let launcher = || {
            chat_launcher(
                agt_exe(&app),
                crate::tray::agent_launch_mode(&target.agent_id),
                selected.as_deref(),
            )
        };
        if projects::is_draft(&target) {
            let cwd = projects::directory(&target)?;
            if !fresh || turn.trusted_cwd.as_deref() != cwd.to_str() || turn.trusted_cwd.is_none() {
                return Err("directory");
            }
            let exe = projects::executable(&target.agent_id)?;
            let agt = if harness || target.agent_id == "workbuddy" {
                None
            } else {
                launcher()?
            };
            return Ok((cwd, target, exe, agt));
        }
        let (home, s) = resolve(&target)?;
        if let Some(at) = turn.after_completion.as_deref() {
            if s.activity.state != AgentSessionState::Completed
                || at != s.activity.last_activity_at.to_rfc3339()
            {
                return Err("deferPaused");
            }
        }
        if turn.trusted_cwd.as_deref() != s.cwd.to_str() || turn.trusted_cwd.is_none() {
            return Err("directory");
        }
        // A native queue submission never starts a competing writer.
        let exe = native(&s, fresh || queue)?;
        if !fresh && target.agent_id == "codex" {
            let locked = codex_queue::occupied(&home, &target.session_id);
            if locked != queue {
                return Err(if locked {
                    "codexLocked"
                } else {
                    "queueChanged"
                });
            }
        }
        let agt = if queue || harness {
            None
        } else if selected.is_some() || (fresh && target.agent_id == "claude") {
            launcher()?
        } else {
            through_runtime(&app, &target)?
        };
        Ok((s.cwd, target, exe, agt))
    })
    .await
    .map_err(|_| "unavailable")??;
    if stop.try_recv().is_ok() {
        return Err("stopped");
    }
    let a = target;
    let resume = (!fresh).then_some(a.session_id.as_str());
    let codex_gateway = a.agent_id == "codex"
        && agt.is_some()
        && (runtime_id.is_some()
            || crate::tray::agent_launch_mode("codex") == crate::tray::AgentLaunchMode::Agentacle);
    // Both CLIs accept an explicit id before their first transcript is created.
    let assigned = (fresh && matches!(a.agent_id.as_str(), "workbuddy" | "claude"))
        .then(|| turn.run_id.to_string());
    // The queue talks to Codex's own local protocol; only a turn that calls
    // a model is started through `agt`.
    let mut command = match agt.filter(|_| !queue) {
        Some(agt) => {
            let mut command = Command::new(agt);
            command.arg(&a.agent_id);
            if let Some(id) = runtime_id {
                command.env("AGT_RUNTIME_ID", id);
                if let Some(model) = turn.model_id {
                    command.env("AGT_CHAT_MODEL_ID", model);
                }
            }
            command
        }
        None => exe,
    };
    if let Some(id) = &assigned {
        command.arg("--session-id").arg(id);
    }
    if let Some(model) = turn.workbuddy_model {
        if !projects::models(&a.agent_id).contains(&model) {
            return Err("workbuddyModelChanged");
        }
        command.arg("--model").arg(format!("custom-local:{model}"));
    }
    command
        .current_dir(&cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    // Its own process group, so stopping reaches the CLI behind a launcher.
    #[cfg(unix)]
    command.process_group(0);
    if queue {
        codex_queue::submit(command, &a.session_id, turn.run_id, turn.prompt, &images).await?;
        return Ok(Reply {
            route_save_failed: false,
            queued: true,
            answer: String::new(),
            session_id: Some(a.session_id),
            prompt: masked,
        });
    }
    let codex = a.agent_id == "codex";
    let _profile = if harness {
        Some(
            harness::configure(
                &mut command,
                choice.as_ref().ok_or("runtimeUnavailable")?,
                resume,
            )
            .await?,
        )
    } else {
        None
    };
    if codex {
        command.args(["app-server", "--listen", "stdio://"]);
    } else if a.agent_id == "claude" {
        let args = chat::arguments(&a.agent_id, resume).ok_or("unsupported")?;
        command.args(args).args([
            "--input-format",
            "stream-json",
            "--permission-prompt-tool",
            "stdio",
        ]);
    }
    let discovered = std::sync::OnceLock::<String>::new();
    let report = |state, phase: &str| {
        crate::monitor_widget::record_chat_activity(
            &a.agent_id,
            &a.project_id,
            &a.session_id,
            discovered
                .get()
                .or(assigned.as_ref())
                .unwrap_or(&a.session_id),
            state,
            phase,
        );
    };
    // Codex and dsh allocate the id themselves. Bind before processing any output.
    let bind = |id: &str| -> Result<()> {
        if fresh {
            discovered.set(id.to_owned()).map_err(|_| "mismatch")?;
            events
                .send(Progress {
                    session_id: Some(id.to_owned()),
                    ..Default::default()
                })
                .map_err(|_| "stopped")?;
            report(AgentSessionState::Running, "running");
        }
        Ok(())
    };
    let mut child = command.spawn().map_err(|_| {
        report(AgentSessionState::Failed, "request_error");
        "missing"
    })?;
    report(AgentSessionState::Running, "running");
    let mut stdin = child.stdin.take().ok_or("failed")?;
    let stdout = child.stdout.take().ok_or("failed")?;
    let mut stderr = child.stderr.take().ok_or("failed")?;
    // Drain both pipes concurrently. Only a fixed error code may cross IPC.
    let diagnostics = async {
        let mut buffer = [0u8; 8192];
        let mut code = None;
        while let Ok(n) = stderr.read(&mut buffer).await {
            if n == 0 {
                break;
            }
            code = code.or_else(|| cli_error(&String::from_utf8_lossy(&buffer[..n])));
        }
        code
    };
    let prompt = turn.prompt;
    let run = async {
        let reader = BufReader::new(stdout);
        let output = if harness {
            let output = harness::run(stdin, reader, &events, resume, &prompt, bind).await?;
            if !child.wait().await.map_err(|_| "failed")?.success() {
                return Err("cli");
            }
            output
        } else if codex {
            interactive::run(
                &mut stdin,
                reader,
                &events,
                turn.run_id,
                &cwd,
                resume,
                codex_gateway,
                codex_model.as_deref(),
                &prompt,
                &images,
                bind,
            )
            .await?
        } else {
            let agent = match a.agent_id.as_str() {
                "workbuddy" => interactive::StreamAgent::WorkBuddy,
                "claude" => interactive::StreamAgent::Claude,
                _ => return Err("unsupported"),
            };
            agent
                .run(
                    &mut stdin,
                    reader,
                    &events,
                    turn.run_id,
                    resume.or(assigned.as_deref()),
                    &prompt,
                    &images,
                )
                .await?
        };
        let route_save_failed = (harness || matches!(a.agent_id.as_str(), "codex" | "claude"))
            && resume
                .or(output.id.as_deref())
                .is_some_and(|id| route::save(&a.agent_id, id, choice.as_ref()).is_err());
        Ok(Reply {
            route_save_failed,
            queued: false,
            answer: chat::mask(&output.answer),
            session_id: output.id,
            prompt: masked,
        })
    };
    let run = async {
        tokio::pin!(run);
        tokio::pin!(diagnostics);
        tokio::select! {
            biased;
            diagnostic = &mut diagnostics => run.await.map_err(|code| match code {
                "cli" | "failed" | "incomplete" => diagnostic.unwrap_or(code),
                _ => code,
            }),
            result = &mut run => match result {
                Err(code @ ("cli" | "failed" | "incomplete")) => {
                    let diagnostic = tokio::time::timeout(Duration::from_millis(500), diagnostics)
                        .await.ok().flatten();
                    Err(diagnostic.unwrap_or(code))
                }
                other => other,
            },
        }
    };
    let result = tokio::select! {
        biased;
        _ = &mut stop => Err("stopped"),
        result = tokio::time::timeout(Duration::from_secs(1800),run) => result.unwrap_or(Err("timeout")),
    };
    match &result {
        Ok(reply) => {
            let id = reply.session_id.as_deref().unwrap_or(&a.session_id);
            crate::monitor_widget::record_chat_activity(
                &a.agent_id,
                &a.project_id,
                &a.session_id,
                id,
                AgentSessionState::Completed,
                "completed",
            );
        }
        Err("stopped") => report(AgentSessionState::Cancelled, "cancelled"),
        Err("login" | "gatewayLogin" | "forbidden" | "workbuddyLogin") => {
            report(AgentSessionState::Failed, "authentication_error")
        }
        Err(_) => report(AgentSessionState::Failed, "request_error"),
    }
    if result.is_err()
        || tokio::time::timeout(Duration::from_secs(2), child.wait())
            .await
            .is_err()
    {
        // A launcher (`agt`, an npm wrapper) owns the CLI as a child:
        // killing only the launcher would leave the agent running.
        #[cfg(unix)]
        if let Some(pid) = child.id() {
            let _ = Command::new("/bin/kill")
                .args(["-KILL", "--", &format!("-{pid}")])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .await;
        }
        // npm launchers on Windows own a node process which in turn owns the CLI.
        #[cfg(windows)]
        if let (Some(pid), Some(root)) = (child.id(), std::env::var_os("SystemRoot")) {
            let _ = Command::new(PathBuf::from(root).join("System32/taskkill.exe"))
                .creation_flags(0x08000000)
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .await;
        }
        let _ = child.kill().await;
    }
    result
}

fn cli_error(text: &str) -> Option<&'static str> {
    let text = text.to_ascii_lowercase();
    [
        ("invalid agentacle gateway token", "gatewayLogin"),
        ("no active runtime configured", "runtimeUnavailable"),
        ("thread writer coordination lock", "codexLocked"),
        ("thread is already locked", "codexLocked"),
        ("not inside a trusted directory", "trust"),
        ("service temporarily unavailable", "serviceUnavailable"),
        ("503 service unavailable", "serviceUnavailable"),
        ("upstream status 503", "serviceUnavailable"),
        ("no codex runtimes configured", "runtimeUnavailable"),
        ("api error: 403", "forbidden"),
        ("failed to authenticate", "login"),
        (
            "authentication required. please use /login",
            "workbuddyLogin",
        ),
        ("no runtimes configured", "runtimeUnavailable"),
        ("selected runtime unavailable", "runtimeUnavailable"),
        ("not logged in", "login"),
        ("please log in", "login"),
        ("unauthorized", "login"),
        ("rate limit", "quota"),
        ("quota exceeded", "quota"),
        ("no conversation found", "unavailable"),
        ("no rollout found", "unavailable"),
        ("connection refused", "network"),
        ("error sending request", "network"),
    ]
    .into_iter()
    .find_map(|(pattern, code)| text.contains(pattern).then_some(code))
}

fn progress(
    events: &Channel<Progress>,
    answer: &str,
    tool: bool,
    activity: Option<&'static str>,
    changes: Vec<chat::Activity>,
    last: &mut Option<std::time::Instant>,
) -> Result<()> {
    if changes.is_empty()
        && activity.is_none()
        && last.is_some_and(|t| t.elapsed() < Duration::from_millis(70))
    {
        return Ok(());
    }
    *last = Some(std::time::Instant::now());
    // Withhold a trailing, incomplete credential while deltas arrive.
    let end = answer
        .rfind(|c: char| c.is_whitespace() || !c.is_ascii())
        .map_or(0, |i| i);
    events
        .send(Progress {
            session_id: None,
            changes,
            activity,
            cards: None,
            prompt: None,
            answer: chat::mask(&answer[..end]),
            tool,
        })
        .map_err(|_| "stopped")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_plan_prefers_project_and_never_substitutes_a_missing_binding() {
        let plans = || {
            ["a", "b"].map(|id| Plan {
                id: id.into(),
                name: id.into(),
                provider_id: "provider".into(),
                provider: "Provider".into(),
                is_default: id == "b",
                automatic: false,
                primary_model: None,
                models: vec![],
            })
        };
        for (pinned, expected) in [
            (None, Some("b")),
            (Some("a"), Some("a")),
            (Some("missing"), None),
        ] {
            let mut choices = plans();
            mark_automatic_plan(&mut choices, pinned);
            assert_eq!(
                choices.iter().find(|p| p.automatic).map(|p| p.id.as_str()),
                expected
            );
        }
    }

    #[test]
    fn chat_model_selection_requires_a_current_id_even_when_names_match() {
        let mut plan = Plan {
            id: "plan".into(),
            name: "Plan".into(),
            provider_id: "provider".into(),
            provider: "Provider".into(),
            is_default: true,
            automatic: false,
            primary_model: None,
            models: vec![ChatModel {
                id: "id".into(),
                name: "Model".into(),
                code: "model".into(),
            }],
        };
        assert!(plan.contains_model("id"));
        assert!(!plan.contains_model("model"));
        let mut choice = route::Choice {
            runtime_id: plan.id.clone(),
            provider_id: plan.provider_id.clone(),
            model_id: Some("deleted".into()),
        };
        reconcile_model(&mut choice, std::slice::from_ref(&plan), "model");
        assert_eq!(choice.model_id.as_deref(), Some("deleted"));
        choice.model_id = None;
        reconcile_model(&mut choice, std::slice::from_ref(&plan), "model");
        assert_eq!(choice.model_id.as_deref(), Some("id"));
        plan.models.clear();
        assert!(!plan.contains_model("id"));
    }

    #[test]
    fn managed_chat_never_falls_back_to_the_official_account() {
        use crate::tray::AgentLaunchMode::{Agentacle, Official};
        assert_eq!(chat_launcher(None, Agentacle, None), Err("launcherMissing"));
        assert_eq!(chat_launcher(None, Official, None), Ok(None));
        let launcher = Some(PathBuf::from("agt"));
        assert_eq!(
            chat_launcher(launcher.clone(), Official, Some("plan")),
            Err("runtimeUnavailable")
        );
        assert_eq!(
            chat_launcher(None, Agentacle, Some("plan")),
            Err("launcherMissing")
        );
        assert_eq!(
            chat_launcher(launcher.clone(), Agentacle, Some("plan")),
            Ok(launcher)
        );
    }

    #[test]
    fn workbuddy_keeps_unconfirmed_and_mismatched_tasks_in_the_original_client() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join(".workbuddy/projects/repo");
        std::fs::create_dir_all(&dir).unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let meta = serde_json::json!({"sessionId": id, "cwd": dir});
        std::fs::write(dir.join(format!("{id}.jsonl")), meta.to_string()).unwrap();
        let mut sessions = agentacle_core::discover_local_sessions(home.path());
        let task = sessions
            .iter_mut()
            .find(|s| s.activity.session_id == id)
            .unwrap();
        assert_eq!(native(task, false).unwrap_err(), "workbuddyOpen");
        task.activity.state = agentacle_core::AgentSessionState::Running;
        assert_eq!(native(task, false).unwrap_err(), "busy");
        task.activity.state = agentacle_core::AgentSessionState::Completed;
        task.activity.session_id = uuid::Uuid::new_v4().to_string();
        assert_eq!(native(task, false).unwrap_err(), "workbuddyOpen");
        task.activity.session_id = format!("{id}?prompt=extra");
        assert_eq!(native(task, false).unwrap_err(), "unavailable");
    }

    #[test]
    fn cli_diagnostics_only_return_known_codes() {
        assert_eq!(
            cli_error("timed out waiting for the thread writer coordination lock"),
            Some("codexLocked")
        );
        assert_eq!(cli_error("Not inside a trusted directory"), Some("trust"));
        assert_eq!(
            cli_error("Service temporarily unavailable"),
            Some("serviceUnavailable")
        );
        assert_eq!(
            cli_error("unexpected status 503 Service Unavailable: private details"),
            Some("serviceUnavailable")
        );
        assert_eq!(cli_error("Unauthorized: private details"), Some("login"));
        assert_eq!(
            cli_error("401 Unauthorized: missing or invalid Agentacle gateway token"),
            Some("gatewayLogin")
        );
        assert_eq!(cli_error("private details"), None);
    }

    #[test]
    fn only_the_matching_run_can_be_stopped_and_drop_releases_the_session() {
        let target = Target {
            agent_id: "codex".into(),
            project_id: "project".into(),
            session_id: "one".into(),
        };
        let id = uuid::Uuid::new_v4();
        let (lease, mut rx) = acquire(&target, id).unwrap();
        assert!(acquire(&target, uuid::Uuid::new_v4()).is_err());
        chat_stop(uuid::Uuid::new_v4());
        assert!(rx.try_recv().is_err());
        chat_stop(id);
        assert!(rx.try_recv().is_ok());
        assert!(acquire(&target, id).is_err());
        drop(lease);
        assert!(acquire(&target, id).is_ok());
    }
}
