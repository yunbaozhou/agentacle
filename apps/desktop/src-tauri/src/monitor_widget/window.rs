//! The widget window: creating it, docking it to screen edges, resizing
//! and remembering where the user left it.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DockEdge {
    Left,
    Right,
    Top,
    Bottom,
}

impl DockEdge {
    pub(crate) fn is_horizontal(self) -> bool {
        matches!(self, Self::Top | Self::Bottom)
    }

    pub(crate) fn as_u64(self) -> u64 {
        match self {
            Self::Left => 1,
            Self::Right => 2,
            Self::Top => 3,
            Self::Bottom => 4,
        }
    }

    pub(crate) fn from_u64(v: u64) -> Option<Self> {
        match v {
            1 => Some(Self::Left),
            2 => Some(Self::Right),
            3 => Some(Self::Top),
            4 => Some(Self::Bottom),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SnapTarget {
    pub(crate) position: PhysicalPosition<i32>,
    pub(crate) edge: Option<DockEdge>,
}

pub fn sync_window(app: &AppHandle) -> Result<(), String> {
    let prefs = tray::load_preferences().monitor_widget;
    if !prefs.enabled {
        if let Some(window) = app.get_webview_window(WINDOW_LABEL) {
            let _ = window.hide();
        }
        return Ok(());
    }

    let (window, was_created) = match app.get_webview_window(WINDOW_LABEL) {
        Some(window) => (window, false),
        None => (
            WebviewWindowBuilder::new(app, WINDOW_LABEL, WebviewUrl::App("widget.html".into()))
                .title("Agentacle Monitor")
                .inner_size(STANDARD_WIDTH, STANDARD_HEIGHT)
                .resizable(true)
                .decorations(false)
                .transparent(true)
                .background_color(Color(0, 0, 0, 0))
                .shadow(false)
                .always_on_top(prefs.always_on_top)
                .skip_taskbar(true)
                .visible(false)
                .build()
                .map_err(|err| format!("failed to create monitor widget: {err}"))?,
            true,
        ),
    };

    // Background lamp-count changes must not resize or move an iconic window.
    if window.is_minimized().map_err(|err| err.to_string())? {
        return Ok(());
    }
    let previous_position = window.outer_position().ok();
    let previous_size = window.outer_size().ok();
    let persisted_position = prefs
        .position
        .map(|position| PhysicalPosition::new(position.x, position.y));
    let monitor = persisted_position
        .and_then(|position| monitor_containing_position(&window, position))
        .or_else(|| window.current_monitor().ok().flatten())
        .or_else(|| window.primary_monitor().ok().flatten());
    let scale = monitor
        .as_ref()
        .map(|monitor| monitor.scale_factor())
        .or_else(|| window.scale_factor().ok())
        .unwrap_or(1.0);
    let strip_horizontal = prefs.mode == "strip"
        && previous_position
            .zip(previous_size)
            .zip(monitor.as_ref())
            .and_then(|((position, size), monitor)| {
                dock_edge(
                    position,
                    size,
                    monitor.work_area().position,
                    monitor.work_area().size,
                    scale,
                )
            })
            .or_else(|| {
                prefs
                    .position
                    .zip(monitor.as_ref())
                    .and_then(|(position, monitor)| {
                        persisted_strip_edge(
                            PhysicalPosition::new(position.x, position.y),
                            monitor.work_area().position,
                            monitor.work_area().size,
                            scale,
                        )
                    })
            })
            .is_some_and(DockEdge::is_horizontal);
    let standard_height = prefs
        .standard_height
        .clamp(STANDARD_MIN_HEIGHT, STANDARD_MAX_HEIGHT);
    let strip_long = compute_strip_long_side(cached_agent_count());
    let (width, height) = if prefs.mode == "strip" && strip_horizontal {
        (strip_long, STRIP_SHORT_SIDE)
    } else if prefs.mode == "strip" {
        (STRIP_SHORT_SIDE, strip_long)
    } else {
        (STANDARD_WIDTH, standard_height)
    };
    let target_size = PhysicalSize::new(
        (width * scale).round() as u32,
        (height * scale).round() as u32,
    );
    let anchored_position = (!was_created)
        .then_some(previous_position)
        .flatten()
        .zip(previous_size)
        .zip(monitor.as_ref())
        .map(|((position, size), monitor)| {
            let work_area = monitor.work_area();
            anchored_resize_position(
                position,
                size,
                target_size,
                work_area.position,
                work_area.size,
                scale,
            )
        });

    // Clear the previous mode's constraints before changing dimensions.
    window
        .set_min_size(Option::<LogicalSize<f64>>::None)
        .map_err(|err| err.to_string())?;
    window
        .set_max_size(Option::<LogicalSize<f64>>::None)
        .map_err(|err| err.to_string())?;
    // Widget dimensions are UI dimensions. PhysicalSize shrinks and clips the
    // content on Windows displays using 125-200% scaling.
    window
        .set_size(LogicalSize::new(width, height))
        .map_err(|err| err.to_string())?;
    if prefs.mode == "strip" {
        window.set_resizable(false).map_err(|err| err.to_string())?;
    } else {
        window
            .set_min_size(Some(LogicalSize::new(STANDARD_WIDTH, STANDARD_MIN_HEIGHT)))
            .map_err(|err| err.to_string())?;
        window
            .set_max_size(Some(LogicalSize::new(STANDARD_WIDTH, STANDARD_MAX_HEIGHT)))
            .map_err(|err| err.to_string())?;
        window.set_resizable(true).map_err(|err| err.to_string())?;
    }
    window
        .set_always_on_top(prefs.always_on_top)
        .map_err(|err| err.to_string())?;
    let preferred_position = anchored_position
        .or(persisted_position)
        .or(previous_position);
    if let Some(position) = preferred_position {
        let position = monitor.as_ref().map_or(position, |monitor| {
            clamped_position(
                position,
                target_size,
                monitor.work_area().position,
                monitor.work_area().size,
            )
        });
        let _ = window.set_position(position);
    }
    window.show().map_err(|err| err.to_string())?;
    Ok(())
}

pub(crate) fn monitor_containing_position(
    window: &tauri::WebviewWindow,
    position: PhysicalPosition<i32>,
) -> Option<Monitor> {
    window
        .available_monitors()
        .ok()?
        .into_iter()
        .find(|monitor| physical_rect_contains(position, *monitor.position(), *monitor.size()))
}

pub(crate) fn physical_rect_contains(
    position: PhysicalPosition<i32>,
    rect_position: PhysicalPosition<i32>,
    rect_size: PhysicalSize<u32>,
) -> bool {
    let right = rect_position.x.saturating_add_unsigned(rect_size.width);
    let bottom = rect_position.y.saturating_add_unsigned(rect_size.height);
    position.x >= rect_position.x
        && position.x < right
        && position.y >= rect_position.y
        && position.y < bottom
}

#[tauri::command]
pub fn sync_monitor_widget(app: AppHandle) -> Result<(), String> {
    sync_window(&app)
}

#[tauri::command]
pub fn show_agentacle(app: AppHandle) {
    if let Err(error) = crate::show_main_window(&app) {
        crate::diagnostic_log(&format!("widget show main window failed: {error}"));
        tracing::warn!("widget show main window failed: {error}");
    }
}

pub(crate) fn usable_widget_geometry(event: &tauri::WindowEvent, minimized: bool) -> bool {
    if minimized {
        return false;
    }
    match event {
        // Windows can deliver the iconic position during a minimize/restore
        // transition. Snapping it causes another move to the same sentinel.
        tauri::WindowEvent::Moved(position) => *position != PhysicalPosition::new(-32000, -32000),
        tauri::WindowEvent::Resized(size) => size.width > 0 && size.height > 0,
        _ => false,
    }
}

pub fn handle_window_event(window: &tauri::Window, event: &tauri::WindowEvent) {
    if window.label() != WINDOW_LABEL {
        return;
    }

    if let tauri::WindowEvent::CloseRequested { api, .. } = event {
        api.prevent_close();
        let _ = window.hide();
        let app = window.app_handle().clone();
        tauri::async_runtime::spawn(async move {
            if let Err(error) = disable_widget(app).await {
                tracing::warn!("failed to disable monitor widget after close: {error}");
            }
        });
        return;
    }

    if !usable_widget_geometry(event, window.is_minimized().unwrap_or(true)) {
        return;
    }

    if let tauri::WindowEvent::Resized(size) = event {
        let prefs = tray::load_preferences().monitor_widget;
        if prefs.mode == "standard" {
            let scale = window.scale_factor().unwrap_or(1.0);
            let height =
                (size.height as f64 / scale).clamp(STANDARD_MIN_HEIGHT, STANDARD_MAX_HEIGHT);
            let generation = HEIGHT_SAVE_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_millis(300)).await;
                if HEIGHT_SAVE_GENERATION.load(Ordering::SeqCst) == generation {
                    let _ = tray::save_widget_height(height);
                }
            });
        }
        return;
    }

