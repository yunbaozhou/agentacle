use super::*;
use agentacle_core::{Model, ProtocolType, ProviderInstance, ResponsesApiSupport};
use serde_yaml_ng::{Mapping, Value as Yaml};
use std::collections::HashSet;
use std::path::Path;

mod files;
#[cfg(test)]
mod tests;

pub(super) const ID: &str = "deepseek-harness";
const PATCH: &str = "cordis.patch.yml";
const CREDENTIALS: &str = ".credentials.yaml";

fn invalid() -> AgentacleError {
    // YAML diagnostics may include the offending line, including secret values.
    AgentacleError::Unsupported("unsupported Harness document or provider conflict".into())
}

fn parse(source: &str) -> Result<Yaml> {
    // Harness supports executable YAML tags. Never normalize them into ordinary scalars.
    if source
        .lines()
        .any(|line| !line.trim_start().starts_with('#') && line.contains("!!js"))
    {
        return Err(invalid());
    }
    serde_yaml_ng::from_str(source).map_err(|_| invalid())
}

fn section<'a>(map: &'a mut Mapping, name: &str) -> Result<&'a mut Mapping> {
    map.entry(Yaml::from(name))
        .or_insert_with(|| Yaml::Mapping(Mapping::new()))
        .as_mapping_mut()
        .ok_or_else(invalid)
}

fn providers(patch: &mut Yaml) -> Result<&mut Mapping> {
    let rows = patch.as_sequence_mut().ok_or_else(invalid)?;
    let mut target = None;
    for (index, row) in rows.iter().enumerate() {
        if !row.is_mapping() || !(row["id"].is_string() || row["insert"].is_sequence()) {
            return Err(invalid());
        }
        if row["id"] == "llm-pi-ai" {
            if target.is_some() || row["disabled"] == true || !row["config"].is_mapping() {
                return Err(invalid());
            }
            target = Some(index);
        }
    }
    let index = match target {
        Some(index) => index,
        None => {
            rows.push(parse("id: llm-pi-ai\nconfig: {}")?);
            rows.len() - 1
        }
    };
    section(
        rows[index]["config"].as_mapping_mut().ok_or_else(invalid)?,
        "providers",
    )
}

pub(super) fn read_summary(path: PathBuf) -> Result<AgentConfig> {
    if path.file_name().is_none_or(|name| name != PATCH) || path.is_symlink() {
        return Err(invalid());
    }
    let mut patch = parse(&files::read(&path)?.ok_or_else(invalid)?)?;
    let count = providers(&mut patch)?.len();
    Ok(AgentConfig {
        agent_id: ID.into(),
        config_path: path,
        raw: Value::Null,
        parsed: json!({ "providerCount": count }),
    })
}

fn credential_refs(doc: &mut Yaml) -> Result<&mut Mapping> {
    let root = doc.as_mapping_mut().ok_or_else(invalid)?;
    if root.is_empty() {
        root.insert("version".into(), 1.into());
    }
    if root.get("version").and_then(Yaml::as_u64) != Some(1)
        || root.get("records").is_some_and(|v| !v.is_mapping())
    {
        return Err(invalid());
    }
    let refs = section(root, "refs")?;
    for (name, value) in refs.iter() {
        let name = name.as_str().ok_or_else(invalid)?;
        if name.is_empty()
            || name.starts_with(|c: char| c.is_ascii_digit())
            || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            || value.as_str().is_none_or(str::is_empty)
        {
            return Err(invalid());
        }
    }
    Ok(refs)
}

fn profile(provider: &ProviderInstance, models: &[Model], reference: &str) -> Result<Yaml> {
    let (api, header) = match provider.protocol_type {
        ProtocolType::Anthropic => ("anthropic-messages", "x-api-key"),
        ProtocolType::OpenaiCompatible => {
            let responses = provider
                .responses_api
                .unwrap_or(ResponsesApiSupport::Auto)
                .resolve(&provider.base_url);
            (
                if responses {
                    "openai-responses"
                } else {
                    "openai-completions"
                },
                "Authorization",
            )
        }
    };
    let mut ids = HashSet::new();
    if !provider.serves_agent(ID)
        || !provider.enabled
        || provider.name.trim().is_empty()
        || provider.auth_type != "api-key"
        || !provider.auth_header.eq_ignore_ascii_case(header)
        || provider.id.is_empty()
        || !provider
            .id
            .bytes()
            .all(|c| c.is_ascii_hexdigit() || c == b'-')
        || models.is_empty()
        || models.iter().any(|m| {
            !m.enabled
                || m.provider_instance_id != provider.id
                || m.model_name.trim().is_empty()
                || !ids.insert(&m.model_name)
        })
    {
        return Err(AgentacleError::Validation(
            "invalid Harness provider or model".into(),
        ));
    }
    let entries = models.iter().map(|m| json!({
        "id": m.model_name,
        "name": if m.display_name.trim().is_empty() { &m.model_name } else { &m.display_name }
    })).collect::<Vec<_>>();
    serde_yaml_ng::to_value(json!({
        "displayName": provider.name, "api": api, "baseURL": provider.base_url,
        "apiKeyEnv": reference, "models": entries
    }))
    .map_err(|_| invalid())
}

