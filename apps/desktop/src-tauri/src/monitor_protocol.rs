//! Monitor Status Endpoint Protocol — desktop-side registry and pull poller.
//!
//! Manages user-configured monitoring endpoints, polls them at configured
//! intervals, and caches the results for consumption by `monitor_snapshot()`.
//! Endpoints are persisted as JSON in the Agentacle data directory.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use agentacle_core::monitor_protocol::MonitorStatusPayload;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

// ── Types ──

/// How an endpoint delivers its status to Agentacle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MonitorMode {
    /// Agentacle polls the endpoint URL at a fixed interval.
    Pull,
    /// The agent pushes status changes to the Gateway ingest endpoint.
    Push,
    /// Both pull and push are active; push data takes priority when fresh.
    Hybrid,
}

impl Default for MonitorMode {
    fn default() -> Self {
        Self::Pull
    }
}

/// User-facing configuration for one monitoring endpoint.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorEndpoint {
    /// Unique identifier (UUID v4).
    pub id: String,

    /// Agent platform identifier (e.g. `"openclaw"`). Multiple endpoints can
    /// share the same `agent_id` — it acts as a category grouping.
    pub agent_id: String,

    /// Optional base64-encoded icon (PNG/SVG) for this agent category.
    /// Stored on the first endpoint of a category; others may have `None`.
    #[serde(default)]
    pub icon_b64: Option<String>,

    /// Category display name (e.g. `"OpenClaw"`). Shared by all endpoints with
    /// the same `agent_id`. Independent from per-endpoint `name`.
    #[serde(default)]
    pub category_name: Option<String>,

    /// Human-readable display name for this specific endpoint (e.g. `"OpenClaw #1"`).
    pub name: String,

    /// The URL to poll for status (e.g. `"http://localhost:3000/agent/status"`).
    pub endpoint_url: String,

    /// Delivery mode.
    #[serde(default)]
    pub mode: MonitorMode,

    /// Poll interval in seconds (only used when `mode` is `Pull` or `Hybrid`).
    #[serde(default = "default_poll_interval")]
    pub poll_interval_secs: u64,

    /// Optional bearer token for remote endpoints that require authentication.
    /// Not used for localhost endpoints.
    #[serde(default)]
    pub auth_token: Option<String>,

    /// Whether this endpoint is actively monitored. When `false`, the poller
    /// skips it and push data is ignored; the cached status is cleared.
    #[serde(default = "default_enabled")]
    pub enabled: bool,
}

fn default_poll_interval() -> u64 {
    5
}

fn default_enabled() -> bool {
    true
}

/// Snapshot of a cached status with metadata for freshness tracking.
#[derive(Debug, Clone)]
pub struct CachedStatus {
    pub payload: MonitorStatusPayload,
    pub received_at: Instant,
    /// Wall-clock time when a pull endpoint's reported activity state last
    /// changed. `checked_at` is intentionally excluded because heartbeat
    /// responses commonly refresh it even while the agent remains idle.
    pub activity_observed_at: DateTime<Utc>,
}

/// Result of testing a connection to an endpoint.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionTestResult {
    pub ok: bool,
    pub health: Option<String>,
    pub phase: Option<String>,
    pub error: Option<String>,
    pub latency_ms: u64,
}

// ── Registry ──

static REGISTRY: OnceLock<Arc<MonitorEndpointRegistry>> = OnceLock::new();
static POLLER_STARTED: OnceLock<()> = OnceLock::new();

/// Global registry for monitoring endpoints. Holds endpoint configurations,
/// a status cache, and an HTTP client for polling.
pub struct MonitorEndpointRegistry {
    endpoints: Mutex<Vec<MonitorEndpoint>>,
    cache: Mutex<HashMap<String, CachedStatus>>,
    client: reqwest::Client,
    config_path: PathBuf,
}

