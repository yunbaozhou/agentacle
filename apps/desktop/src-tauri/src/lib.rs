use agentacle_agent_registry::AgentRegistry;
use agentacle_core::{DetectedAgent, Platform};
use std::fs;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};
use tokio::task::JoinSet;

mod cc_switch_import;
mod claude_desktop_compat;
mod claude_monitor_hook;
mod claude_plugin_compat;
mod codex_monitor_hook;
mod codex_plugin_compat;
mod gateway_integration;
mod gemini_plugin_compat;
mod monitor_protocol;
mod monitor_sound;
mod monitor_widget;
mod runtime_options;
mod session_chat;
mod snapshots;
mod takeover;
#[cfg(windows)]
mod target_overlay;
mod tray;
mod v2;
mod workbench;

/// Map a builtin agent id to the CLI executable used to query its version.
///
/// Cursor has no reliable `--version` surface (it is an IDE, not a CLI), so it
/// is intentionally excluded — its version stays `None` until a stable source
/// is wired in.
fn executable_for(agent_id: &str) -> Option<&'static str> {
    match agent_id {
        "claude-code" => Some("claude"),
        "codex" => Some("codex"),
        "gemini" => Some("gemini"),
        "deepseek-harness" => Some("dsh"),
        _ => None,
    }
}

/// Probe a CLI's version string by running `<exe> --version` against its
/// resolved official binary.
///
/// Returns `None` unless the binary could be resolved AND exited zero — this
/// prevents ever surfacing an error message (e.g. `agt`'s "unrecognized
/// subcommand") as if it were a version. On Windows, npm-installed CLIs ship
/// as `.cmd` shims, which `CreateProcess` can't run directly, so we go through
/// `cmd /C`; passing the path and `--version` as separate args lets Rust quote
/// any spaces in the path correctly. Each probe is capped at 2s so a hung or
/// interactive CLI can never block the scan.
async fn probe_version(exe: &str) -> Option<String> {
    let resolved = agentacle_takeover::resolve_official(exe)?;

    let mut cmd = if cfg!(target_os = "windows") {
        let mut c = tokio::process::Command::new("cmd");
        c.arg("/C").arg(&resolved).arg("--version");
        // CREATE_NO_WINDOW — prevent cmd.exe from flashing a console window.
        // `creation_flags` only exists on Windows, so it must be compiled out
        // (not merely branched around) for the other targets to build.
        #[cfg(windows)]
        c.creation_flags(0x0800_0000);
        c
    } else {
        let mut c = tokio::process::Command::new(&resolved);
        c.arg("--version");
        c
    };
    // Even --version initializes DSH_HOME. Scanning must not create a profile.
    let _probe_home = if exe == "dsh" {
        let home = tempfile::tempdir().ok()?;
        cmd.env("DSH_HOME", home.path())
            .current_dir(home.path())
            .kill_on_drop(true);
        Some(home)
    } else {
        None
    };
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let output = tokio::time::timeout(Duration::from_secs(2), cmd.output())
        .await
        .ok()?
        .ok()?;

    // Only trust output from a successful exit; a non-zero exit (e.g. an
    // unsupported `--version` flag, or accidentally hitting a dispatcher) must
    // not be parsed as a version.
    if !output.status.success() {
        return None;
    }

    // Most CLIs print to stdout; a few use stderr. Check both.
    let stdout = String::from_utf8_lossy(&output.stdout);
    if exe == "dsh" {
        return harness_version(&stdout);
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    extract_version(&stdout).or_else(|| extract_version(&stderr))
}

fn harness_version(stdout: &str) -> Option<String> {
    // Other tools also use the name dsh. Harness prints a bare package version.
    let version = stdout.trim();
    let core = version.split(['-', '+']).next()?;
    (version.len() <= 64
        && version
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-+".contains(&c))
        && core.split('.').count() == 3
        && core.split('.').all(|part| part.parse::<u32>().is_ok()))
    .then(|| version.to_owned())
}

/// Extract a version number from arbitrary CLI output.
///
/// Prefers the first dotted-numeric run (e.g. `1.0.20` from `1.0.20 (cli)`,
/// `0.1.2505020` from `codex 0.1.2505020`); falls back to the first non-empty
/// line when no numeric version is found.
fn extract_version(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            let mut dots = 0;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                if bytes[i] == b'.' {
                    dots += 1;
                }
                i += 1;
            }
            // trim a trailing dot so `1.0.` → `1.0`
            let mut end = i;
            while end > start && bytes[end - 1] == b'.' {
                end -= 1;
            }
            if dots >= 1 && end > start {
                return Some(text[start..end].to_string());
            }
        } else {
            i += 1;
        }
    }
    text.lines()
        .map(|l| l.trim())
        .find(|l| !l.is_empty())
        .map(|l| l.to_string())
}

