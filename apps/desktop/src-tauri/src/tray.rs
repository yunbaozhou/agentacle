//! System tray for Agentacle.
//!
//! Creates a persistent tray icon with:
//! - Left-click: show/restore the main window
//! - Right-click menu: Show Agentacle / Runtimes submenu / Quit
//! - Dynamic runtime quick-switch from the tray menu
//! - Tray tooltip showing the current default runtime + gateway status
//!
//! Close-to-tray preference is persisted as JSON in the data directory.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use agentacle_core::{ProviderStore, RuntimeStore};
use serde::{Deserialize, Serialize};
use tauri::menu::{Menu, MenuBuilder, MenuItemBuilder, SubmenuBuilder};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter};

use crate::v2;

static TRAY_HANDLE: OnceLock<Mutex<Option<TrayIcon>>> = OnceLock::new();
static MONITOR_WIDGET_SYNCED_AGENT_COUNT: AtomicU64 = AtomicU64::new(u64::MAX);

fn tray_lock() -> &'static Mutex<Option<TrayIcon>> {
    TRAY_HANDLE.get_or_init(|| Mutex::new(None))
}

fn set_tray(tray: TrayIcon) {
    if let Ok(mut guard) = tray_lock().lock() {
        *guard = Some(tray);
    }
}

fn with_tray<F>(f: F)
where
    F: FnOnce(&TrayIcon),
{
    if let Ok(guard) = tray_lock().lock() {
        if let Some(ref tray) = *guard {
            f(tray);
        }
    }
}

// ── Preferences ───────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
#[serde(rename_all = "camelCase")]
pub struct AppPreferences {
    pub close_to_tray: bool,
    pub locale: Option<String>,
    pub monitor_widget: WidgetPreferences,
    pub agent_launch_modes: HashMap<String, AgentLaunchMode>,
    /// Options `agt` also reads from this file (session bridge, log privacy,
    /// guardrails). Flattened so both sides see the same top-level keys.
    #[serde(flatten)]
    pub options: agentacle_core::options::RuntimeOptions,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AgentLaunchMode {
    // Preferences saved before the rename hold the old value.
    #[serde(alias = "runtime-deck")]
    Agentacle,
    Official,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
#[serde(rename_all = "camelCase")]
pub struct WidgetPreferences {
    pub project_hooks: bool,
    pub enabled: bool,
    pub sound_enabled: bool,
    pub sound_volume: f32,
    pub sound_running: bool,
    pub sound_waiting: bool,
    pub sound_completed: bool,
    pub sound_error: bool,
    pub sound_cancelled: bool,
    pub always_on_top: bool,
    pub auto_snap: bool,
    pub mode: String,
    pub standard_height: f64,
    pub position: Option<WidgetPosition>,
    pub workbuddy_overlay: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WidgetPosition {
    pub x: i32,
    pub y: i32,
}

impl Default for WidgetPreferences {
    fn default() -> Self {
        Self {
            project_hooks: false,
            enabled: true,
            sound_enabled: true,
            sound_volume: 0.65,
            sound_running: false,
            sound_waiting: true,
            sound_completed: true,
            sound_error: true,
            sound_cancelled: false,
            always_on_top: true,
            auto_snap: true,
            mode: "standard".into(),
            standard_height: 356.0,
            position: None,
            workbuddy_overlay: false,
        }
    }
}

impl Default for AppPreferences {
    fn default() -> Self {
        Self {
            close_to_tray: true,
            locale: None,
            monitor_widget: WidgetPreferences::default(),
            agent_launch_modes: HashMap::new(),
            options: Default::default(),
        }
    }
}

fn preferences_path() -> std::io::Result<std::path::PathBuf> {
    let base = dirs::data_dir().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "system data directory not found",
        )
    })?;
    Ok(base.join("Agentacle").join("preferences.json"))
}

pub fn load_preferences() -> AppPreferences {
    preferences_path()
        .ok()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_preferences(prefs: &AppPreferences) -> std::io::Result<()> {
    let path = preferences_path()?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&path, serde_json::to_string_pretty(prefs).unwrap())?;
    Ok(())
}

