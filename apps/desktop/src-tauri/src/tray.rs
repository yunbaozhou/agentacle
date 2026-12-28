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
use tauri::image::Image;
use tauri::menu::{Menu, MenuBuilder, MenuItemBuilder, SubmenuBuilder};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager};

use crate::v2;

/// The primary app icon is stable. Live agent lights use a separate tray icon
/// so monitoring can never replace Agentacle's application identity.
static TRAY_HANDLE: OnceLock<Mutex<Option<TrayIcon>>> = OnceLock::new();
static MONITOR_TRAY_HANDLE: OnceLock<Mutex<Option<TrayIcon>>> = OnceLock::new();
static MONITOR_TRAY_VISIBLE: OnceLock<Mutex<Option<bool>>> = OnceLock::new();
static MONITOR_WIDGET_SYNCED_AGENT_COUNT: AtomicU64 = AtomicU64::new(u64::MAX);

fn tray_lock() -> &'static Mutex<Option<TrayIcon>> {
    TRAY_HANDLE.get_or_init(|| Mutex::new(None))
}

fn set_tray(tray: TrayIcon) {
    if let Ok(mut guard) = tray_lock().lock() {
        *guard = Some(tray);
    }
}

fn monitor_tray_lock() -> &'static Mutex<Option<TrayIcon>> {
    MONITOR_TRAY_HANDLE.get_or_init(|| Mutex::new(None))
}

fn monitor_tray_visible_lock() -> &'static Mutex<Option<bool>> {
    MONITOR_TRAY_VISIBLE.get_or_init(|| Mutex::new(None))
}

fn set_monitor_tray(tray: TrayIcon) {
    if let Ok(mut guard) = monitor_tray_lock().lock() {
        *guard = Some(tray);
    }
}

