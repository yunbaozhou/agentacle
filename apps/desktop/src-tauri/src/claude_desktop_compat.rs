use crate::{gateway_integration, v2::cached_open_store};
use agentacle_agent_adapters::JsonAgentAdapter;
use agentacle_core::{ProviderStore, RuntimeStore};
use serde::Serialize;
use serde_json::{json, Value};
use std::sync::Mutex;

static APPLY: Mutex<()> = Mutex::new(());

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    address: Option<String>,
    models: Vec<String>,
    applied: bool,
    restart_required: bool,
    managed_policy: bool,
    supported: bool,
}

fn entries(roles: &agentacle_core::RoleModelMap, legacy: Option<&str>) -> Vec<String> {
    let configured = |role: &str| {
        roles
            .get(role)
            .map(String::as_str)
            .filter(|s| !s.trim().is_empty())
            .or_else(|| (role == "sonnet").then_some(legacy).flatten())
            .is_some()
    };
    // Claude Desktop validates third-party model names as Anthropic gateway routes.
    // These aliases select the configured Runtime role inside Agentacle Gateway.
    [
        ("sonnet", "anthropic/claude-sonnet-5-6"),
        ("opus", "anthropic/claude-opus-5-6"),
        ("haiku", "anthropic/claude-haiku-5-5"),
        ("fable", "anthropic/claude-fable-5-2"),
    ]
    .into_iter()
    .filter(|(role, _)| configured(role))
    .map(|(_, model)| model.to_owned())
    .collect()
}
async fn runtime_models() -> Result<Vec<String>, String> {
    let store = cached_open_store().map_err(|_| "store")?;
    let plans = store.list_runtimes("claude").await.map_err(|_| "store")?;
    let Some(plan) = plans.iter().find(|r| r.enabled && r.is_default) else {
        return Ok(vec![]);
    };
    let provider = store
        .get_instance(&plan.provider_instance_id)
        .await
        .map_err(|_| "provider")?;
    if !provider.enabled || !provider.serves_agent("claude") {
        return Ok(vec![]);
    }
    let models = store
        .list_models(&provider.id)
        .await
        .map_err(|_| "models")?;
    let legacy = if plan
        .role_models
        .iter()
        .all(|(k, v)| agentacle_gateway::is_route(k) || v.trim().is_empty())
    {
        models
            .iter()
            .find(|m| m.enabled && Some(&m.id) == plan.model_id.as_ref())
            .map(|m| m.model_name.as_str())
    } else {
        None
    };
    let mut roles = plan.role_models.clone();
    roles.retain(|_, v| !models.iter().any(|m| !m.enabled && m.model_name == *v));
    Ok(entries(&roles, legacy))
}
#[cfg(windows)]
fn managed_policy() -> Result<bool, String> {
    use std::os::windows::process::CommandExt;
    // A missing key is fine. Access errors must not be treated as absence.
    let exe = std::path::PathBuf::from(std::env::var_os("SystemRoot").ok_or("policy")?)
        .join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let status = std::process::Command::new(exe)
        .args(["-NoProfile", "-NonInteractive", "-Command", r"
            $ErrorActionPreference = 'Stop'
            foreach ($root in @([Microsoft.Win32.Registry]::LocalMachine, [Microsoft.Win32.Registry]::CurrentUser)) {
                $key = $root.OpenSubKey('SOFTWARE\Policies\Claude')
                if ($key -and $key.ValueCount -gt 0) { exit 2 }
            }
            exit 0"])
        .creation_flags(0x08000000).output().map_err(|_| "policy")?.status;
    match status.code() {
        Some(0) => Ok(false),
        Some(2) => Ok(true),
        _ => Err("policy".into()),
    }
}

#[cfg(not(windows))]
fn managed_policy() -> Result<bool, String> {
    Ok(false)
}

fn profile(port: u16, token: &str, models: &[String]) -> Result<Value, String> {
    if port == 0 || token.is_empty() || models.is_empty() {
        return Err("notReady".into());
    }
    // Keep Desktop's role aliases separate from the provider's actual model IDs.
    // Claude encrypts the local token itself at launch when secure storage is available.
    let entries = models
        .iter()
        .map(|id| {
            let behaves_as = id.strip_prefix("anthropic/").unwrap_or(id);
            json!({"name":id,"behavesAs":behaves_as})
        })
        .collect::<Vec<_>>();
    Ok(json!({
        "inferenceProvider":"gateway","inferenceCredentialKind":"static",
        "inferenceGatewayBaseUrl":format!("http://127.0.0.1:{port}"),
        "inferenceGatewayApiKey":token,"inferenceGatewayAuthScheme":"bearer",
        "inferenceModels":entries,"modelDiscoveryEnabled":false
    }))
}

#[tauri::command]
pub async fn claude_desktop_profile(
    window: tauri::Window,
    action: String,
) -> Result<Status, String> {
    if window.label() != "main" || !matches!(action.as_str(), "status" | "apply" | "restore") {
        return Err("invalid".into());
    }
    let apply = action == "apply";
    let models = if apply {
        runtime_models().await?
    } else {
        runtime_models().await.unwrap_or_default()
    };
    let gw = gateway_integration::gateway_status();
    let address = gw.running.then(|| format!("http://{}", gw.address));
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = APPLY.try_lock().map_err(|_| "busy")?;
        let policy = managed_policy()?;
        let supported = cfg!(windows);
        if action != "status" && (!supported || policy) {
            return Err("managed".into());
        }
        let token = (supported && !policy).then(gateway_integration::gateway_key);
        let config = if apply {
            if !gw.running {
                return Err("notReady".into());
            }
            Some(profile(
                gw.port,
                token.as_deref().ok_or("notReady")?,
                &models,
            )?)
        } else {
            None
        };
        let applied = if supported && !policy {
            let dir = dirs::data_local_dir()
                .ok_or("directory")?
                .join("Claude-3p")
                .join("configLibrary");
            JsonAgentAdapter::claude_desktop()
                .map_err(|_| "backup")?
                .claude_desktop_profile(
                    &dir,
                    &crate::data_dir()?,
                    &action,
                    &uuid::Uuid::new_v4().to_string(),
                    config.as_ref(),
                )
                .map_err(|err| match err {
                    agentacle_core::AgentacleError::Validation(_) => "conflict",
                    agentacle_core::AgentacleError::Storage(_) => "recovery",
                    _ => "profile",
                })?
        } else {
            false
        };
        Ok(Status {
            address,
            models,
            applied,
            restart_required: action != "status",
            managed_policy: policy,
            supported,
        })
    })
    .await
    .map_err(|_| "profile")?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_aliases_select_configured_gateway_roles_with_primary_first() {
        let roles = [
            ("haiku".into(), "deepseek-v4-flash".into()),
            ("sonnet".into(), "deepseek-v4-pro".into()),
            ("opus".into(), "deepseek-v4-pro".into()),
            ("@fallback".into(), "other".into()),
            ("fable".into(), "provider-model".into()),
        ]
        .into();
        assert_eq!(
            entries(&roles, None),
            [
                "anthropic/claude-sonnet-5-6",
                "anthropic/claude-opus-5-6",
                "anthropic/claude-haiku-5-5",
                "anthropic/claude-fable-5-2"
            ]
        );
        assert_eq!(
            entries(&Default::default(), Some("legacy")),
            ["anthropic/claude-sonnet-5-6"]
        );
        for (alias, role) in entries(&roles, None)
            .iter()
            .zip(["sonnet", "opus", "haiku", "fable"])
        {
            assert_eq!(
                agentacle_gateway::resolve_role(Some(alias), &roles, "sonnet"),
                role
            );
        }
        assert!(profile(8788, "test", &[]).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn desktop_profile_uses_explicit_routes_and_a_loopback_credential() {
        let roles = [
            ("sonnet".into(), "gpt-6.3-astra".into()),
            ("opus".into(), " ".into()),
        ]
        .into();
        let value = profile(49311, "test-only-credential", &entries(&roles, None)).unwrap();
        assert_eq!(value["inferenceGatewayBaseUrl"], "http://127.0.0.1:49311");
        assert_eq!(value["modelDiscoveryEnabled"], false);
        assert_eq!(
            value["inferenceModels"],
            json!([{
                "name": "anthropic/claude-sonnet-5-6", "behavesAs": "claude-sonnet-5-6"
            }])
        );
        assert_eq!(value["inferenceGatewayApiKey"], "test-only-credential");
    }
}