    let tauri::WindowEvent::Moved(position) = event else {
        return;
    };
    let prefs = tray::load_preferences().monitor_widget;
    if !prefs.auto_snap {
        return;
    }
    let Ok(Some(monitor)) = window.current_monitor() else {
        return;
    };
    let Ok(size) = window.outer_size() else {
        return;
    };

    let sticky_raw = STICKY_EDGE.load(Ordering::Relaxed);
    let sticky_edge = DockEdge::from_u64(sticky_raw);
    let suppressed_edge = DockEdge::from_u64(SUPPRESSED_SNAP_EDGE.load(Ordering::Relaxed));
    let contact_threshold = (SNAP_RESTICK_DISTANCE_LOGICAL * monitor.scale_factor()).round() as i32;
    let active_edge = sticky_edge.or(suppressed_edge);
    let (transfer_edge, mut transferred_from) = if prefs.mode == "strip" {
        strip_edge_transfer(
            active_edge,
            DockEdge::from_u64(TRANSFERRED_FROM_EDGE.load(Ordering::Relaxed)),
            *position,
            size,
            monitor.work_area().position,
            monitor.work_area().size,
            contact_threshold,
        )
    } else {
        (None, None)
    };
    let mut target = snap_position(
        *position,
        size,
        monitor.work_area().position,
        monitor.work_area().size,
        monitor.scale_factor(),
        (prefs.mode == "strip").then_some(size.width > size.height),
    );
    if prefs.mode == "strip" {
        if let Some(destination_edge) = transfer_edge {
            target = SnapTarget {
                position: position_on_edge(
                    destination_edge,
                    *position,
                    size,
                    monitor.work_area().position,
                    monitor.work_area().size,
                ),
                edge: Some(destination_edge),
            };
        }
    }