impl MonitorEndpointRegistry {
    fn new(config_path: PathBuf) -> Self {
        let endpoints = Self::load_endpoints(&config_path).unwrap_or_default();
        Self {
            endpoints: Mutex::new(endpoints),
            cache: Mutex::new(HashMap::new()),
            // Connect timeout guards against unreachable endpoints; 5s is
            // generous for a local service, tight enough for remote ones.
            client: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(5))
                .timeout(Duration::from_secs(10))
                .build()
                .unwrap_or_default(),
            config_path,
        }
    }

    fn load_endpoints(path: &PathBuf) -> Option<Vec<MonitorEndpoint>> {
        let json = std::fs::read_to_string(path).ok()?;
        serde_json::from_str(&json).ok()
    }

    fn save_endpoints(&self) -> Result<(), String> {
        let endpoints = self.endpoints.lock().map_err(|e| e.to_string())?.clone();
        let json = serde_json::to_string_pretty(&endpoints).map_err(|e| e.to_string())?;
        if let Some(parent) = self.config_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        std::fs::write(&self.config_path, json).map_err(|e| e.to_string())
    }

    /// List all configured endpoints.
    pub fn list_endpoints(&self) -> Vec<MonitorEndpoint> {
        self.endpoints.lock().map(|e| e.clone()).unwrap_or_default()
    }

    /// Add a new endpoint. Returns the created endpoint (with generated ID).
    pub fn add_endpoint(
        &self,
        agent_id: String,
        name: String,
        endpoint_url: String,
        mode: MonitorMode,
        poll_interval_secs: u64,
        auth_token: Option<String>,
        icon_b64: Option<String>,
        category_name: Option<String>,
    ) -> Result<MonitorEndpoint, String> {
        let mut endpoints = self.endpoints.lock().map_err(|e| e.to_string())?;

        let endpoint = MonitorEndpoint {
            id: uuid::Uuid::new_v4().to_string(),
            agent_id,
            icon_b64,
            category_name,
            name,
            endpoint_url,
            mode,
            poll_interval_secs: poll_interval_secs.max(1),
            auth_token,
            enabled: true,
        };
        endpoints.push(endpoint.clone());
        drop(endpoints);
        self.save_endpoints()?;
        Ok(endpoint)
    }

    /// Update an existing endpoint by ID.
    pub fn update_endpoint(
        &self,
        id: &str,
        updates: MonitorEndpointUpdate,
    ) -> Result<MonitorEndpoint, String> {
        let mut endpoints = self.endpoints.lock().map_err(|e| e.to_string())?;

        let endpoint = endpoints
            .iter_mut()
            .find(|ep| ep.id == id)
            .ok_or_else(|| format!("endpoint '{}' not found", id))?;

        if let Some(agent_id) = updates.agent_id {
            endpoint.agent_id = agent_id;
        }
        if let Some(name) = updates.name {
            endpoint.name = name;
        }
        if let Some(url) = updates.endpoint_url {
            endpoint.endpoint_url = url;
        }
        if let Some(mode) = updates.mode {
            endpoint.mode = mode;
        }
        if let Some(interval) = updates.poll_interval_secs {
            endpoint.poll_interval_secs = interval.max(1);
        }
        if let Some(token) = updates.auth_token {
            endpoint.auth_token = if token.is_empty() { None } else { Some(token) };
        }
        if let Some(icon_b64) = updates.icon_b64 {
            endpoint.icon_b64 = icon_b64;
        }
        if let Some(enabled) = updates.enabled {
            endpoint.enabled = enabled;
            // When disabling, clear any cached status so the widget/tray
            // no longer shows stale data for this endpoint.
            if !enabled {
                if let Ok(mut cache) = self.cache.lock() {
                    cache.remove(&endpoint.id);
                }
            }
        }

        let result = endpoint.clone();
        drop(endpoints);
        self.save_endpoints()?;
        Ok(result)
    }

    /// Remove an endpoint by ID.
    pub fn remove_endpoint(&self, id: &str) -> Result<(), String> {
        let mut endpoints = self.endpoints.lock().map_err(|e| e.to_string())?;
        let len_before = endpoints.len();
        endpoints.retain(|ep| ep.id != id);
        if endpoints.len() == len_before {
            return Err(format!("endpoint '{}' not found", id));
        }
        drop(endpoints);
        self.save_endpoints()?;
        // Remove the cached status keyed by endpoint id.
        if let Ok(mut cache) = self.cache.lock() {
            cache.remove(id);
        }
        Ok(())
    }

    /// Test a connection to an endpoint URL without saving it.
    pub async fn test_connection(
        &self,
        url: &str,
        auth_token: Option<&str>,
    ) -> ConnectionTestResult {
        let started = Instant::now();
        let mut req = self.client.get(url);
        if let Some(token) = auth_token {
            if !token.is_empty() {
                req = req.bearer_auth(token);
            }
        }
        match req.send().await {
            Ok(resp) => {
                let latency = started.elapsed().as_millis() as u64;
                if !resp.status().is_success() {
                    return ConnectionTestResult {
                        ok: false,
                        health: None,
                        phase: None,
                        error: Some(format!("HTTP {}", resp.status().as_u16())),
                        latency_ms: latency,
                    };
                }
                match resp.json::<MonitorStatusPayload>().await {
                    Ok(payload) => ConnectionTestResult {
                        ok: true,
                        health: Some(payload.health.as_str().to_string()),
                        phase: Some(payload.phase),
                        error: None,
                        latency_ms: latency,
                    },
                    Err(e) => ConnectionTestResult {
                        ok: false,
                        health: None,
                        phase: None,
                        error: Some(format!("invalid response: {}", e)),
                        latency_ms: latency,
                    },
                }
            }
            Err(e) => ConnectionTestResult {
                ok: false,
                health: None,
                phase: None,
                error: Some(e.to_string()),
                latency_ms: started.elapsed().as_millis() as u64,
            },
        }
    }

    /// Poll a single endpoint and update the cache.
    async fn poll_endpoint(&self, endpoint: &MonitorEndpoint) {
        let mut req = self.client.get(&endpoint.endpoint_url);
        if let Some(token) = &endpoint.auth_token {
            req = req.bearer_auth(token);
        }
        match req.send().await {
            Ok(resp) if resp.status().is_success() => {
                if let Ok(payload) = resp.json::<MonitorStatusPayload>().await {
                    if let Ok(mut cache) = self.cache.lock() {
                        let activity_observed_at = polled_activity_observed_at(
                            cache.get(&endpoint.id),
                            &payload,
                            Utc::now(),
                        );
                        cache.insert(
                            endpoint.id.clone(),
                            CachedStatus {
                                payload,
                                received_at: Instant::now(),
                                activity_observed_at,
                            },
                        );
                    }
                }
            }
            Ok(resp) => {
                tracing::warn!(
                    "monitor endpoint {} ({}) returned HTTP {}",
                    endpoint.name,
                    endpoint.endpoint_url,
                    resp.status().as_u16()
                );
            }
            Err(e) => {
                tracing::warn!(
                    "monitor endpoint {} ({}) poll failed: {}",
                    endpoint.name,
                    endpoint.endpoint_url,
                    e
                );
            }
        }
    }

    /// Record a push from an agent. Called by the Gateway ingest handler.
    /// Ignores pushes for disabled endpoints.
    pub fn record_push(&self, payload: MonitorStatusPayload) {
        // Look up endpoint id by agent_id for cache keying.
        // Skip disabled endpoints — they should not receive push data.
        let endpoint_id = self.endpoints.lock().ok().and_then(|eps| {
            eps.iter()
                .find(|ep| ep.agent_id == payload.agent_id && ep.enabled)
                .map(|ep| ep.id.clone())
        });
        let cache_key = endpoint_id.unwrap_or_else(|| payload.agent_id.clone());
        if let Ok(mut cache) = self.cache.lock() {
            cache.insert(
                cache_key,
                CachedStatus {
                    payload,
                    received_at: Instant::now(),
                    activity_observed_at: Utc::now(),
                },
            );
        }
    }

    /// Return cached statuses paired with the endpoint config's `agent_id`
    /// and display `name`, so callers can group by the user-configured
    /// category rather than the payload's self-reported `agent_id`.
    pub fn get_all_cached_by_endpoint(&self) -> Vec<(String, String, CachedStatus)> {
        let endpoints = match self.endpoints.lock() {
            Ok(e) => e,
            Err(_) => return Vec::new(),
        };
        let cache = match self.cache.lock() {
            Ok(c) => c,
            Err(_) => return Vec::new(),
        };
        let now = Instant::now();
        let mut result = Vec::new();
        for ep in endpoints.iter() {
            if !ep.enabled {
                continue;
            }
            if let Some(cached) = cache.get(&ep.id) {
                if now.duration_since(cached.received_at) < Duration::from_secs(60) {
                    result.push((ep.agent_id.clone(), ep.name.clone(), cached.clone()));
                }
            }
        }
        result
    }

    /// Get the category name and icon for an agent_id from the first matching endpoint.
    pub fn category_info(&self, agent_id: &str) -> (Option<String>, Option<String>) {
        let endpoints = self.endpoints.lock().ok();
        let endpoints = match endpoints {
            Some(e) => e,
            None => return (None, None),
        };
        let first = endpoints.iter().find(|ep| ep.agent_id == agent_id);
        match first {
            Some(ep) => (ep.category_name.clone(), ep.icon_b64.clone()),
            None => (None, None),
        }
    }

    /// Update the category name and/or icon for all endpoints sharing an agent_id.
    /// `category_name` and `icon_b64` are independent of per-endpoint `name`.
    pub fn update_category(
        &self,
        agent_id: &str,
        category_name: Option<String>,
        icon_b64: Option<Option<String>>,
    ) -> Result<u32, String> {
        let mut endpoints = self.endpoints.lock().map_err(|e| e.to_string())?;
        let mut count = 0u32;
        for ep in endpoints.iter_mut() {
            if ep.agent_id == agent_id {
                if let Some(ref n) = category_name {
                    ep.category_name = Some(n.clone());
                }
                if let Some(ref icon) = icon_b64 {
                    ep.icon_b64 = icon.clone();
                }
                count += 1;
            }
        }
        if count > 0 {
            drop(endpoints);
            self.save_endpoints()?;
        }
        Ok(count)
    }
}

