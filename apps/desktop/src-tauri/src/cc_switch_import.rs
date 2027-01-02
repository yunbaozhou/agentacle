//! Import providers from a local CC Switch installation.
//!
//! People arriving from CC Switch already have their endpoints and keys set
//! up there. This reads them (read-only) and creates the matching provider
//! instance, models and a runtime here, so nothing has to be typed again.
//! Keys go straight from CC Switch's database into the secret store; they
//! are never sent to the UI.

use agentacle_core::{
    NewModel, NewProviderInstance, NewRuntime, ProtocolType, ProviderStore, RuntimeStore,
};
use agentacle_store::cc_switch::{self, CcSwitchProvider};
use serde::Serialize;
use std::path::PathBuf;

const IMPORT_REMARK: &str = "Imported from CC Switch";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CcSwitchCandidate {
    /// Opaque handle to pass back to `cc_switch_import`.
    pub key: String,
    pub agent_id: String,
    pub name: String,
    pub base_url: String,
    pub models: Vec<String>,
    /// Selected in CC Switch for its app.
    pub is_current: bool,
    /// A provider with the same agent, name and endpoint already exists here.
    pub already_imported: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CcSwitchScan {
    /// Whether CC Switch's providers were found at all.
    pub installed: bool,
    /// The file they were read from.
    pub source: Option<String>,
    /// Every place that was looked in, so "not found" can say where.
    pub searched: Vec<String>,
    pub candidates: Vec<CcSwitchCandidate>,
    /// Providers CC Switch has that cannot be imported (other apps, official
    /// logins without an endpoint or key).
    pub skipped: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CcSwitchImportResult {
    pub imported: usize,
    pub already_present: usize,
}

fn candidate_key(provider: &CcSwitchProvider) -> String {
    format!("{}:{}", provider.agent_id, provider.id)
}

fn same_endpoint(a: &str, b: &str) -> bool {
    a.trim()
        .trim_end_matches('/')
        .eq_ignore_ascii_case(b.trim().trim_end_matches('/'))
}

/// Where CC Switch may keep its providers on this computer.
fn search_paths() -> Vec<PathBuf> {
    let mut homes: Vec<PathBuf> = dirs::home_dir().into_iter().collect();
    // CC Switch has used `$HOME` when it differs from the real home
    // directory (a Git Bash environment on Windows).
    if let Some(env_home) = std::env::var_os("HOME").map(PathBuf::from) {
        if env_home.is_absolute() && !homes.contains(&env_home) {
            homes.push(env_home);
        }
    }
    cc_switch::candidate_paths(&homes)
}

fn read_cc_switch() -> Result<Option<(PathBuf, cc_switch::CcSwitchProviders)>, String> {
    cc_switch::read_first(&search_paths())
}

#[tauri::command]
pub async fn cc_switch_scan() -> Result<CcSwitchScan, String> {
    let searched = search_paths()
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    let Some((source, providers)) = read_cc_switch()? else {
        return Ok(CcSwitchScan {
            searched,
            ..Default::default()
        });
    };
    let store = crate::v2::open_store().map_err(|err| err.to_string())?;
    let existing = store
        .list_all_instances()
        .await
        .map_err(|err| err.to_string())?;
    let candidates = providers
        .importable
        .iter()
        .map(|provider| CcSwitchCandidate {
            key: candidate_key(provider),
            agent_id: provider.agent_id.to_string(),
            name: provider.name.clone(),
            base_url: provider.base_url.clone(),
            models: provider.models.clone(),
            is_current: provider.is_current,
            already_imported: existing.iter().any(|instance| {
                instance.agent_id == provider.agent_id
                    && instance.name == provider.name
                    && same_endpoint(&instance.base_url, &provider.base_url)
            }),
        })
        .collect();
    Ok(CcSwitchScan {
        installed: true,
        source: Some(source.to_string_lossy().into_owned()),
        searched,
        candidates,
        skipped: providers.skipped,
    })
}

#[tauri::command]
pub async fn cc_switch_import(keys: Vec<String>) -> Result<CcSwitchImportResult, String> {
    let (_, providers) = read_cc_switch()?.ok_or("CC Switch is not installed on this computer")?;
    let store = crate::v2::open_store().map_err(|err| err.to_string())?;
    let mut result = CcSwitchImportResult::default();

    for provider in providers
        .importable
        .iter()
        .filter(|provider| keys.contains(&candidate_key(provider)))
    {
        let existing = store
            .list_all_instances()
            .await
            .map_err(|err| err.to_string())?;
        if existing.iter().any(|instance| {
            instance.agent_id == provider.agent_id
                && instance.name == provider.name
                && same_endpoint(&instance.base_url, &provider.base_url)
        }) {
            result.already_present += 1;
            continue;
        }

        let instance = store
            .create_instance(NewProviderInstance {
                agent_id: provider.agent_id.to_string(),
                agent_ids: None,
                template_id: None,
                name: provider.name.clone(),
                remark: Some(IMPORT_REMARK.to_string()),
                base_url: provider.base_url.clone(),
                protocol_type: if provider.anthropic_protocol {
                    ProtocolType::Anthropic
                } else {
                    ProtocolType::OpenaiCompatible
                },
                auth_type: "api-key".to_string(),
                auth_header: provider.auth_header.to_string(),
                api_key: Some(provider.api_key.clone()),
                extra_headers: None,
                responses_api: None,
            })
            .await
            .map_err(|err| err.to_string())?;

        let mut primary_model = None;
        for model_name in &provider.models {
            let model = store
                .add_model(NewModel {
                    provider_instance_id: instance.id.clone(),
                    display_name: model_name.clone(),
                    model_name: model_name.clone(),
                    capability_tags: Vec::new(),
                    context_window: None,
                    support_stream: true,
                    support_tool: true,
                    support_vision: false,
                })
                .await
                .map_err(|err| err.to_string())?;
            primary_model.get_or_insert(model.id);
        }

        // A provider without a runtime cannot be launched. Create one when
        // the model is known; it only becomes the default if the agent has
        // no runtime yet, so an import never changes what already launches.
        if primary_model.is_some() {
            let runtimes = store
                .list_runtimes(provider.agent_id)
                .await
                .map_err(|err| err.to_string())?;
            let name = if runtimes.iter().any(|runtime| runtime.name == provider.name) {
                format!("{} (CC Switch)", provider.name)
            } else {
                provider.name.clone()
            };
            store
                .create_runtime(NewRuntime {
                    agent_id: provider.agent_id.to_string(),
                    name,
                    provider_instance_id: instance.id.clone(),
                    model_id: primary_model,
                    role_models: Default::default(),
                    is_default: runtimes.is_empty(),
                })
                .await
                .map_err(|err| err.to_string())?;
        }

        crate::record_activity(
            "provider.created",
            "provider",
            Some(&instance.id),
            Some(&instance.name),
            Some(IMPORT_REMARK),
        );
        result.imported += 1;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoints_match_regardless_of_trailing_slash_and_case() {
        assert!(same_endpoint(
            "https://API.example/v1/",
            "https://api.example/v1"
        ));
        assert!(!same_endpoint(
            "https://api.example/v1",
            "https://api.example/v2"
        ));
    }

    #[test]
    fn the_scan_result_never_carries_a_key() {
        let candidate = CcSwitchCandidate {
            key: "claude:p1".into(),
            agent_id: "claude".into(),
            name: "DeepSeek".into(),
            base_url: "https://api.deepseek.com/anthropic".into(),
            models: vec!["deepseek-chat".into()],
            is_current: true,
            already_imported: false,
        };
        let json = serde_json::to_value(&candidate).unwrap();
        let fields: Vec<_> = json.as_object().unwrap().keys().cloned().collect();
        assert!(fields
            .iter()
            .all(|field| !field.to_lowercase().contains("apikey")));
        assert_eq!(json["alreadyImported"], false);
    }
}
