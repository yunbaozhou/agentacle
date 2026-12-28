//! One passive surface follows the foreground composer. Each client owns
//! its control discovery and returns only the border and activity flag.

mod probe;
#[cfg(test)]
mod tests;
mod windows;

use crate::tray::WidgetPreferences;
use probe::Probe;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use tauri::{
    webview::PageLoadEvent, window::Color, AppHandle, Manager, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};
use tokio::{
    sync::watch,
    time::{sleep, Duration, Instant},
};
use windows::Rect;

const LABEL: &str = "target_overlay";

struct Target {
    exe: &'static str,
    class: &'static str,
    source: &'static str,
}

const WORKBUDDY: Target = Target {
    exe: "WorkBuddy-app.exe",
    class: "WorkBuddy",
    source: include_str!("workbuddy.cs"),
};

struct Targets(watch::Sender<Vec<&'static Target>>);

pub fn start(app: &AppHandle) {
    let (tx, mut rx) = watch::channel(Vec::new());
    app.manage(Targets(tx));
    sync(app, &crate::tray::load_preferences().monitor_widget);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            let targets = rx.borrow_and_update().clone();
            tokio::select! {
                _ = rx.changed() => {},
                _ = follow(&app, &targets), if !targets.is_empty() => {},
            }
            // Cancel in-flight reads before destroying the window. A late
            // snapshot must never bring the pet back after opt-out.
            if let Some(window) = app.get_webview_window(LABEL) {
                let _ = window.destroy();
            }
        }
    });
}

pub fn sync(app: &AppHandle, prefs: &WidgetPreferences) {
    let mut targets = Vec::new();
    if prefs.workbuddy_overlay {
        targets.push(&WORKBUDDY);
    }
    app.state::<Targets>().0.send_replace(targets);
}

pub fn stop(app: &AppHandle) {
    app.state::<Targets>().0.send_replace(Vec::new());
}

#[derive(Clone, Copy, Debug)]
struct Composer {
    left: i32,
    top: i32,
    width: i32,
    running: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Frame {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    running: bool,
}

impl Frame {
    fn matches(self, rect: Rect) -> bool {
        self.x == rect.left && self.y == rect.top
            && self.width == rect.right - rect.left
            && self.height == rect.bottom - rect.top
    }
}

impl Composer {
    fn frame(self, original: Rect, current: Rect, dpi: u32) -> Option<Frame> {
        let pixels = |n: i32| (n as f64 * dpi as f64 / 96.0).round() as i32;
        // Only translation is safe between probes. A resize can reflow the editor.
        if original.right - original.left != current.right - current.left
            || original.bottom - original.top != current.bottom - current.top
            || self.width < pixels(127)
            || self.left < original.left
            || self.left.checked_add(self.width)? > original.right
            || self.top.checked_sub(pixels(57))? < original.top
            || self.top >= original.bottom
        {
            return None;
        }
        Some(Frame {
            x: self.left + (current.left - original.left),
            y: self.top + (current.top - original.top) - pixels(57),
            width: self.width,
            height: pixels(60),
            running: self.running,
        })
    }
}

struct Surface {
    window: WebviewWindow,
    hwnd: isize,
    ready: Arc<AtomicBool>,
    shown: Option<Frame>,
}

impl Surface {
    fn create(app: &AppHandle) -> tauri::Result<Self> {
        let ready = Arc::new(AtomicBool::new(false));
        let loaded = ready.clone();
        let window = WebviewWindowBuilder::new(
            app,
            LABEL,
            WebviewUrl::App("widget.html?window=target-overlay".into()),
        )
        .title("Agentacle")
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .background_color(Color(0, 0, 0, 0))
        .skip_taskbar(true)
        .focused(false)
        .focusable(false)
        .resizable(false)
        .visible(false)
        .on_page_load(move |_, page| {
            loaded.store(
                matches!(page.event(), PageLoadEvent::Finished),
                Ordering::Release,
            );
        })
        .build()?;
        window.set_ignore_cursor_events(true)?;
        let hwnd = window.hwnd()?.0 as isize;
        Ok(Self {
            window,
            hwnd,
            ready,
            shown: None,
        })
    }