fn polled_activity_observed_at(
    previous: Option<&CachedStatus>,
    payload: &MonitorStatusPayload,
    now: DateTime<Utc>,
) -> DateTime<Utc> {
    previous
        .filter(|cached| same_reported_activity(&cached.payload, payload))
        .map(|cached| cached.activity_observed_at)
        .unwrap_or(now)
}

fn same_reported_activity(previous: &MonitorStatusPayload, current: &MonitorStatusPayload) -> bool {
    previous.health == current.health
        && previous.phase == current.phase
        && match (&previous.projects, &current.projects) {
            (None, None) => true,
            (Some(previous), Some(current)) if previous.len() == current.len() => {
                previous.iter().zip(current).all(|(previous, current)| {
                    previous.project_id == current.project_id
                        && previous.health == current.health
                        && previous.phase == current.phase
                        && previous.session_count == current.session_count
                        && previous.last_activity_at == current.last_activity_at
                })
            }
            _ => false,
        }
}

/// Partial update fields for an endpoint.
#[derive(Debug, Clone, Default)]
pub struct MonitorEndpointUpdate {
    pub agent_id: Option<String>,
    pub name: Option<String>,
    pub endpoint_url: Option<String>,
    pub mode: Option<MonitorMode>,
    pub poll_interval_secs: Option<u64>,
    pub auth_token: Option<String>,
    pub icon_b64: Option<Option<String>>,
    pub enabled: Option<bool>,
}