pub(crate) fn save_runtime_options(
    options: agentacle_core::options::RuntimeOptions,
) -> Result<agentacle_core::options::RuntimeOptions, String> {
    let mut current = load_preferences();
    current.options = options;
    save_preferences(&current).map_err(|e| e.to_string())?;
    Ok(current.options)
}

#[tauri::command]
pub fn get_close_behavior() -> AppPreferences {
    load_preferences()
}

#[tauri::command]
pub fn set_close_behavior(prefs: AppPreferences) -> Result<(), String> {
    let mut current = load_preferences();
    current.close_to_tray = prefs.close_to_tray;
    save_preferences(&current).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn get_widget_preferences() -> WidgetPreferences {
    load_preferences().monitor_widget
}

pub fn agent_launch_mode(agent_id: &str) -> AgentLaunchMode {
    load_preferences()
        .agent_launch_modes
        .get(agent_id)
        .copied()
        .unwrap_or(AgentLaunchMode::Agentacle)
}

#[tauri::command]
pub fn get_agent_launch_mode(agent_id: String) -> AgentLaunchMode {
    agent_launch_mode(&agent_id)
}

#[tauri::command]
pub async fn set_agent_launch_mode(
    app: AppHandle,
    agent_id: String,
    mode: AgentLaunchMode,
) -> Result<AgentLaunchMode, String> {
    let agent_id = agent_id.trim().to_string();
    if agent_id.is_empty() {
        return Err("agent id is required".into());
    }
    let mut current = load_preferences();
    current.agent_launch_modes.insert(agent_id.clone(), mode);
    save_preferences(&current).map_err(|e| e.to_string())?;
    if agent_id == "codex" && mode == AgentLaunchMode::Official {
        crate::codex_plugin_compat::disable_compat()?;
    }
    let _ = app.emit("agent-launch-mode-changed", agent_id);
    Ok(mode)
}

fn backup_overlay_preferences(path: &std::path::Path) -> std::io::Result<()> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => {
            serde_json::from_slice::<AppPreferences>(&bytes)?;
            bytes
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => b"{}".to_vec(),
        Err(e) => return Err(e),
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path.with_extension("before-overlay.json"), bytes)
}

#[tauri::command]
pub async fn set_widget_preferences(
    app: AppHandle,
    mut preferences: WidgetPreferences,
) -> Result<(), String> {
    if preferences.mode != "standard" && preferences.mode != "strip" {
        return Err("unsupported widget mode".into());
    }
    if !preferences.standard_height.is_finite() {
        return Err("invalid widget height".into());
    }
    if !preferences.sound_volume.is_finite() {
        return Err("invalid monitor sound volume".into());
    }
    preferences.sound_volume = preferences.sound_volume.clamp(0.0, 1.0);
    preferences.standard_height = preferences.standard_height.clamp(272.0, 640.0);
    let mut current = load_preferences();
    // The current physical position is controlled by drag events, not the
    // settings form. Preserve it when the frontend sends no position.
    if preferences.position.is_none() {
        preferences.position = current.monitor_widget.position;
    }
    let overlay_changed = preferences.workbuddy_overlay != current.monitor_widget.workbuddy_overlay;
    if overlay_changed {
        let path = preferences_path().map_err(|e| e.to_string())?;
        backup_overlay_preferences(&path).map_err(|e| e.to_string())?;
        // A pet-only change must not start the gateway or restore the monitor.
        current.monitor_widget.workbuddy_overlay = preferences.workbuddy_overlay;
        if current.monitor_widget == preferences {
            save_preferences(&current).map_err(|e| e.to_string())?;
            #[cfg(windows)]
            crate::target_overlay::sync(&app, &current.monitor_widget);
            let _ = app.emit("widget-preferences-changed", ());
            return Ok(());
        }
    }
    let monitoring_enabled =
        preferences.project_hooks || preferences.enabled || preferences.sound_enabled;
    if monitoring_enabled {
        if !crate::gateway_integration::is_running() {
            crate::gateway_integration::start_gateway().await;
        }
    }
    let previous = current.monitor_widget.project_hooks;
    let changed = preferences.project_hooks != previous;
    if changed {
        if let Err(error) = sync_project_hooks(preferences.project_hooks) {
            let _ = sync_project_hooks(previous);
            return Err(error);
        }
    }
    current.monitor_widget = preferences;
    if let Err(error) = save_preferences(&current) {
        if changed {
            let _ = sync_project_hooks(previous);
        }
        return Err(error.to_string());
    }
    #[cfg(windows)]
    if overlay_changed {
        crate::target_overlay::sync(&app, &current.monitor_widget);
    }
    crate::monitor_widget::sync_window(&app)?;
    // Notify all webview windows (main + widget) that preferences changed,
    // so each window's React Query cache can invalidate and refetch.
    let _ = app.emit("widget-preferences-changed", ());
    let _ = sync_widget_status(app).await;
    Ok(())
}