impl JsonAgentAdapter {
    /// A per-turn overlay for dsh headless. Only the reference goes into the file.
    pub fn harness_chat_patch(
        provider: &ProviderInstance,
        model: &Model,
        root: &Path,
    ) -> Result<Vec<u8>> {
        let route = format!("agentacle-{}", provider.id);
        let config = profile(
            provider,
            std::slice::from_ref(model),
            "AGENTACLE_DSH_API_KEY",
        )?;
        serde_json::to_vec(&json!([
            {"id":"llm-pi-ai","config":{"providers":{(route.clone()):config}}},
            {"id":"agent-default-model","config":{"provider":route,"model":model.model_name}},
            {"id":"session-persistence-jsonl","config":{"root":root,"compression":"none"}}
        ]))
        .map_err(|_| invalid())
    }

    pub fn deepseek_harness() -> Result<Self> {
        Ok(Self::new(ID, BackupManager::default_root()?))
    }

    pub async fn apply_harness_models(
        &self,
        provider: &ProviderInstance,
        models: &[Model],
        key: &str,
    ) -> Result<()> {
        if self.agent_id != ID || key.trim().is_empty() {
            return Err(AgentacleError::Validation(
                "missing Harness provider key".into(),
            ));
        }
        let detected = self.detect().await?;
        let path = detected
            .config_paths
            .first()
            .filter(|_| detected.installed)
            .ok_or_else(|| AgentacleError::NotFound("Harness web profile".into()))?;
        let home = path.ancestors().nth(3).ok_or_else(invalid)?;
        if !home.is_absolute()
            || path != &home.join("profiles/web").join(PATCH)
            || path.ancestors().take(4).any(Path::is_symlink)
        {
            return Err(invalid());
        }
        let credentials = home.join(CREDENTIALS);
        let _credential_lock = files::lock(&credentials)?;
        let _patch_lock = files::lock(path)?;
        let original = files::read(path)?;
        let secrets = files::read(&credentials)?;
        let mut patch = parse(original.as_deref().unwrap_or("[]"))?;
        let mut doc = parse(
            secrets
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("{}"),
        )?;
        let routes = providers(&mut patch)?;
        let refs = credential_refs(&mut doc)?;
        let route = format!("agentacle-{}", provider.id);
        let reference = format!("{}_API_KEY", route.replace('-', "_").to_ascii_uppercase());
        let updated = profile(provider, models, &reference)?;
        if routes.iter().any(|(id, config)| {
            id.as_str() != Some(&route) && config["apiKeyEnv"].as_str() == Some(&reference)
        }) {
            return Err(invalid());
        }
        if let Some(existing) = routes.get_mut(route.as_str()) {
            if existing["apiKeyEnv"].as_str() != Some(&reference) {
                return Err(invalid());
            }
            let fields = existing.as_mapping_mut().ok_or_else(invalid)?;
            for (name, value) in updated.as_mapping().ok_or_else(invalid)? {
                fields.insert(name.clone(), value.clone());
            }
        } else {
            if refs.contains_key(reference.as_str()) {
                return Err(invalid());
            }
            routes.insert(route.into(), updated);
        }
        refs.insert(reference.into(), key.into());
        let encode = |value: &Yaml| serde_yaml_ng::to_string(value).map_err(|_| invalid());
        let next_patch = encode(&patch)?;
        let next_secrets = encode(&doc)?;
        files::commit(
            &self.config_manager,
            files::Change::new(&credentials, secrets.as_deref(), &next_secrets),
            files::Change::new(path, original.as_deref(), &next_patch),
        )
    }
}