    // --- Edge pull-away smoothing ----------------------------------------
    // Once a snapped strip is pulled a few pixels inward, ignore that same edge
    // until movement settles so the native drag loop is not snapped backward.
    let release_threshold =
        (SNAP_DRAG_RELEASE_DISTANCE_LOGICAL * monitor.scale_factor()).round() as i32;
    let restick_threshold = (SNAP_RESTICK_DISTANCE_LOGICAL * monitor.scale_factor()).round() as i32;
    let (effective_target, next_sticky_edge, next_suppressed_edge) = smooth_snap_target(
        *position,
        size,
        monitor.work_area().position,
        monitor.work_area().size,
        target,
        sticky_edge,
        suppressed_edge,
        release_threshold,
        restick_threshold,
        prefs.mode == "strip",
        transfer_edge.is_some(),
    );
    STICKY_EDGE.store(
        next_sticky_edge.map_or(0, DockEdge::as_u64),
        Ordering::Relaxed,
    );
    if transfer_edge.is_some() {
        transferred_from = active_edge;
    }
    TRANSFERRED_FROM_EDGE.store(
        transferred_from.map_or(0, DockEdge::as_u64),
        Ordering::Relaxed,
    );
    SUPPRESSED_SNAP_EDGE.store(
        next_suppressed_edge.map_or(0, DockEdge::as_u64),
        Ordering::Relaxed,
    );