#[tauri::command]
async fn scan_agents() -> Vec<DetectedAgent> {
    let mut agents = AgentRegistry::builtin().detect(Platform::current());

    // Probe each agent's binary version concurrently. Tasks own only an index
    // + the exe name, so the immutable borrow of `agents` ends before we write
    // results back.
    let mut set = JoinSet::new();
    for (idx, agent) in agents.iter().enumerate() {
        if let Some(exe) = executable_for(&agent.agent_id) {
            let exe = exe.to_owned();
            set.spawn(async move { (idx, probe_version(&exe).await) });
        }
    }
    while let Some(res) = set.join_next().await {
        if let Ok((idx, Some(ver))) = res {
            if agents[idx].agent_id == "deepseek-harness" {
                agents[idx].installed = true;
                agents[idx].status = agentacle_core::AgentStatus::Detected;
            }
            agents[idx].version = Some(ver);
        }
    }

    agents
}

#[tauri::command]
fn app_status() -> serde_json::Value {
    let proxy = if gateway_integration::is_running() {
        "enabled"
    } else {
        "not-enabled"
    };
    serde_json::json!({
        "proxy": proxy,
        "sync": "not-enabled"
    })
}

/// Reveal a file in the system file manager (Explorer / Finder / file manager).
///
/// On Windows the file is selected (highlighted) inside its parent folder;
/// on macOS it is revealed with `open -R`; on Linux the parent directory is opened.
#[tauri::command]
fn reveal_in_folder(path: String) -> Result<(), String> {
    let file_path = std::path::Path::new(&path);
    if !file_path.exists() {
        return Err(format!("file not found: {path}"));
    }

    #[cfg(target_os = "windows")]
    {
        Command::new("explorer")
            .args(["/select,", &path])
            .spawn()
            .map_err(|e| format!("failed to open explorer: {e}"))?;
    }

    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .args(["-R", &path])
            .spawn()
            .map_err(|e| format!("failed to open Finder: {e}"))?;
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let dir = file_path
            .parent()
            .unwrap_or_else(|| std::path::Path::new("/"));
        Command::new("xdg-open")
            .arg(dir.as_os_str())
            .spawn()
            .map_err(|e| format!("failed to open file manager: {e}"))?;
    }

    Ok(())
}

fn upgrade_legacy_gateway_keys() {
    let Some(home) = dirs::home_dir() else {
        return;
    };
    let key = gateway_integration::gateway_key();
    for config in [home.join(".gemini").join("settings.json")] {
        if gateway_integration::upgrade_legacy_gateway_key(&config, &key) {
            diagnostic_log(&format!("upgraded gateway key in {}", config.display()));
        }
    }
}

pub(crate) fn data_dir() -> Result<PathBuf, String> {
    dirs::data_dir()
        .map(|base| base.join("Agentacle"))
        .ok_or_else(|| "system data directory not found".into())
}

/// Carry over data left by an earlier name of the product (RuntimeDeck,
/// AgentHub). Shared with `agt`; see `agentacle_core::legacy`.
fn migrate_legacy_data() {
    let roots = agentacle_core::legacy::Roots {
        data_dir: dirs::data_dir(),
        data_local_dir: dirs::data_local_dir(),
        home_dir: dirs::home_dir(),
    };
    if let Some(legacy) = agentacle_core::legacy::migrate(&roots) {
        diagnostic_log(&format!("migrated data from {}", legacy.app_dir));
    }
}

/// The bundle identifier this app shipped under while it was called RuntimeDeck.
const LEGACY_IDENTIFIER: &str = "dev.runtimedeck.desktop";
const IDENTIFIER: &str = "dev.agentacle.desktop";