fn remember_monitor_tray_visible(visible: bool) {
    if let Ok(mut guard) = monitor_tray_visible_lock().lock() {
        *guard = Some(visible);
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

fn with_monitor_tray<F>(f: F)
where
    F: FnOnce(&TrayIcon),
{
    if let Ok(guard) = monitor_tray_lock().lock() {
        if let Some(ref tray) = *guard {
            f(tray);
        }
    }
}

fn set_monitor_tray_visible(visible: bool) -> Result<(), String> {
    let mut visible_guard = monitor_tray_visible_lock()
        .lock()
        .map_err(|_| "monitor tray visibility lock poisoned".to_string())?;
    if *visible_guard == Some(visible) {
        return Ok(());
    }

    let tray = monitor_tray_lock()
        .lock()
        .map_err(|_| "monitor tray lock poisoned".to_string())?
        .clone();

    if let Some(tray) = tray {
        tray.set_visible(visible)
            .map_err(|e| format!("monitor tray visibility failed: {e}"))?;
        *visible_guard = Some(visible);
    }

    Ok(())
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
    pub tray_status_enabled: bool,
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
            tray_status_enabled: true,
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
    let monitoring_enabled = preferences.project_hooks
        || preferences.enabled
        || preferences.tray_status_enabled
        || preferences.sound_enabled;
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
    let _ = update_tray_status(app).await;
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

    let monitor_tray = TrayIconBuilder::with_id("runtime-monitor")
        .icon(render_single_light_icon(status_color("gray")))
        .tooltip("Agentacle Monitor")
        .show_menu_on_left_click(false)
        .on_tray_icon_event(on_monitor_tray_icon_event)
        .build(app)
        .map_err(|e| format!("monitor tray build failed: {e}"))?;
    let monitor_visible = load_preferences().monitor_widget.tray_status_enabled;
    set_monitor_tray(monitor_tray);
    remember_monitor_tray_visible(true);
    if !monitor_visible {
        set_monitor_tray_visible(false)?;
    }

    // Populate the runtime submenu and the optional live status icon asynchronously.
    let app_clone = app.clone();
    tauri::async_runtime::spawn(async move {
        let _ = rebuild_tray_menu(app_clone.clone()).await;
        let _ = update_tray_status(app_clone).await;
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
        "quit" => app.exit(0),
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

fn on_monitor_tray_icon_event(tray: &TrayIcon, event: TrayIconEvent) {
    if let TrayIconEvent::Click {
        button: MouseButton::Left,
        button_state: MouseButtonState::Up,
        ..
    } = event
    {
        show_tray_target(tray.app_handle());
    }
}

fn show_tray_target(app: &AppHandle) {
    let preferences = load_preferences().monitor_widget;
    if preferences.tray_status_enabled && preferences.enabled {
        if let Some(window) = app.get_webview_window(crate::monitor_widget::WINDOW_LABEL) {
            // Restore before measuring the widget against the current work area.
            let result = window
                .unminimize()
                .map_err(|err| err.to_string())
                .and_then(|_| crate::monitor_widget::sync_window(app))
                .and_then(|_| window.set_focus().map_err(|err| err.to_string()));
            match result {
                Ok(()) => return,
                Err(error) => tracing::warn!("tray restore monitor widget failed: {error}"),
            }
        }
    }
    show_main_window(app);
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

pub async fn update_tray_status(app: AppHandle) -> Result<bool, String> {
    let preferences = load_preferences();
    let widget_preferences = &preferences.monitor_widget;
    if !widget_preferences.tray_status_enabled {
        let _ = set_monitor_tray_visible(false);
        update_tray_tooltip(app.clone())?;
        if !widget_preferences.sound_enabled {
            return Ok(false);
        }
    }

    let snapshot = crate::monitor_widget::monitor_snapshot().await?;

    // Avoid driving the OS window manager on every tray tick. Window resizing
    // emits move/resize events, which can starve the UI message loop when done
    // continuously. The strip only needs a size sync when its lamp count changes;
    // preference changes already call `sync_window` directly.
    if widget_preferences.enabled && widget_preferences.mode == "strip" {
        let agent_count = snapshot.agents.len() as u64;
        if MONITOR_WIDGET_SYNCED_AGENT_COUNT.swap(agent_count, Ordering::Relaxed) != agent_count {
            let _ = crate::monitor_widget::sync_window(&app);
        }
    }

    if widget_preferences.tray_status_enabled {
        let icon = render_monitor_tray_icon(&snapshot);
        let tooltip =
            build_monitor_tooltip(&snapshot, preferences.locale.as_deref().unwrap_or("en"));
        with_monitor_tray(|tray| {
            let _ = tray.set_icon(Some(icon));
            let _ = tray.set_tooltip(Some(&tooltip));
        });
        let _ = set_monitor_tray_visible(true);
    }
    Ok(snapshot
        .agents
        .iter()
        .any(|agent| agent.attention.is_some()))
}

const TRAY_ICON_SIZE: u32 = 32;

fn render_monitor_tray_icon(snapshot: &crate::monitor_widget::MonitorSnapshot) -> Image<'static> {
    let agents: Vec<&crate::monitor_widget::MonitorAgentGroup> = snapshot
        .agents
        .iter()
        .filter(|a| a.health != "gray" || a.attention.is_some() || !a.projects.is_empty())
        .collect();

    if agents.is_empty() {
        return render_single_light_icon(status_color("gray"));
    }

    // Aggregate to a single light: pick the worst-severity agent's color.
    let mut worst_agent = agents[0];
    let mut worst_severity = 0u8;
    for agent in &agents {
        let (color, severity) = resolve_agent_color(agent);
        if severity > worst_severity {
            worst_severity = severity;
            worst_agent = agent;
        }
        // Use the worst color, but keep scanning for a more severe one.
        let _ = color;
    }
    let (aggregated_color, _) = resolve_agent_color(worst_agent);
    render_single_light_icon(aggregated_color)
}

/// Resolve the display color and severity for a single agent, accounting for
/// attention flash states.
fn resolve_agent_color(agent: &crate::monitor_widget::MonitorAgentGroup) -> ([u8; 4], u8) {
    if let Some(attention) = agent.attention.as_deref() {
        let base = match attention {
            "error" => (status_color("red"), 4u8),
            "completed" => (status_color("green"), 1u8),
            "cancelled" => (status_color("gray"), 0u8),
            _ => (status_color(&agent.health), health_severity(&agent.health)),
        };
        if !attention_flash_on(attention, agent.attention_elapsed_ms) {
            (dim_color(base.0), base.1)
        } else {
            base
        }
    } else {
        (status_color(&agent.health), health_severity(&agent.health))
    }
}

fn health_severity(health: &str) -> u8 {
    match health {
        "red" => 4,
        "amber" => 3,
        "blue" => 2,
        "green" => 1,
        _ => 0,
    }
}

fn attention_flash_on(attention: &str, elapsed_ms: u64) -> bool {
    let half_period_ms = match attention {
        "completed" => 400,
        "error" | "cancelled" => 500,
        _ => return true,
    };
    (elapsed_ms / half_period_ms) % 2 == 0
}

fn render_single_light_icon(color: [u8; 4]) -> Image<'static> {
    let mut rgba = vec![0; (TRAY_ICON_SIZE * TRAY_ICON_SIZE * 4) as usize];
    // Outer rim — slightly darker than main color for depth
    draw_circle(&mut rgba, 16, 16, 15, darken(color, 0.75));
    // Main sphere body
    draw_circle(&mut rgba, 16, 16, 14, color);
    // Upper-left broad highlight — lighten existing pixels
    draw_circle_blended(&mut rgba, 12, 11, 6, brighten(color), 0.30);
    // Specular highlight — bright spot
    draw_circle_blended(&mut rgba, 11, 10, 3, [255, 255, 255, 255], 0.55);
    // Lower-right shadow — adds spherical depth
    draw_circle_blended(&mut rgba, 19, 20, 5, [0, 0, 0, 255], 0.22);
    Image::new_owned(rgba, TRAY_ICON_SIZE, TRAY_ICON_SIZE)
}

fn brighten(color: [u8; 4]) -> [u8; 4] {
    [
        color[0].saturating_add(72),
        color[1].saturating_add(72),
        color[2].saturating_add(72),
        230,
    ]
}

fn darken(color: [u8; 4], factor: f64) -> [u8; 4] {
    [
        (color[0] as f64 * factor) as u8,
        (color[1] as f64 * factor) as u8,
        (color[2] as f64 * factor) as u8,
        255,
    ]
}

/// Dim a color to ~35% brightness for the off-phase of an attention blink.
/// Preserves hue, drops luminance so the tray light visibly pulses.
fn dim_color(color: [u8; 4]) -> [u8; 4] {
    [
        (color[0] as u16 * 35 / 100) as u8,
        (color[1] as u16 * 35 / 100) as u8,
        (color[2] as u16 * 35 / 100) as u8,
        255,
    ]
}

fn draw_circle(rgba: &mut [u8], center_x: i32, center_y: i32, radius: i32, color: [u8; 4]) {
    for y in (center_y - radius)..=(center_y + radius) {
        for x in (center_x - radius)..=(center_x + radius) {
            let dx = x - center_x;
            let dy = y - center_y;
            if dx * dx + dy * dy <= radius * radius {
                set_pixel(rgba, x, y, color);
            }
        }
    }
}

/// Draw a circle that blends onto existing pixels with a given opacity (0.0–1.0).
fn draw_circle_blended(
    rgba: &mut [u8],
    center_x: i32,
    center_y: i32,
    radius: i32,
    color: [u8; 4],
    opacity: f64,
) {
    for y in (center_y - radius)..=(center_y + radius) {
        for x in (center_x - radius)..=(center_x + radius) {
            let dx = x - center_x;
            let dy = y - center_y;
            if dx * dx + dy * dy <= radius * radius {
                blend_pixel(rgba, x, y, color, opacity);
            }
        }
    }
}

fn set_pixel(rgba: &mut [u8], x: i32, y: i32, color: [u8; 4]) {
    if x < 0 || y < 0 || x >= TRAY_ICON_SIZE as i32 || y >= TRAY_ICON_SIZE as i32 {
        return;
    }
    let offset = ((y as u32 * TRAY_ICON_SIZE + x as u32) * 4) as usize;
    rgba[offset..offset + 4].copy_from_slice(&color);
}

fn blend_pixel(rgba: &mut [u8], x: i32, y: i32, color: [u8; 4], opacity: f64) {
    if x < 0 || y < 0 || x >= TRAY_ICON_SIZE as i32 || y >= TRAY_ICON_SIZE as i32 {
        return;
    }
    let offset = ((y as u32 * TRAY_ICON_SIZE + x as u32) * 4) as usize;
    let t = opacity;
    let inv = 1.0 - t;
    rgba[offset] = (color[0] as f64 * t + rgba[offset] as f64 * inv) as u8;
    rgba[offset + 1] = (color[1] as f64 * t + rgba[offset + 1] as f64 * inv) as u8;
    rgba[offset + 2] = (color[2] as f64 * t + rgba[offset + 2] as f64 * inv) as u8;
    // Keep existing alpha (always 255 for opaque pixels).
}

fn status_color(health: &str) -> [u8; 4] {
    match health {
        "blue" => [14, 165, 233, 255],
        "green" => [34, 197, 94, 255],
        "amber" => [245, 158, 11, 255],
        "red" => [239, 68, 68, 255],
        _ => [100, 116, 139, 255],
    }
}

fn build_monitor_tooltip(
    snapshot: &crate::monitor_widget::MonitorSnapshot,
    locale: &str,
) -> String {
    let mut lines = vec![match locale {
        "zh" => "Agentacle 状态灯".to_string(),
        "ja" => "Agentacle モニター".to_string(),
        _ => "Agentacle Monitor".to_string(),
    }];

    let pending: Vec<_> = snapshot
        .agents
        .iter()
        .flat_map(|a| &a.projects)
        .filter(|p| matches!(p.health.as_str(), "amber" | "red"))
        .collect();
    if let Some(oldest) = pending.iter().max_by_key(|p| p.activity_age_seconds) {
        let label = match locale {
            "zh" => "待处理",
            "ja" => "要確認",
            _ => "Needs attention",
        };
        lines.push(format!(
            "{label} {} · {} · {}m",
            pending.len(),
            oldest.name,
            oldest.activity_age_seconds / 60
        ));
    }

    if snapshot.agents.is_empty() {
        lines.push(match locale {
            "zh" => "无活动智能体".to_string(),
            "ja" => "アクティブなエージェントなし".to_string(),
            _ => "No active agents".to_string(),
        });
    } else {
        for agent in &snapshot.agents {
            let name = &agent.category_name;
            if agent.projects.is_empty() {
                let state = phase_label(locale, &agent.phase);
                lines.push(format!("{name}: {state}"));
            } else {
                for project in &agent.projects {
                    let pname = if project.name == "__unattributed__" {
                        match locale {
                            "zh" => "未识别项目",
                            "ja" => "未帰属プロジェクト",
                            _ => "Unattributed",
                        }
                    } else {
                        project.name.as_str()
                    };
                    let state = phase_label(locale, &project.phase);
                    lines.push(format!("{name}: {pname} — {state}"));
                }
            }
        }
    }

    truncate_chars(&lines.join("\n"), 255)
}

fn phase_label<'a>(locale: &str, phase: &'a str) -> &'a str {
    match locale {
        "zh" => match phase {
            "running" | "active_session" => "运行中",
            "running_tool" => "执行工具",
            "completed" => "正常结束",
            "waiting_for_permission" => "等待授权",
            "waiting_for_input" => "等待输入",
            "retrying" => "重试中",
            "cancelled" => "已取消",
            "gateway_offline" => "Gateway 已停止",
            "unconfigured" => "未配置",
            "waiting_for_activity" => "等待活动",
            "idle" => "最近无活动",
            "authentication_error" => "鉴权失败",
            "rate_limited" => "请求受限",
            "provider_error" => "服务商异常",
            "request_error" => "请求失败",
            "healthy" => "最近请求正常",
            _ => phase,
        },
        "ja" => match phase {
            "running" | "active_session" => "実行中",
            "running_tool" => "ツール使用中",
            "completed" => "完了",
            "waiting_for_permission" => "承認待ち",
            "waiting_for_input" => "入力待ち",
            "retrying" => "再試行中",
            "cancelled" => "キャンセル済み",
            "gateway_offline" => "ゲートウェイ停止",
            "unconfigured" => "未設定",
            "waiting_for_activity" => "アクティビティ待ち",
            "idle" => "最近の活動なし",
            "authentication_error" => "認証失敗",
            "rate_limited" => "レート制限中",
            "provider_error" => "プロバイダエラー",
            "request_error" => "リクエスト失敗",
            "healthy" => "最近のリクエスト正常",
            _ => phase,
        },
        _ => match phase {
            "running" | "active_session" => "Running",
            "running_tool" => "Using tool",
            "completed" => "Completed",
            "waiting_for_permission" => "Needs approval",
            "waiting_for_input" => "Waiting for input",
            "retrying" => "Retrying",
            "cancelled" => "Cancelled",
            "gateway_offline" => "Gateway stopped",
            "unconfigured" => "Not configured",
            "waiting_for_activity" => "Waiting for activity",
            "idle" => "No recent activity",
            "authentication_error" => "Authentication failed",
            "rate_limited" => "Rate limited",
            "provider_error" => "Provider error",
            "request_error" => "Request failed",
            "healthy" => "Recent request healthy",
            _ => phase,
        },
    }
}

fn truncate_chars(value: &str, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        value.to_string()
    } else {
        value
            .chars()
            .take(max_chars.saturating_sub(1))
            .collect::<String>()
            + "…"
    }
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
        assert!(preferences.monitor_widget.tray_status_enabled);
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
            r#"{"monitorWidget":{"enabled":true,"mode":"strip","autoSnap":true,"alwaysOnTop":true}}"#,
        )
        .unwrap();
        assert_eq!(preferences.monitor_widget.standard_height, 356.0);
        assert!(preferences.monitor_widget.tray_status_enabled);
    }

    #[test]
    fn taskbar_icon_renders_single_aggregated_light() {
        let image = render_single_light_icon(status_color("amber"));
        let pixel = |x: u32, y: u32| {
            let offset = ((y * TRAY_ICON_SIZE + x) * 4) as usize;
            &image.rgba()[offset..offset + 4]
        };

        // Pixel inside the main circle but outside all overlay zones
        // (highlight at 12,11 r=6; specular at 11,10 r=3; shadow at 19,20 r=5).
        assert_eq!(pixel(20, 15), status_color("amber"));
        // Edge of the canvas (outside r=15 circle) is transparent.
        assert_eq!(pixel(0, 16), [0, 0, 0, 0]);
        assert_eq!(image.width(), 32);
        assert_eq!(image.height(), 32);
    }

    #[test]
    fn dim_color_produces_visible_off_phase() {
        let red = status_color("red");
        let dimmed = dim_color(red);
        // Each channel is reduced to ~35%.
        assert!(dimmed[0] < red[0]);
        assert!(dimmed[1] < red[1]);
        assert!(dimmed[2] < red[2]);
        // Alpha stays fully opaque.
        assert_eq!(dimmed[3], 255);
        // Spot-check: red channel 239 * 35% ≈ 83.
        assert!((dimmed[0] as i32 - (red[0] as i32 * 35 / 100)).abs() <= 1);
    }

    #[test]
    fn terminal_attention_flashes_for_a_finite_window() {
        assert!(attention_flash_on("completed", 0));
        assert!(!attention_flash_on("completed", 400));
        assert!(attention_flash_on("completed", 800));
        assert!(!attention_flash_on("error", 500));
        assert!(attention_flash_on("cancelled", 1_000));
    }

    #[test]
    fn multi_agent_tray_icon_renders_single_aggregated_light() {
        use crate::monitor_widget::MonitorAgentGroup;

        fn make_agent(name: &str, health: &str) -> MonitorAgentGroup {
            MonitorAgentGroup {
                agent_id: name.to_lowercase(),
                name: name.to_string(),
                category_name: name.to_string(),
                category_icon_b64: None,
                health: health.to_string(),
                phase: "running".to_string(),
                projects: vec![],
                hidden_project_count: 0,
                total_tokens: 0,
                attention: None,
                attention_elapsed_ms: 0,
            }
        }

        let snapshot = crate::monitor_widget::MonitorSnapshot {
            gateway_running: true,
            agents: vec![
                make_agent("OpenClaw", "blue"),
                make_agent("Claude", "green"),
                make_agent("Codex", "amber"),
            ],
            summary: Default::default(),
            sessions: Vec::new(),
            checked_at: "2026-01-01T00:00:00Z".to_string(),
        };

        let image = render_monitor_tray_icon(&snapshot);
        assert_eq!(image.width(), 32);
        assert_eq!(image.height(), 32);

        // Should render a single aggregated light — pick a pixel inside the
        // main circle but outside highlight/shadow overlay zones.
        // The worst-severity color is amber (amber > blue > green).
        let rgba = image.rgba();
        let test_offset = ((15 * TRAY_ICON_SIZE + 20) * 4) as usize;
        let test_color = &rgba[test_offset..test_offset + 4];
        assert_eq!(test_color, status_color("amber"));
    }

    #[test]
    fn taskbar_phase_labels_follow_the_selected_locale() {
        assert_eq!(phase_label("zh", "waiting_for_permission"), "等待授权");
        assert_eq!(
            phase_label("en", "waiting_for_permission"),
            "Needs approval"
        );
        assert_eq!(phase_label("en", "custom_phase"), "custom_phase");
    }
}