    let strip = prefs.mode == "strip";
    let mut target_position = effective_target.position;
    if let Some(edge) = effective_target
        .edge
        .filter(|edge| strip && edge.is_horizontal() != (size.width > size.height))
    {
        target_position = rotate_strip(window, &monitor, target_position, edge);
    }
    if target_position != *position {
        let _ = window.set_position(target_position);
    }

    // Persist only after movement settles. Keeping this in Rust means a
    // frontend listener permission can never break snap or position restore.
    let generation = POSITION_SAVE_GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    let window = window.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        if POSITION_SAVE_GENERATION.load(Ordering::SeqCst) != generation {
            return;
        }
        SUPPRESSED_SNAP_EDGE.store(0, Ordering::Relaxed);
        TRANSFERRED_FROM_EDGE.store(0, Ordering::Relaxed);
        // A drag can end while the previous edge still suppresses
        // perpendicular snapping, with no further move to retry it.
        if strip {
            target_position = settle_strip(&window, generation).unwrap_or(target_position);
        }
        if POSITION_SAVE_GENERATION.load(Ordering::SeqCst) == generation {
            let _ = tray::save_widget_position(target_position.x, target_position.y);
        }
    });
}

pub(crate) fn rotate_strip(
    window: &tauri::Window,
    monitor: &Monitor,
    position: PhysicalPosition<i32>,
    edge: DockEdge,
) -> PhysicalPosition<i32> {
    let long = compute_strip_long_side(cached_agent_count());
    let size = if edge.is_horizontal() {
        LogicalSize::new(long, STRIP_SHORT_SIDE)
    } else {
        LogicalSize::new(STRIP_SHORT_SIDE, long)
    };
    let _ = window.set_size(size);
    position_on_edge(
        edge,
        position,
        size.to_physical(monitor.scale_factor()),
        monitor.work_area().position,
        monitor.work_area().size,
    )
}

pub(crate) fn settle_strip(
    window: &tauri::Window,
    generation: u64,
) -> Option<PhysicalPosition<i32>> {
    let prefs = tray::load_preferences().monitor_widget;
    if !prefs.enabled || !prefs.auto_snap || prefs.mode != "strip" || window.is_minimized().ok()? {
        return None;
    }
    let monitor = window.current_monitor().ok()??;
    let position = window.outer_position().ok()?;
    let size = window.outer_size().ok()?;
    let edge = settled_strip_rotation(
        position,
        size,
        monitor.work_area().position,
        monitor.work_area().size,
        monitor.scale_factor(),
    )?;
    if POSITION_SAVE_GENERATION.load(Ordering::SeqCst) != generation {
        return None;
    }
    STICKY_EDGE.store(edge.as_u64(), Ordering::Relaxed);
    let target = rotate_strip(window, &monitor, position, edge);
    if target != position {
        let _ = window.set_position(target);
    }
    Some(target)
}

pub(crate) fn settled_strip_rotation(
    position: PhysicalPosition<i32>,
    size: PhysicalSize<u32>,
    origin: PhysicalPosition<i32>,
    work_area: PhysicalSize<u32>,
    scale: f64,
) -> Option<DockEdge> {
    let horizontal = size.width > size.height;
    snap_position(position, size, origin, work_area, scale, Some(horizontal))
        .edge
        .filter(|edge| edge.is_horizontal() != horizontal)
}

pub(crate) async fn disable_widget(app: AppHandle) -> Result<(), String> {
    let mut preferences = tray::load_preferences().monitor_widget;
    preferences.enabled = false;
    tray::set_widget_preferences(app, preferences).await
}