/// The WebView keeps its storage (session names, sidebar state, language) in a
/// folder named after the bundle identifier, which changed with the rename.
/// Copy the old folder across before the first WebView opens; without it the
/// app simply starts with empty browser storage.
fn migrate_legacy_webview_profile() {
    let mut parents: Vec<PathBuf> = [dirs::data_local_dir(), dirs::data_dir()]
        .into_iter()
        .flatten()
        .collect();
    // macOS keeps WKWebView website data under ~/Library/WebKit/<identifier>.
    if cfg!(target_os = "macos") {
        if let Some(home) = dirs::home_dir() {
            parents.push(home.join("Library").join("WebKit"));
        }
    }
    parents.dedup();
    for parent in parents {
        let copied = agentacle_core::legacy::copy_dir_if_absent(
            &parent.join(LEGACY_IDENTIFIER),
            &parent.join(IDENTIFIER),
        );
        if copied {
            diagnostic_log(&format!("copied WebView profile in {}", parent.display()));
        }
    }
}

pub fn run() {
    std::panic::set_hook(Box::new(|info| {
        let location = info
            .location()
            .map(|location| format!("{}:{}", location.file(), location.line()))
            .unwrap_or_else(|| "unknown location".to_string());
        diagnostic_log(&format!("panic at {location}"));
    }));
    // Before anything reads the data directory or a WebView opens.
    migrate_legacy_data();
    migrate_legacy_webview_profile();
    // `claude` may still be routed through the old command; point it here.
    if matches!(agentacle_takeover::adopt_legacy_takeover(), Ok(true)) {
        diagnostic_log("moved the agent takeover over from the old command");
    }
    diagnostic_log(&format!(
        "agentacle process starting pid={}",
        std::process::id()
    ));
    let process_started_at = Instant::now();

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            // A second instance was launched — focus the existing window instead.
            diagnostic_log("single instance activation received");
            if let Err(error) = show_main_window(app) {
                diagnostic_log(&format!("single instance activation failed: {error}"));
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_shell::init())
        .setup(|app| {
            // Only the primary instance reaches setup. A second launch must
            // leave the running instance's marker intact.
            if let Some(path) = session_marker() {
                match begin_session(&path) {
                    Ok(true) => diagnostic_log("previous session has no recorded shutdown"),
                    Ok(false) => {}
                    Err(_) => diagnostic_log("could not write session marker"),
                }
            }
            monitor_widget::attach_app(app.handle());
            // V2 startup seed: built-in agents + provider template import/upgrade.
            // Best-effort — a seed failure must not block the app from launching.
            match app.path().resource_dir() {
                Ok(resource_dir) => {
                    if let Err(error) = v2::seed(&resource_dir) {
                        diagnostic_log(&format!("v2 seed failed: {error}"));
                    }
                }
                Err(error) => diagnostic_log(&format!("resource directory unavailable: {error}")),
            }
            // Prune logs older than 30 days (best-effort).
            if let Ok(store) = v2::open_store() {
                if let Err(error) = store.prune_old_logs(30) {
                    diagnostic_log(&format!("log prune failed: {error}"));
                }
            }
            // One-time migration: auto-disable Gemini plugin compat if it was
            // previously enabled (Antigravity IDE/CLI don't support gateway routing).
            gemini_plugin_compat::migrate_disable_compat();
            if let Err(error) = codex_plugin_compat::migrate_enabled_providers() {
                tracing::warn!("Failed to migrate Codex provider names: {error}");
            }
            // Agent configs written by older versions carry the shared
            // placeholder key the gateway no longer accepts; give them this
            // install's key before the gateway starts refusing them.
            upgrade_legacy_gateway_keys();
            // Start the local Gateway on the app's tokio runtime.
            tauri::async_runtime::spawn(async {
                diagnostic_log("gateway startup task starting");
                gateway_integration::start_gateway().await;
                diagnostic_log("gateway startup task completed");
                if tray::load_preferences().monitor_widget.project_hooks {
                    if let Err(error) = tray::sync_project_hooks(true) {
                        tracing::warn!("Failed to synchronize project hooks: {error}");
                    }
                }
                // Start the monitor endpoint pull poller (idempotent).
                monitor_protocol::start_poller();
            });

            // Command takeover is opt-in. A removed shim must stay removed on restart.
            // Build the system tray icon and menu.
            if let Err(e) = crate::tray::build_tray(app.handle()) {
                diagnostic_log(&format!("tray build failed: {e}"));
                tracing::warn!("Failed to build system tray: {e}");
            }

            if let Err(e) = crate::monitor_widget::sync_window(app.handle()) {
                diagnostic_log(&format!("monitor widget sync failed: {e}"));
                tracing::warn!("Failed to create monitor widget: {e}");
            }
            #[cfg(windows)]
            target_overlay::start(app.handle());

            diagnostic_log("setup completed");

            Ok(())
        })
        .on_window_event(|window, event| {
            crate::monitor_widget::handle_window_event(window, event);
            if window.label() == crate::monitor_widget::WINDOW_LABEL {
                return;
            }
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == session_chat::WINDOW_LABEL
                    || crate::tray::load_preferences().close_to_tray
                {
                    api.prevent_close();
                    if window.label() == session_chat::WINDOW_LABEL {
                        let _ = window.emit_to(session_chat::WINDOW_LABEL, "chat-hidden", ());
                    }
                    let hidden = window.hide().is_ok();
                    if window.label() == "main" {
                        diagnostic_log(&format!("main close requested, hide to tray={hidden}"));
                    }
                } else if window.label() == "main" {
                    diagnostic_log("main close requested, close to tray disabled");
                    #[cfg(windows)]
                    target_overlay::stop(window.app_handle());
                    if let Some(chat) = window
                        .app_handle()
                        .get_webview_window(session_chat::WINDOW_LABEL)
                    {
                        let _ = chat.destroy();
                    }
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            scan_agents,
            app_status,
            snapshots::export_data,
            snapshots::snapshots,
            snapshots::import_data,
            reveal_in_folder,
            // ── V2 ──
            v2::list_agents,
            v2::list_provider_templates,
            v2::create_provider_instance,
            v2::update_provider_instance,
            v2::delete_provider_instance,
            v2::list_provider_instances,
            v2::list_all_provider_instances,
            v2::get_provider_secret_preview,
            v2::reveal_provider_key,
            v2::add_model,
            v2::list_models,
            v2::delete_model,
            v2::discover_models,
            v2::probe_models,
            v2::set_models,
            v2::apply_workbuddy_models,
            v2::apply_harness_models,
            v2::get_provider_headers_preview,
            v2::create_runtime,
            v2::update_runtime,
            v2::delete_runtime,
            v2::list_runtimes,
            v2::use_runtime,
            workbench::focus_terminal,
            workbench::session_trace,
            session_chat::open_chat,
            session_chat::chat_target,
            session_chat::chat_pick_project,
            session_chat::workbuddy::chat_workbuddy_new,
            session_chat::workbuddy::chat_workbuddy_match,
            session_chat::chat_sessions,
            session_chat::chat_delete,
            session_chat::chat_open_folder,
            session_chat::references::chat_reference,
            session_chat::chat_trace_logs,
            session_chat::chat_history,
            session_chat::chat_send,
            session_chat::chat_decide,
            session_chat::chat_stop,
            session_chat::chat_live_screen,
            session_chat::chat_live_input,
            session_chat::chat_live_send,
            workbench::project_usage,
            workbench::list_usage_prices,
            workbench::set_usage_price,
            workbench::project_plan,
            workbench::set_project_plan,
            workbench::project_mute,
            cc_switch_import::cc_switch_scan,
            cc_switch_import::cc_switch_import,
            runtime_options::runtime_options,
            runtime_options::set_runtime_options,
            v2::list_request_logs,
            v2::count_request_logs,
            v2::get_request_log_stats,
            v2::list_activity_usage,
            v2::count_activity_usage,
            v2::list_activity_logs,
            v2::count_activity_logs,
            v2::check_provider_health,
            v2::toggle_provider_instance,
            v2::check_provider_disable_impact,
            v2::get_filter_options,
            v2::get_usage_summary,
            v2::get_usage_by_provider,
            v2::get_usage_trend,
            // ── Claude takeover ──
            takeover::takeover_status,
            takeover::ensure_claude_takeover,
            takeover::remove_claude_takeover,
            gateway_integration::gateway_status,
            gateway_integration::restart_gateway,
            claude_desktop_compat::claude_desktop_profile,
            claude_plugin_compat::claude_plugin_compat_status,
            claude_plugin_compat::set_claude_plugin_compat,
            // ── Codex plugin compat ──
            codex_plugin_compat::codex_plugin_compat_status,
            codex_plugin_compat::set_codex_plugin_compat,
            // ── Gemini plugin compat ──
            gemini_plugin_compat::gemini_plugin_compat_status,
            gemini_plugin_compat::set_gemini_plugin_compat,
            // ── System tray ──
            tray::rebuild_tray_menu,
            tray::update_tray_tooltip,
            tray::get_close_behavior,
            tray::set_close_behavior,
            tray::get_widget_preferences,
            tray::set_widget_preferences,
            tray::get_agent_launch_mode,
            tray::set_agent_launch_mode,
            tray::set_locale,
            tray::get_locale,
            monitor_widget::monitor_snapshot,
            monitor_widget::sync_monitor_widget,
            monitor_widget::show_agentacle,
            monitor_sound::preview_monitor_sound,
            // ── Monitor protocol endpoints ──
            monitor_protocol::list_monitor_endpoints,
            monitor_protocol::add_monitor_endpoint,
            monitor_protocol::update_monitor_endpoint,
            monitor_protocol::remove_monitor_endpoint,
            monitor_protocol::test_monitor_endpoint,
            monitor_protocol::update_monitor_category,
        ])
        .build(tauri::generate_context!())
        .expect("failed to build Agentacle desktop")
        .run(move |app, event| handle_run_event(app, event, process_started_at));
}

fn handle_run_event(app: &AppHandle, event: tauri::RunEvent, process_started_at: Instant) {
    match event {
        tauri::RunEvent::Resumed => {
            diagnostic_log("runtime resumed event received");
            restart_after_windows_resume(app, process_started_at);
        }
        tauri::RunEvent::ExitRequested { code, .. } => {
            diagnostic_log(&format!("exit requested code={code:?}"));
        }
        tauri::RunEvent::Exit => finish_session("runtime exit"),
        _ => {}
    }
}

fn session_marker() -> Option<PathBuf> {
    Some(dirs::data_dir()?.join("Agentacle/logs/desktop.running"))
}

fn begin_session(path: &std::path::Path) -> std::io::Result<bool> {
    let previous = path.try_exists()?;
    fs::write(path, std::process::id().to_string())?;
    Ok(previous)
}

fn finish_session(reason: &str) {
    diagnostic_log(&format!("{reason} pid={}", std::process::id()));
    if let Some(path) = session_marker() {
        if let Err(error) = fs::remove_file(path) {
            if error.kind() != std::io::ErrorKind::NotFound {
                diagnostic_log("could not clear session marker");
            }
        }
    }
}

#[cfg(target_os = "windows")]
fn restart_after_windows_resume(app: &AppHandle, process_started_at: Instant) {
    if process_started_at.elapsed() < Duration::from_secs(30) {
        diagnostic_log("resume restart skipped during startup grace period");
        return;
    }
    // Main-thread restart can bypass RunEvent::Exit.
    finish_session("restarting process after Windows resume");
    app.restart();
}

#[cfg(not(target_os = "windows"))]
fn restart_after_windows_resume(_app: &AppHandle, _process_started_at: Instant) {}

pub(crate) fn diagnostic_log(message: &str) {
    let Some(base) = dirs::data_dir() else {
        return;
    };
    let dir = base.join("Agentacle").join("logs");
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let path = dir.join("desktop-diagnostics.log");
    let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) else {
        return;
    };
    let _ = writeln!(file, "{} {}", chrono::Utc::now().to_rfc3339(), message);
}