// ── Initialization ──

fn config_path() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Agentacle")
        .join("monitor_endpoints.json")
}

/// Get or initialize the global registry.
pub fn registry() -> &'static Arc<MonitorEndpointRegistry> {
    REGISTRY.get_or_init(|| Arc::new(MonitorEndpointRegistry::new(config_path())))
}

/// Start the background pull poller. Idempotent — only starts once.
pub fn start_poller() {
    POLLER_STARTED.get_or_init(|| {
        let registry = registry().clone();
        tokio::spawn(async move {
            poller_loop(registry).await;
        });
    });
}

async fn poller_loop(registry: Arc<MonitorEndpointRegistry>) {
    let mut last_polled: HashMap<String, Instant> = HashMap::new();
    loop {
        let endpoints = registry.list_endpoints();
        let now = Instant::now();
        let mut next_sleep = Duration::from_secs(5);
        for endpoint in &endpoints {
            if !endpoint.enabled
                || !matches!(endpoint.mode, MonitorMode::Pull | MonitorMode::Hybrid)
            {
                last_polled.remove(&endpoint.id);
                continue;
            }

            let interval = Duration::from_secs(endpoint.poll_interval_secs.max(1));
            let elapsed = last_polled
                .get(&endpoint.id)
                .map(|last| now.saturating_duration_since(*last));
            if elapsed.is_none_or(|elapsed| elapsed >= interval) {
                registry.poll_endpoint(endpoint).await;
                last_polled.insert(endpoint.id.clone(), Instant::now());
                next_sleep = next_sleep.min(interval);
            } else if let Some(remaining) =
                elapsed.and_then(|elapsed| interval.checked_sub(elapsed))
            {
                next_sleep = next_sleep.min(remaining);
            }
        }
        tokio::time::sleep(next_sleep.max(Duration::from_secs(1))).await;
    }
}