pub(crate) fn anchored_resize_position(
    position: PhysicalPosition<i32>,
    old_size: PhysicalSize<u32>,
    new_size: PhysicalSize<u32>,
    monitor_position: PhysicalPosition<i32>,
    monitor_size: PhysicalSize<u32>,
    scale: f64,
) -> PhysicalPosition<i32> {
    let threshold = (SNAP_DISTANCE_LOGICAL * scale).round() as i32;
    let left = monitor_position.x;
    let top = monitor_position.y;
    let right = monitor_position.x + monitor_size.width as i32;
    let bottom = monitor_position.y + monitor_size.height as i32;
    let old_right = position.x + old_size.width as i32;
    let old_bottom = position.y + old_size.height as i32;
    let max_x = (right - new_size.width as i32).max(left);
    let max_y = (bottom - new_size.height as i32).max(top);

    let x = if (old_right - right).abs() <= threshold {
        max_x
    } else if (position.x - left).abs() <= threshold {
        left
    } else {
        position.x.clamp(left, max_x)
    };
    let y = if (old_bottom - bottom).abs() <= threshold {
        max_y
    } else if (position.y - top).abs() <= threshold {
        top
    } else {
        position.y.clamp(top, max_y)
    };
    PhysicalPosition::new(x, y)
}

pub(crate) fn smooth_snap_target(
    position: PhysicalPosition<i32>,
    size: PhysicalSize<u32>,
    monitor_position: PhysicalPosition<i32>,
    monitor_size: PhysicalSize<u32>,
    target: SnapTarget,
    sticky_edge: Option<DockEdge>,
    suppressed_edge: Option<DockEdge>,
    release_threshold: i32,
    restick_threshold: i32,
    lock_snap_axis: bool,
    allow_axis_transfer: bool,
) -> (SnapTarget, Option<DockEdge>, Option<DockEdge>) {
    let mut next_sticky_edge = sticky_edge;
    let mut next_suppressed_edge = suppressed_edge;
    let effective_target = if let Some(suppressed) = suppressed_edge {
        let distance = distance_to_edge(suppressed, position, size, monitor_position, monitor_size);
        if distance <= restick_threshold {
            next_suppressed_edge = None;
            target
        } else if target.edge.is_some_and(|edge| {
            edge == suppressed
                || (lock_snap_axis
                    && !allow_axis_transfer
                    && edge.is_horizontal() != suppressed.is_horizontal())
        }) {
            SnapTarget {
                position: clamped_position(position, size, monitor_position, monitor_size),
                edge: None,
            }
        } else {
            if lock_snap_axis && target.edge.is_some() {
                next_suppressed_edge = None;
            }
            target
        }
    } else if let Some(stuck) = sticky_edge {
        if lock_snap_axis
            && allow_axis_transfer
            && target
                .edge
                .is_some_and(|edge| edge.is_horizontal() != stuck.is_horizontal())
        {
            next_sticky_edge = target.edge;
            target
        } else {
            let distance_to_stuck =
                distance_to_edge(stuck, position, size, monitor_position, monitor_size);
            if distance_to_stuck > release_threshold {
                next_sticky_edge = None;
                next_suppressed_edge = Some(stuck);
                SnapTarget {
                    position: clamped_position(position, size, monitor_position, monitor_size),
                    edge: None,
                }
            } else {
                SnapTarget {
                    position: position_on_edge(
                        stuck,
                        position,
                        size,
                        monitor_position,
                        monitor_size,
                    ),
                    edge: Some(stuck),
                }
            }
        }
    } else {
        target
    };

    if let Some(edge) = effective_target.edge {
        next_sticky_edge = Some(edge);
    }
    (effective_target, next_sticky_edge, next_suppressed_edge)
}

