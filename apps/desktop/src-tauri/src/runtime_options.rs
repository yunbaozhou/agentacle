//! Options shared with `agt` (terminal bridge, prompt text in logs,
//! guardrails). The desktop app writes them; every session reads them.

use agentacle_core::options::RuntimeOptions;
use tauri::{AppHandle, Emitter};

#[tauri::command]
pub fn runtime_options() -> RuntimeOptions {
    crate::tray::load_preferences().options
}

#[tauri::command]
pub fn set_runtime_options(
    app: AppHandle,
    options: RuntimeOptions,
) -> Result<RuntimeOptions, String> {
    let saved = crate::tray::save_runtime_options(options)?;
    let _ = app.emit("runtime-options-changed", ());
    Ok(saved)
}