// ── Tauri Commands ──

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddEndpointInput {
    pub agent_id: String,
    pub name: String,
    pub endpoint_url: String,
    #[serde(default)]
    pub mode: MonitorMode,
    #[serde(default = "default_poll_interval")]
    pub poll_interval_secs: u64,
    #[serde(default)]
    pub auth_token: Option<String>,
    #[serde(default)]
    pub icon_b64: Option<String>,
    #[serde(default)]
    pub category_name: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateEndpointInput {
    pub id: String,
    pub agent_id: Option<String>,
    pub name: Option<String>,
    pub endpoint_url: Option<String>,
    pub mode: Option<MonitorMode>,
    pub poll_interval_secs: Option<u64>,
    pub auth_token: Option<String>,
    #[serde(default)]
    pub icon_b64: Option<Option<String>>,
    pub enabled: Option<bool>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TestConnectionInput {
    pub endpoint_url: String,
    #[serde(default)]
    pub auth_token: Option<String>,
}

#[tauri::command]
pub fn list_monitor_endpoints() -> Result<Vec<MonitorEndpoint>, String> {
    Ok(registry().list_endpoints())
}

#[tauri::command]
pub fn add_monitor_endpoint(input: AddEndpointInput) -> Result<MonitorEndpoint, String> {
    if input.agent_id.trim().is_empty() {
        return Err("agent ID is required".into());
    }
    if input.endpoint_url.trim().is_empty() {
        return Err("endpoint URL is required".into());
    }
    if input.name.trim().is_empty() {
        return Err("display name is required".into());
    }
    registry().add_endpoint(
        input.agent_id.trim().to_lowercase(),
        input.name.trim().to_string(),
        input.endpoint_url.trim().to_string(),
        input.mode,
        input.poll_interval_secs,
        input.auth_token,
        input.icon_b64,
        input.category_name.map(|s| s.trim().to_string()),
    )
}

#[tauri::command]
pub fn update_monitor_endpoint(input: UpdateEndpointInput) -> Result<MonitorEndpoint, String> {
    let updates = MonitorEndpointUpdate {
        agent_id: input.agent_id.map(|s| s.trim().to_lowercase()),
        name: input.name.map(|s| s.trim().to_string()),
        endpoint_url: input.endpoint_url.map(|s| s.trim().to_string()),
        mode: input.mode,
        poll_interval_secs: input.poll_interval_secs,
        auth_token: input.auth_token,
        icon_b64: input.icon_b64,
        enabled: input.enabled,
    };
    registry().update_endpoint(&input.id, updates)
}

#[tauri::command]
pub fn remove_monitor_endpoint(id: String) -> Result<(), String> {
    registry().remove_endpoint(&id)
}

#[tauri::command]
pub async fn test_monitor_endpoint(
    input: TestConnectionInput,
) -> Result<ConnectionTestResult, String> {
    Ok(registry()
        .test_connection(&input.endpoint_url, input.auth_token.as_deref())
        .await)
}

// ── Category update ──

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCategoryInput {
    pub agent_id: String,
    #[serde(default)]
    pub category_name: Option<String>,
    #[serde(default)]
    pub icon_b64: Option<Option<String>>,
}

#[tauri::command]
pub fn update_monitor_category(input: UpdateCategoryInput) -> Result<u32, String> {
    if input.agent_id.trim().is_empty() {
        return Err("agent ID is required".into());
    }
    registry().update_category(
        input.agent_id.trim(),
        input.category_name.map(|s| s.trim().to_string()),
        input.icon_b64,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use agentacle_core::monitor_protocol::MonitorHealth;
    use chrono::TimeZone;

    fn payload(checked_at: DateTime<Utc>, phase: &str) -> MonitorStatusPayload {
        MonitorStatusPayload {
            protocol_version: "1.0".into(),
            agent_id: "remote-agent".into(),
            health: MonitorHealth::Gray,
            phase: phase.into(),
            projects: None,
            checked_at,
        }
    }

    #[test]
    fn pull_heartbeat_does_not_refresh_activity_time() {
        let first_seen = Utc.with_ymd_and_hms(2026, 9, 8, 1, 0, 0).unwrap();
        let previous = CachedStatus {
            payload: payload(first_seen, "inactive"),
            received_at: Instant::now(),
            activity_observed_at: first_seen,
        };
        let heartbeat = payload(
            Utc.with_ymd_and_hms(2026, 9, 8, 2, 0, 0).unwrap(),
            "inactive",
        );

        assert_eq!(
            polled_activity_observed_at(
                Some(&previous),
                &heartbeat,
                Utc.with_ymd_and_hms(2026, 9, 8, 2, 0, 1).unwrap(),
            ),
            first_seen
        );
    }

    #[test]
    fn pull_status_change_refreshes_activity_time() {
        let first_seen = Utc.with_ymd_and_hms(2026, 9, 8, 1, 0, 0).unwrap();
        let changed_at = Utc.with_ymd_and_hms(2026, 9, 8, 2, 0, 0).unwrap();
        let previous = CachedStatus {
            payload: payload(first_seen, "inactive"),
            received_at: Instant::now(),
            activity_observed_at: first_seen,
        };

        assert_eq!(
            polled_activity_observed_at(
                Some(&previous),
                &payload(changed_at, "running"),
                changed_at,
            ),
            changed_at
        );
    }
}