pub(crate) fn snap_position(
    position: PhysicalPosition<i32>,
    size: PhysicalSize<u32>,
    monitor_position: PhysicalPosition<i32>,
    monitor_size: PhysicalSize<u32>,
    scale: f64,
    preferred_horizontal: Option<bool>,
) -> SnapTarget {
    let threshold = (SNAP_DISTANCE_LOGICAL * scale).round() as i32;
    let left = monitor_position.x;
    let right = monitor_position.x + monitor_size.width as i32 - size.width as i32;
    let top = monitor_position.y;
    let bottom = monitor_position.y + monitor_size.height as i32 - size.height as i32;
    let edge = closest_edge(
        position,
        left,
        right,
        top,
        bottom,
        threshold,
        preferred_horizontal,
    );
    let position = edge.map_or_else(
        || {
            PhysicalPosition::new(
                position.x.clamp(left, right.max(left)),
                position.y.clamp(top, bottom.max(top)),
            )
        },
        |edge| position_on_edge(edge, position, size, monitor_position, monitor_size),
    );
    SnapTarget { position, edge }
}

pub(crate) fn clamped_position(
    position: PhysicalPosition<i32>,
    size: PhysicalSize<u32>,
    monitor_position: PhysicalPosition<i32>,
    monitor_size: PhysicalSize<u32>,
) -> PhysicalPosition<i32> {
    let left = monitor_position.x;
    let right = (monitor_position.x + monitor_size.width as i32 - size.width as i32).max(left);
    let top = monitor_position.y;
    let bottom = (monitor_position.y + monitor_size.height as i32 - size.height as i32).max(top);
    PhysicalPosition::new(position.x.clamp(left, right), position.y.clamp(top, bottom))
}

pub(crate) fn distance_to_edge(
    edge: DockEdge,
    position: PhysicalPosition<i32>,
    size: PhysicalSize<u32>,
    monitor_position: PhysicalPosition<i32>,
    monitor_size: PhysicalSize<u32>,
) -> i32 {
    let left = monitor_position.x;
    let right = (monitor_position.x + monitor_size.width as i32 - size.width as i32).max(left);
    let top = monitor_position.y;
    let bottom = (monitor_position.y + monitor_size.height as i32 - size.height as i32).max(top);
    match edge {
        DockEdge::Left => (position.x - left).abs(),
        DockEdge::Right => (position.x - right).abs(),
        DockEdge::Top => (position.y - top).abs(),
        DockEdge::Bottom => (position.y - bottom).abs(),
    }
}

pub(crate) fn perpendicular_corner_edge(
    edge: DockEdge,
    position: PhysicalPosition<i32>,
    size: PhysicalSize<u32>,
    monitor_position: PhysicalPosition<i32>,
    monitor_size: PhysicalSize<u32>,
    threshold: i32,
) -> Option<DockEdge> {
    let left = monitor_position.x;
    let right = (monitor_position.x + monitor_size.width as i32 - size.width as i32).max(left);
    let top = monitor_position.y;
    let bottom = (monitor_position.y + monitor_size.height as i32 - size.height as i32).max(top);
    if edge.is_horizontal() {
        match (
            position.x <= left + threshold,
            position.x >= right - threshold,
        ) {
            (true, true) if (position.x - left).abs() <= (position.x - right).abs() => {
                Some(DockEdge::Left)
            }
            (true, true) => Some(DockEdge::Right),
            (true, false) => Some(DockEdge::Left),
            (false, true) => Some(DockEdge::Right),
            (false, false) => None,
        }
    } else {
        match (
            position.y <= top + threshold,
            position.y >= bottom - threshold,
        ) {
            (true, true) if (position.y - top).abs() <= (position.y - bottom).abs() => {
                Some(DockEdge::Top)
            }
            (true, true) => Some(DockEdge::Bottom),
            (true, false) => Some(DockEdge::Top),
            (false, true) => Some(DockEdge::Bottom),
            (false, false) => None,
        }
    }
}

pub(crate) fn strip_edge_transfer(
    active_edge: Option<DockEdge>,
    transferred_from: Option<DockEdge>,
    position: PhysicalPosition<i32>,
    size: PhysicalSize<u32>,
    monitor_position: PhysicalPosition<i32>,
    monitor_size: PhysicalSize<u32>,
    threshold: i32,
) -> (Option<DockEdge>, Option<DockEdge>) {
    let transferred_from = transferred_from.filter(|edge| {
        distance_to_edge(*edge, position, size, monitor_position, monitor_size) <= threshold
    });
    let transfer_edge = active_edge
        .and_then(|edge| {
            perpendicular_corner_edge(
                edge,
                position,
                size,
                monitor_position,
                monitor_size,
                threshold,
            )
        })
        .filter(|candidate| Some(*candidate) != transferred_from);
    (transfer_edge, transferred_from)
}