pub(crate) fn sync_project_hooks(enabled: bool) -> Result<(), String> {
    let status = crate::gateway_integration::gateway_status();
    let claude = crate::claude_monitor_hook::endpoint_from_gateway_address(&status.address);
    let codex = crate::codex_monitor_hook::endpoint_from_gateway_address(&status.address);
    crate::claude_monitor_hook::sync(enabled, claude.as_deref())?;
    crate::codex_monitor_hook::sync(enabled, codex.as_deref())
}

pub(crate) fn save_widget_position(x: i32, y: i32) -> Result<(), String> {
    let mut current = load_preferences();
    current.monitor_widget.position = Some(WidgetPosition { x, y });
    save_preferences(&current).map_err(|e| e.to_string())
}

pub(crate) fn save_widget_height(height: f64) -> Result<(), String> {
    let mut current = load_preferences();
    current.monitor_widget.standard_height = height;
    save_preferences(&current).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn set_locale(app: AppHandle, locale: String) -> Result<(), String> {
    if !matches!(locale.as_str(), "zh" | "en" | "ja") {
        return Err("unsupported locale".into());
    }
    let mut prefs = load_preferences();
    prefs.locale = Some(locale.clone());
    save_preferences(&prefs).map_err(|e| e.to_string())?;
    let _ = app.emit("locale-changed", locale);
    Ok(())
}

#[tauri::command]
pub fn get_locale() -> Option<String> {
    load_preferences().locale
}

// ── i18n helpers ──────────────────────────────────────────────

struct TrayLabels {
    show: String,
    quit: String,
    runtimes: String,
    no_runtimes: String,
}

fn tray_labels(locale: &str) -> TrayLabels {
    match locale {
        "zh" => TrayLabels {
            show: "显示主界面".into(),
            quit: "退出 Agentacle".into(),
            runtimes: "运行时".into(),
            no_runtimes: "未配置运行时".into(),
        },
        "ja" => TrayLabels {
            show: "Agentacle を表示".into(),
            quit: "Agentacle を終了".into(),
            runtimes: "ランタイム".into(),
            no_runtimes: "ランタイム未設定".into(),
        },
        _ => TrayLabels {
            show: "Show Agentacle".into(),
            quit: "Quit Agentacle".into(),
            runtimes: "Runtimes".into(),
            no_runtimes: "No runtimes".into(),
        },
    }
}

// ── Tray construction ─────────────────────────────────────────

/// Build the tray icon, menu, and event handlers. Called once during `setup()`.
pub fn build_tray(app: &AppHandle) -> Result<(), String> {
    let menu = build_menu(app)?;

    let icon = app
        .default_window_icon()
        .cloned()
        .ok_or_else(|| "no default window icon found".to_string())?;

    let tray = TrayIconBuilder::new()
        .icon(icon)
        .tooltip("Agentacle")
        .menu(&menu)
        .on_menu_event(on_menu_event)
        .on_tray_icon_event(on_tray_icon_event)
        .build(app)
        .map_err(|e| format!("tray build failed: {e}"))?;

    set_tray(tray);

    // Populate the runtime submenu and sync the desktop widget asynchronously.
    let app_clone = app.clone();
    tauri::async_runtime::spawn(async move {
        let _ = rebuild_tray_menu(app_clone.clone()).await;
        let _ = update_tray_tooltip(app_clone.clone());
        let _ = sync_widget_status(app_clone).await;
    });

    Ok(())
}

/// Build the initial menu structure.
fn build_menu(app: &AppHandle) -> Result<Menu<tauri::Wry>, String> {
    let prefs = load_preferences();
    let locale = prefs.locale.as_deref().unwrap_or("en");
    let labels = tray_labels(locale);

    let show = MenuItemBuilder::with_id("show", &labels.show)
        .build(app)
        .map_err(|e| format!("menu item build error: {e}"))?;

    let runtimes_submenu = SubmenuBuilder::new(app, &labels.runtimes)
        .text("no-runtimes", &labels.no_runtimes)
        .build()
        .map_err(|e| format!("submenu build error: {e}"))?;

    let quit = MenuItemBuilder::with_id("quit", &labels.quit)
        .build(app)
        .map_err(|e| format!("menu item build error: {e}"))?;

    MenuBuilder::new(app)
        .item(&show)
        .separator()
        .item(&runtimes_submenu)
        .separator()
        .item(&quit)
        .build()
        .map_err(|e| format!("menu build failed: {e}"))
}

// ── Event handlers ────────────────────────────────────────────

fn on_menu_event(app: &AppHandle, event: tauri::menu::MenuEvent) {
    match event.id().as_ref() {
        "show" => show_main_window(app),
        "quit" => {
            crate::diagnostic_log("quit requested from main tray");
            app.exit(0);
        }
        id if id.starts_with("runtime-") => {
            let runtime_id = id["runtime-".len()..].to_string();
            let app_clone = app.clone();
            tauri::async_runtime::spawn(async move {
                match v2::switch_runtime(&runtime_id).await {
                    Ok((_id, name, _via_gw)) => {
                        let _ = app_clone.emit("tray-runtime-switched", &name);
                        let _ = rebuild_tray_menu(app_clone.clone()).await;
                        let _ = update_tray_tooltip(app_clone);
                    }
                    Err(e) => {
                        tracing::warn!("tray runtime switch failed: {e}");
                    }
                }
            });
        }
        _ => {}
    }
}

fn on_tray_icon_event(tray: &TrayIcon, event: TrayIconEvent) {
    if let TrayIconEvent::Click {
        button: MouseButton::Left,
        button_state: MouseButtonState::Up,
        ..
    } = event
    {
        show_main_window(tray.app_handle());
    }
}

fn show_main_window(app: &AppHandle) {
    if let Err(error) = crate::show_main_window(app) {
        crate::diagnostic_log(&format!("tray show main window failed: {error}"));
        tracing::warn!("tray show main window failed: {error}");
    }
}

// ── Tray menu rebuild (called when runtimes change) ───────────

/// Rebuild the tray menu with the current list of runtimes.
/// Menu hierarchy: Agent → Provider → Runtime (3-level submenus).
/// Called as a Tauri command from the frontend when runtimes are created/deleted/updated,
/// and from the menu event handler after a runtime switch.
#[tauri::command]
pub async fn rebuild_tray_menu(app: AppHandle) -> Result<(), String> {
    let store = v2::open_store().map_err(|e| e.to_string())?;

    // Gather agents, their provider instances, and runtimes.
    let agents = store.list_agents().await.map_err(|e| e.to_string())?;
    let prefs = load_preferences();
    let locale = prefs.locale.as_deref().unwrap_or("en");
    let labels = tray_labels(locale);

    // Collect all data: agent_id -> (agent_name, providers, runtimes)
    struct AgentEntry {
        name: String,
        providers: Vec<ProviderInstance>,
        runtimes: Vec<Runtime>,
    }
    use agentacle_core::{ProviderInstance, Runtime};

    let mut entries: Vec<AgentEntry> = Vec::new();
    for agent in &agents {
        let providers = store.list_instances(&agent.id).await.unwrap_or_default();
        let runtimes = store.list_runtimes(&agent.id).await.unwrap_or_default();
        // Only include agents that have at least one runtime.
        if !runtimes.is_empty() {
            entries.push(AgentEntry {
                name: agent.name.clone(),
                providers,
                runtimes,
            });
        }
    }

    // Build the runtime submenu.
    let submenu = if entries.is_empty() {
        SubmenuBuilder::new(&app, &labels.runtimes)
            .item(
                &MenuItemBuilder::with_id("no-runtimes", &labels.no_runtimes)
                    .enabled(false)
                    .build(&app)
                    .map_err(|e| e.to_string())?,
            )
            .build()
            .map_err(|e| e.to_string())?
    } else {
        let mut builder = SubmenuBuilder::new(&app, &labels.runtimes);
        for entry in &entries {
            // Build provider submenus for this agent.
            let mut agent_sub = SubmenuBuilder::new(&app, &entry.name);

            // Group runtimes by provider instance.
            let mut by_provider: std::collections::HashMap<String, Vec<&Runtime>> =
                std::collections::HashMap::new();
            for rt in &entry.runtimes {
                by_provider
                    .entry(rt.provider_instance_id.clone())
                    .or_default()
                    .push(rt);
            }

            // Sort providers: those with default runtime first, then by name.
            let mut provider_ids: Vec<String> = by_provider.keys().cloned().collect();
            provider_ids.sort_by(|a, b| {
                let a_has_default = by_provider
                    .get(a)
                    .map_or(false, |rts| rts.iter().any(|r| r.is_default));
                let b_has_default = by_provider
                    .get(b)
                    .map_or(false, |rts| rts.iter().any(|r| r.is_default));
                b_has_default.cmp(&a_has_default).then_with(|| {
                    let a_name = entry
                        .providers
                        .iter()
                        .find(|p| &p.id == a)
                        .map(|p| p.name.as_str())
                        .unwrap_or(a);
                    let b_name = entry
                        .providers
                        .iter()
                        .find(|p| &p.id == b)
                        .map(|p| p.name.as_str())
                        .unwrap_or(b);
                    a_name.cmp(b_name)
                })
            });

            for pid in &provider_ids {
                let provider_name = entry
                    .providers
                    .iter()
                    .find(|p| &p.id == pid)
                    .map(|p| p.name.as_str())
                    .unwrap_or(pid);

                let mut provider_sub = SubmenuBuilder::new(&app, provider_name);
                let mut runtimes = by_provider.get(pid).cloned().unwrap_or_default();
                // Sort runtimes: default first, then alphabetically.
                runtimes.sort_by(|a, b| {
                    b.is_default
                        .cmp(&a.is_default)
                        .then_with(|| a.name.cmp(&b.name))
                });

                for rt in runtimes {
                    let label = if rt.is_default {
                        format!("\u{2713} {}", rt.name)
                    } else {
                        rt.name.clone()
                    };
                    let item = MenuItemBuilder::with_id(format!("runtime-{}", rt.id), &label)
                        .build(&app)
                        .map_err(|e| e.to_string())?;
                    provider_sub = provider_sub.item(&item);
                }
                let provider_submenu = provider_sub.build().map_err(|e| e.to_string())?;
                agent_sub = agent_sub.item(&provider_submenu);
            }

            let agent_submenu = agent_sub.build().map_err(|e| e.to_string())?;
            builder = builder.item(&agent_submenu);
        }
        builder.build().map_err(|e| e.to_string())?
    };

    // Rebuild the full menu.
    let show = MenuItemBuilder::with_id("show", &labels.show)
        .build(&app)
        .map_err(|e| e.to_string())?;
    let quit = MenuItemBuilder::with_id("quit", &labels.quit)
        .build(&app)
        .map_err(|e| e.to_string())?;

    let menu = MenuBuilder::new(&app)
        .item(&show)
        .separator()
        .item(&submenu)
        .separator()
        .item(&quit)
        .build()
        .map_err(|e| e.to_string())?;

    with_tray(|tray| {
        let _ = tray.set_menu(Some(menu));
    });

    Ok(())
}

// ── Tray tooltip ──────────────────────────────────────────────

/// Update the tray tooltip to reflect the current default runtime and gateway status.
#[tauri::command]
pub fn update_tray_tooltip(app: AppHandle) -> Result<(), String> {
    let tooltip = build_tooltip_text(&app);
    with_tray(|tray| {
        let _ = tray.set_tooltip(Some(&tooltip));
    });
    Ok(())
}

/// Build the tooltip string. Reads the store synchronously — best-effort, falls back to
/// a generic message if the store is unavailable.
fn build_tooltip_text(_app: &AppHandle) -> String {
    let gateway_running = crate::gateway_integration::is_running();
    let prefs = load_preferences();
    let locale = prefs.locale.as_deref().unwrap_or("en");
    let gw_label = match locale {
        "zh" => {
            if gateway_running {
                "网关: 运行中"
            } else {
                "网关: 已停止"
            }
        }
        "ja" => {
            if gateway_running {
                "ゲートウェイ: 稼働中"
            } else {
                "ゲートウェイ: 停止中"
            }
        }
        _ => {
            if gateway_running {
                "Gateway: running"
            } else {
                "Gateway: stopped"
            }
        }
    };

    // Since store reads are async and this fn is called from sync contexts (periodic timer, menu event),
    // we keep the tooltip simple: show app name + gateway status.
    // The runtime-specific info is available in the tray menu itself.
    format!("Agentacle — {gw_label}")
}

async fn sync_widget_status(app: AppHandle) -> Result<(), String> {
    let widget_preferences = load_preferences().monitor_widget;
    let strip = widget_preferences.enabled && widget_preferences.mode == "strip";
    if !strip && !widget_preferences.sound_enabled {
        return Ok(());
    }

    let snapshot = crate::monitor_widget::monitor_snapshot().await?;

    // Only resize the desktop strip when the number of lights changes.
    if strip {
        let agent_count = snapshot.agents.len() as u64;
        if MONITOR_WIDGET_SYNCED_AGENT_COUNT.swap(agent_count, Ordering::Relaxed) != agent_count {
            let _ = crate::monitor_widget::sync_window(&app);
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_preferences_gain_safe_widget_defaults() {
        let preferences: AppPreferences =
            serde_json::from_str(r#"{"closeToTray":false,"locale":"zh"}"#).unwrap();
        assert!(!preferences.close_to_tray);
        assert!(!preferences.monitor_widget.workbuddy_overlay);
        assert!(preferences.monitor_widget.enabled);
        assert!(preferences.monitor_widget.sound_enabled);
        assert_eq!(preferences.monitor_widget.sound_volume, 0.65);
        assert!(!preferences.monitor_widget.sound_running);
        assert!(preferences.monitor_widget.sound_waiting);
        assert!(preferences.monitor_widget.sound_completed);
        assert!(preferences.monitor_widget.sound_error);
        assert!(!preferences.monitor_widget.sound_cancelled);
        assert!(preferences.monitor_widget.always_on_top);
        assert!(preferences.monitor_widget.auto_snap);
        assert_eq!(preferences.monitor_widget.mode, "standard");
        assert_eq!(preferences.monitor_widget.standard_height, 356.0);
    }

    #[test]
    fn overlay_preference_is_independent_and_recoverable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preferences.json");
        let old = br#"{"monitorWidget":{"enabled":false}}"#;
        std::fs::write(&path, old).unwrap();
        backup_overlay_preferences(&path).unwrap();
        let mut prefs: AppPreferences = serde_json::from_slice(old).unwrap();
        prefs.monitor_widget.workbuddy_overlay = true;
        let value = serde_json::to_value(prefs).unwrap();
        assert_eq!(value["monitorWidget"]["workbuddyOverlay"], true);
        assert_eq!(value["monitorWidget"]["enabled"], false);
        std::fs::write(&path, b"{").unwrap();
        assert!(backup_overlay_preferences(&path).is_err());
        assert_eq!(
            std::fs::read(path.with_extension("before-overlay.json")).unwrap(),
            old
        );
    }

    #[test]
    fn existing_widget_preferences_gain_default_height() {
        let preferences: AppPreferences = serde_json::from_str(
            r#"{"monitorWidget":{"trayStatusEnabled":true,"enabled":true,"mode":"strip","autoSnap":true,"alwaysOnTop":true}}"#,
        )
        .unwrap();
        assert_eq!(preferences.monitor_widget.standard_height, 356.0);
        assert!(preferences.monitor_widget.enabled);
        assert!(serde_json::to_value(&preferences).unwrap()["monitorWidget"]
            .get("trayStatusEnabled")
            .is_none());
    }
}