    fn update(&mut self, frame: Option<Frame>) -> tauri::Result<()> {
        let frame = frame.filter(|_| self.ready.load(Ordering::Acquire));
        // WM_DPICHANGED may resize the surface after SetWindowPos returns.
        // Recheck the native result even if the composer itself hasn't moved.
        if frame == self.shown && frame.is_none_or(|f| {
            windows::bounds(self.hwnd).is_some_and(|(rect, _)| f.matches(rect))
        }) {
            return Ok(());
        }
        if let Some(f) = frame {
            if self.shown.map(|old| old.running) != Some(f.running) {
                self.window.eval(if f.running {
                    "location.replace('#running')"
                } else {
                    "location.replace('#idle')"
                })?;
            }
        }
        if windows::position(self.hwnd, frame) {
            self.shown = frame;
        }
        Ok(())
    }
}

async fn follow(app: &AppHandle, targets: &[&Target]) {
    let mut surface = None;
    let mut worker = None;
    let mut last_active = Instant::now();
    loop {
        let target = windows::foreground().and_then(|hwnd| {
            targets
                .iter()
                .find(|t| windows::matches(hwnd, t.exe))
                .map(|t| (hwnd, *t))
        });
        if let Some((hwnd, target)) = target {
            if !matches!(&worker, Some((exe, _)) if *exe == target.exe) {
                worker = Probe::spawn(target).ok().map(|p| (target.exe, p));
            }
            if let Some((_, probe)) = &mut worker {
                if track(app, hwnd, probe, &mut surface).await.is_err() {
                    worker = None;
                    tracing::warn!("Composer overlay unavailable");
                }
            }
            last_active = Instant::now();
        } else if last_active.elapsed() > Duration::from_secs(30) {
            worker = None;
        }
        if let Some(s) = &mut surface {
            let _ = s.update(None);
        }
        sleep(Duration::from_millis(
            if target.is_some() && worker.is_none() {
                5000
            } else {
                200
            },
        ))
        .await;
    }
}

async fn track(
    app: &AppHandle,
    hwnd: isize,
    probe: &mut Probe,
    surface: &mut Option<Surface>,
) -> Result<(), ()> {
    let mut sample: Option<(Composer, Rect, u32)> = None;
    loop {
        let Some((before, dpi)) = windows::bounds(hwnd) else {
            return Ok(());
        };
        let locate = probe.locate(hwnd);
        tokio::pin!(locate);
        let mut next = None;
        loop {
            if windows::foreground() != Some(hwnd) {
                if let Some(s) = surface {
                    s.update(None).map_err(|_| ())?;
                }
                // Drain the pending reply before reusing this worker.
                if next.is_none() {
                    locate.await.map_err(|_| ())?;
                }
                return Ok(());
            }
            let bounds = windows::bounds(hwnd);
            let frame = sample.and_then(|(c, rect, scale)| {
                let (now, current_dpi) = bounds?;
                if scale != current_dpi {
                    return None;
                }
                c.frame(rect, now, scale)
            });
            if frame.is_some() && surface.is_none() {
                *surface = Some(Surface::create(app).map_err(|_| ())?);
                // WebView creation can outlive a foreground change.
                continue;
            }
            if let Some(s) = surface {
                s.update(frame).map_err(|_| ())?;
            }
            if next.is_some_and(|deadline| Instant::now() >= deadline) {
                break;
            }
            tokio::select! {
                result = &mut locate, if next.is_none() => {
                    sample = result.map_err(|_| ())?
                        .filter(|_| windows::bounds(hwnd) == Some((before, dpi)))
                        .map(|c| (c, before, dpi));
                    next = Some(Instant::now() + Duration::from_millis(350));
                }
                _ = sleep(Duration::from_millis(40)) => {}
            }
        }
    }
}
