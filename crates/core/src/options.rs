//! Runtime options shared by the desktop app and `agt`.
//!
//! They live in the desktop app's `preferences.json` (camelCase keys). `agt`
//! reads the same file at launch, so a switch flipped in the app applies to
//! the next session started from any terminal.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeOptions {
    /// Launch agents inside the terminal bridge so the session center can
    /// read and type into them. Off by default: it changes how every session
    /// is started.
    pub session_bridge: bool,
    /// Label request logs with words from the prompt (see the gateway's
    /// `record_prompt_text`). On by default.
    pub record_prompt_text: bool,
    pub guardrails: Guardrails,
}

impl Default for RuntimeOptions {
    fn default() -> Self {
        Self {
            session_bridge: false,
            record_prompt_text: true,
            guardrails: Guardrails::default(),
        }
    }
}

/// Limits enforced by the gateway before a request is sent upstream. Every
/// limit is off unless set.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[serde(rename_all = "camelCase")]
pub struct Guardrails {
    /// Tokens all agents together may use per local day.
    pub daily_token_budget: Option<u64>,
    /// Tokens any single project may use per local day.
    pub project_daily_token_budget: Option<u64>,
    /// Stop a turn that keeps repeating the same tool calls with the same
    /// results.
    pub loop_guard: bool,
    /// Identical repetitions before the loop guard trips.
    pub loop_threshold: Option<u32>,
}

impl Guardrails {
    pub const DEFAULT_LOOP_THRESHOLD: u32 = 10;

    pub fn is_active(&self) -> bool {
        self.loop_guard
            || self.daily_token_budget.is_some()
            || self.project_daily_token_budget.is_some()
    }

    /// Never below 3: two identical calls in a row are ordinary.
    pub fn effective_loop_threshold(&self) -> usize {
        self.loop_threshold
            .unwrap_or(Self::DEFAULT_LOOP_THRESHOLD)
            .max(3) as usize
    }
}

impl RuntimeOptions {
    /// Read the options out of a whole preferences document, ignoring every
    /// key that is not ours and falling back to defaults on any mismatch.
    pub fn from_preferences(preferences: &serde_json::Value) -> Self {
        serde_json::from_value(preferences.clone()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn defaults_change_nothing() {
        let options = RuntimeOptions::from_preferences(&json!({"closeToTray": true}));
        assert_eq!(options, RuntimeOptions::default());
        assert!(!options.session_bridge);
        assert!(options.record_prompt_text);
        assert!(!options.guardrails.is_active());
    }

    #[test]
    fn reads_the_keys_the_desktop_app_writes() {
        let options = RuntimeOptions::from_preferences(&json!({
            "agentLaunchModes": {"claude": "official"},
            "sessionBridge": true,
            "recordPromptText": false,
            "guardrails": {"dailyTokenBudget": 2_000_000, "loopGuard": true, "loopThreshold": 1}
        }));
        assert!(options.session_bridge);
        assert!(!options.record_prompt_text);
        assert_eq!(options.guardrails.daily_token_budget, Some(2_000_000));
        assert!(options.guardrails.is_active());
        assert_eq!(options.guardrails.effective_loop_threshold(), 3);
        assert_eq!(Guardrails::default().effective_loop_threshold(), 10);
    }

    #[test]
    fn a_malformed_document_falls_back_to_defaults() {
        let options = RuntimeOptions::from_preferences(&json!({"sessionBridge": "yes"}));
        assert_eq!(options, RuntimeOptions::default());
    }
}