pub(crate) fn closest_edge(
    position: PhysicalPosition<i32>,
    left: i32,
    right: i32,
    top: i32,
    bottom: i32,
    threshold: i32,
    preferred_horizontal: Option<bool>,
) -> Option<DockEdge> {
    let horizontal = [
        ((position.y - top).abs(), DockEdge::Top),
        ((position.y - bottom).abs(), DockEdge::Bottom),
    ]
    .into_iter()
    .min_by_key(|(distance, _)| *distance)?;
    let vertical = [
        ((position.x - left).abs(), DockEdge::Left),
        ((position.x - right).abs(), DockEdge::Right),
    ]
    .into_iter()
    .min_by_key(|(distance, _)| *distance)?;

    match (horizontal.0 <= threshold, vertical.0 <= threshold) {
        (true, true) if preferred_horizontal == Some(true) => Some(horizontal.1),
        (true, true) if preferred_horizontal == Some(false) => Some(vertical.1),
        (true, true) if horizontal.0 <= vertical.0 => Some(horizontal.1),
        (true, false) => Some(horizontal.1),
        (_, true) => Some(vertical.1),
        _ => None,
    }
}

pub(crate) fn position_on_edge(
    edge: DockEdge,
    position: PhysicalPosition<i32>,
    size: PhysicalSize<u32>,
    monitor_position: PhysicalPosition<i32>,
    monitor_size: PhysicalSize<u32>,
) -> PhysicalPosition<i32> {
    let left = monitor_position.x;
    let right = (monitor_position.x + monitor_size.width as i32 - size.width as i32).max(left);
    let top = monitor_position.y;
    let bottom = (monitor_position.y + monitor_size.height as i32 - size.height as i32).max(top);
    match edge {
        DockEdge::Left => PhysicalPosition::new(left, position.y.clamp(top, bottom)),
        DockEdge::Right => PhysicalPosition::new(right, position.y.clamp(top, bottom)),
        DockEdge::Top => PhysicalPosition::new(position.x.clamp(left, right), top),
        DockEdge::Bottom => PhysicalPosition::new(position.x.clamp(left, right), bottom),
    }
}

pub(crate) fn dock_edge(
    position: PhysicalPosition<i32>,
    size: PhysicalSize<u32>,
    monitor_position: PhysicalPosition<i32>,
    monitor_size: PhysicalSize<u32>,
    scale: f64,
) -> Option<DockEdge> {
    let threshold = (SNAP_DISTANCE_LOGICAL * scale).round() as i32;
    let left = monitor_position.x;
    let right = monitor_position.x + monitor_size.width as i32 - size.width as i32;
    let top = monitor_position.y;
    let bottom = monitor_position.y + monitor_size.height as i32 - size.height as i32;
    closest_edge(position, left, right, top, bottom, threshold, None)
}

pub(crate) fn persisted_strip_edge(
    position: PhysicalPosition<i32>,
    monitor_position: PhysicalPosition<i32>,
    monitor_size: PhysicalSize<u32>,
    scale: f64,
) -> Option<DockEdge> {
    let strip_long = compute_strip_long_side(cached_agent_count());
    let horizontal_size = PhysicalSize::new(
        (strip_long * scale).round() as u32,
        (STRIP_SHORT_SIDE * scale).round() as u32,
    );
    let vertical_size = PhysicalSize::new(
        (STRIP_SHORT_SIDE * scale).round() as u32,
        (strip_long * scale).round() as u32,
    );
    dock_edge(
        position,
        horizontal_size,
        monitor_position,
        monitor_size,
        scale,
    )
    .or_else(|| {
        dock_edge(
            position,
            vertical_size,
            monitor_position,
            monitor_size,
            scale,
        )
    })
}
