//! Tauri commands for the "Claude takeover" feature: report whether the bare
//! `claude` command routes through Agentacle, and enable/disable that routing.
//!
//! All the real work (shims + PATH) lives in the shared `agentacle-takeover`
//! crate so the CLI's `agt install-alias` and these commands stay in lockstep.

use agentacle_takeover::TakeoverStatus;

/// Fire-and-forget activity log for takeover commands.
fn record_activity(action: &str, detail: Option<&str>) {
    if let Ok(store) = crate::v2::open_store() {
        let _ = store.record_activity_log(&agentacle_core::NewActivityLog {
            action: action.to_string(),
            target_type: "takeover".to_string(),
            target_id: None,
            target_name: None,
            detail: detail.map(str::to_string),
        });
    }
}

/// Read whether `claude` is currently taken over (shims + PATH in place).
#[tauri::command]
pub fn takeover_status() -> Result<TakeoverStatus, String> {
    agentacle_takeover::status().map_err(|e| e.to_string())
}

/// Enable takeover: install shims and add the bin dir to the user's PATH.
/// Idempotent. The PATH edit only affects newly-opened terminals.
#[tauri::command]
pub fn ensure_claude_takeover() -> Result<TakeoverStatus, String> {
    let status = agentacle_takeover::ensure().map_err(|e| e.to_string())?;
    record_activity("takeover.enabled", None);
    Ok(status)
}

/// Disable takeover: remove shims and take the bin dir off PATH. Idempotent.
#[tauri::command]
pub fn remove_claude_takeover() -> Result<TakeoverStatus, String> {
    let status = agentacle_takeover::remove().map_err(|e| e.to_string())?;
    record_activity("takeover.disabled", None);
    Ok(status)
}
