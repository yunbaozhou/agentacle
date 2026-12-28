use super::{RoleModelMap, RuntimeTarget, StatusCode, Value};

pub(super) fn upstream_status(response: &super::Response) -> StatusCode {
    response
        .extensions()
        .get::<StatusCode>()
        .copied()
        .unwrap_or(response.status())
}

#[test]
fn stream_errors_preserve_rejection_for_routing() {
    let response = super::streaming_error_response(StatusCode::TOO_MANY_REQUESTS, "busy");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(upstream_status(&response), StatusCode::TOO_MANY_REQUESTS);
}

pub fn is_route(key: &str) -> bool {
    matches!(key, "@reasoning" | "@tools" | "@fallback")
}

#[derive(Debug, Clone, Default)]
pub struct ModelRoutes {
    reasoning: Option<String>,
    tools: Option<String>,
    fallback: Option<String>,
}

impl ModelRoutes {
    pub async fn load(
        store: &dyn agentacle_core::ProviderStore,
        runtime: &agentacle_core::Runtime,
    ) -> Self {
        if !runtime.role_models.keys().any(|k| is_route(k)) {
            return Self::default();
        }
        let models = store
            .list_models(&runtime.provider_instance_id)
            .await
            .unwrap_or_default();
        let enabled = models
            .into_iter()
            .filter(|m| m.enabled && !m.model_name.trim().is_empty())
            .map(|m| m.model_name)
            .collect::<Vec<_>>();
        Self::from_roles(&runtime.role_models, &enabled)
    }

    pub fn from_roles(roles: &RoleModelMap, enabled: &[String]) -> Self {
        let model = |key: &str| roles.get(key).filter(|v| enabled.contains(v)).cloned();
        Self {
            reasoning: model("@reasoning"),
            tools: model("@tools"),
            fallback: model("@fallback"),
        }
    }

    fn select(&self, body: &Value) -> Option<&String> {
        let effort = body
            .pointer("/reasoning/effort")
            .or_else(|| body.get("reasoning_effort"));
        if matches!(
            effort.and_then(Value::as_str),
            Some("high" | "xhigh" | "max")
        ) || matches!(
            body.pointer("/thinking/type").and_then(Value::as_str),
            Some("enabled" | "adaptive")
        ) || body
            .pointer("/generationConfig/thinkingConfig/thinkingLevel")
            .and_then(Value::as_str)
            .is_some_and(|s| s.eq_ignore_ascii_case("high"))
        {
            if self.reasoning.is_some() {
                return self.reasoning.as_ref();
            }
        }
        if body
            .get("tools")
            .and_then(Value::as_array)
            .is_some_and(|a| !a.is_empty())
            && body["tool_choice"] != "none"
            && body["tool_choice"]["type"] != "none"
            && body
                .pointer("/toolConfig/functionCallingConfig/mode")
                .and_then(Value::as_str)
                != Some("NONE")
        {
            return self.tools.as_ref();
        }
        None
    }
}

impl RuntimeTarget {
    pub(super) fn select_task(&mut self, body: &Value) {
        if let Some(model) = self.routes.select(body) {
            self.model_name = Some(model.clone());
        }
    }

    // Consume the backup before retrying, even if it also rejects the request.
    pub(super) fn retry_rejection(&mut self, status: StatusCode, incoming: Option<&str>) -> bool {
        if !matches!(
            status,
            StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE
        ) {
            return false;
        }
        let Some(next) = self.routes.fallback.take() else {
            return false;
        };
        if self.model_name.as_deref().or(incoming) == Some(next.as_str()) {
            return false;
        }
        self.model_name = Some(next);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tasks_are_opt_in_and_do_not_shadow_roles() {
        let roles = RoleModelMap::from([
            ("@tools".into(), "coder".into()),
            ("@reasoning".into(), "deep".into()),
            ("@fallback".into(), "disabled".into()),
        ]);
        let routes = ModelRoutes::from_roles(&roles, &["coder".into(), "deep".into()]);
        assert!(routes.fallback.is_none());
        assert_eq!(
            crate::resolve_role(Some("coder"), &roles, "default"),
            "default"
        );
        assert_eq!(routes.select(&json!({"tools":[{}]})).unwrap(), "coder");
        assert!(routes
            .select(&json!({"tools":[{}],"tool_choice":"none"}))
            .is_none());
        for body in [
            json!({"thinking":{"type":"enabled"},"tools":[{}]}),
            json!({"reasoning":{"effort":"high"}}),
            json!({"generationConfig":{"thinkingConfig":{"thinkingLevel":"HIGH"}}}),
        ] {
            assert_eq!(routes.select(&body).unwrap(), "deep");
            assert!(ModelRoutes::default().select(&body).is_none());
        }
    }

    #[test]
    fn retries_only_once_on_rejection_and_never_on_same_model() {
        for code in [200, 400, 401, 429, 500, 502, 503, 504] {
            let mut target = RuntimeTarget {
                identity: Default::default(),
                base_url: String::new(),
                protocol: crate::TargetProtocol::Anthropic,
                auth_header: String::new(),
                api_key: None,
                model_name: Some("main".into()),
                routes: ModelRoutes {
                    fallback: Some("backup".into()),
                    ..Default::default()
                },
                extra_headers: vec![],
                supports_responses_api: false,
            };
            let status = StatusCode::from_u16(code).unwrap();
            let retry = matches!(code, 429 | 503);
            assert_eq!(target.retry_rejection(status, None), retry);
            assert_eq!(
                target.model_name.as_deref(),
                Some(if retry { "backup" } else { "main" })
            );
            assert!(!target.retry_rejection(status, None));
            target.routes.fallback = target.model_name.clone();
            assert!(!target.retry_rejection(StatusCode::SERVICE_UNAVAILABLE, None));
        }
    }
}