pub(crate) fn show_main_window(app: &AppHandle) -> Result<(), String> {
    diagnostic_log("show main window requested");
    let window = match app.get_webview_window("main") {
        Some(window) => window,
        None => {
            diagnostic_log("main window missing; rebuilding");
            WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title("Agentacle")
                .inner_size(1180.0, 760.0)
                .min_inner_size(960.0, 640.0)
                .build()
                .map_err(|error| format!("failed to rebuild main window: {error}"))?
        }
    };

    window
        .show()
        .map_err(|error| format!("show main window failed: {error}"))?;
    window
        .unminimize()
        .map_err(|error| format!("unminimize main window failed: {error}"))?;
    window
        .set_focus()
        .map_err(|error| format!("focus main window failed: {error}"))?;
    diagnostic_log("show main window completed");
    Ok(())
}

/// Fire-and-forget activity log entry, written through the V2 store.
pub(crate) fn record_activity(
    action: &str,
    target_type: &str,
    target_id: Option<&str>,
    target_name: Option<&str>,
    detail: Option<&str>,
) {
    if let Ok(store) = v2::open_store() {
        let _ = store.record_activity_log(&agentacle_core::NewActivityLog {
            action: action.to_string(),
            target_type: target_type.to_string(),
            target_id: target_id.map(str::to_string),
            target_name: target_name.map(str::to_string),
            detail: detail.map(str::to_string),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::extract_version;

    #[test]
    fn session_marker_detects_missing_shutdown() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop.running");
        assert!(!super::begin_session(&path).unwrap());
        assert!(super::begin_session(&path).unwrap());
        std::fs::remove_file(&path).unwrap();
        assert!(!super::begin_session(&path).unwrap());
    }

    #[test]
    fn extracts_dotted_version_from_cli_output() {
        // claude-code: `1.0.20 (cli)`
        assert_eq!(extract_version("1.0.20 (cli)\n"), Some("1.0.20".into()));
        // codex: `codex 0.1.2505020`
        assert_eq!(
            extract_version("codex 0.1.2505020\n"),
            Some("0.1.2505020".into())
        );
        // gemini-style: `gemini 0.0.7`
        assert_eq!(extract_version("gemini 0.0.7\n"), Some("0.0.7".into()));
        // trailing dot is trimmed so `1.0.` does not yield a dangling dot
        assert_eq!(extract_version("v1.0.\n"), Some("1.0".into()));
    }

    #[test]
    fn falls_back_to_first_line_when_no_version_number() {
        assert_eq!(extract_version("some prose\n"), Some("some prose".into()));
        assert_eq!(
            extract_version("  \n  first line  \nsecond"),
            Some("first line".into())
        );
    }

    #[test]
    fn returns_none_for_empty_output() {
        assert_eq!(extract_version(""), None);
        assert_eq!(extract_version("   \n  \n"), None);
    }

    #[test]
    fn harness_probe_keeps_prerelease_and_rejects_unrelated_output() {
        assert_eq!(super::executable_for("deepseek-harness"), Some("dsh"));
        assert_eq!(
            super::harness_version("0.3.0-rc.4\r\n").as_deref(),
            Some("0.3.0-rc.4")
        );
        assert_eq!(super::harness_version("Distributed Shell 0.25.10"), None);
        assert_eq!(super::harness_version(""), None);
    }

    #[test]
    fn executable_for_skips_cursor_and_unknown() {
        assert_eq!(super::executable_for("claude-code"), Some("claude"));
        assert_eq!(super::executable_for("codex"), Some("codex"));
        assert_eq!(super::executable_for("gemini"), Some("gemini"));
        assert_eq!(super::executable_for("cursor"), None);
        assert_eq!(super::executable_for("unknown"), None);
    }

    #[test]
    fn extract_version_falls_back_to_first_line_for_non_numeric() {
        // No numeric version → first non-empty line is returned. This is why
        // `probe_version` additionally guards on `status.success()`: a clap
        // error like the one below must never reach the card as a "version".
        let err = "error: unrecognized subcommand 'codex'\n  tip: a similar subcommand exists: 'claude'\n";
        assert_eq!(
            extract_version(err),
            Some("error: unrecognized subcommand 'codex'".into())
        );
    }

    #[test]
    fn extract_version_prefers_real_version_when_present() {
        // …but a genuine version number always wins over surrounding prose.
        assert_eq!(
            extract_version("error: something\n1.0.20 (cli)\n"),
            Some("1.0.20".into()),
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "requires DeepSeek Harness on PATH"]
    async fn harness_probe_installed_cli() {
        assert!(super::probe_version("dsh").await.is_some());
    }

    /// Exercises the real PATH + binaries on this machine. Ignored by default;
    /// run with `cargo test -p agentacle-desktop --lib -- --ignored --nocapture`.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "depends on the host's installed CLIs"]
    async fn probe_version_real_world() {
        let claude = super::probe_version("claude").await;
        let codex = super::probe_version("codex").await;
        let gemini = super::probe_version("gemini").await;
        eprintln!("claude={claude:?} codex={codex:?} gemini={gemini:?}");
        // claude is installed on this machine; the rest may legitimately be None.
        assert!(claude.is_some());
    }
}
