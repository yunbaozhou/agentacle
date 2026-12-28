//! Inbound request guard.
//!
//! Binding to loopback keeps other machines out, but not the browser: a web
//! page can still reach `127.0.0.1` (directly, or through DNS rebinding, where
//! an attacker's hostname is re-pointed at loopback). Every request proxied
//! here is sent upstream with the user's real provider key, so the gateway
//! refuses anything that does not look like a local agent talking to it:
//!
//! 1. the `Host` header must name loopback (defeats DNS rebinding),
//! 2. a request carrying an `Origin` must come from loopback (defeats plain
//!    cross-site requests),
//! 3. when a token is configured, the caller must present it.

use std::sync::Arc;

use axum::{
    extract::{Request, State},
    http::{header, HeaderMap, StatusCode, Uri},
    middleware::Next,
    response::Response,
};

/// Header a non-agent caller (hooks, MSEP push, the session center) can use
/// to present the token without pretending to be a provider API key.
pub const TOKEN_HEADER: &str = "x-agentacle-token";
/// The same header under the product's earlier name; callers configured
/// before the rename still send it.
pub const LEGACY_TOKEN_HEADER: &str = "x-runtimedeck-token";

#[derive(Debug, Clone, Default)]
pub struct AuthConfig {
    /// `None` skips the token check; host and origin are always enforced.
    pub token: Option<String>,
}

pub(crate) async fn guard(
    State(auth): State<Arc<AuthConfig>>,
    request: Request,
    next: Next,
) -> Response {
    if !host_is_loopback(request.headers(), request.uri()) {
        return crate::error_response(StatusCode::FORBIDDEN, "gateway only serves loopback hosts");
    }
    if !origin_is_loopback(request.headers()) {
        return crate::error_response(
            StatusCode::FORBIDDEN,
            "cross-origin requests are not allowed",
        );
    }
    // A route that checks a credential of its own is still held to the host
    // and origin rules above.
    let self_authenticated = request.uri().path() == crate::WORKBUDDY_PATH;
    if let Some(expected) = auth.token.as_deref().filter(|_| !self_authenticated) {
        if !presents_token(request.headers(), request.uri(), expected) {
            return crate::error_response(
                StatusCode::UNAUTHORIZED,
                "missing or invalid Agentacle gateway token; restart the agent from Agentacle or re-enable its integration",
            );
        }
    }
    next.run(request).await
}

fn host_is_loopback(headers: &HeaderMap, uri: &Uri) -> bool {
    let host = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .or_else(|| uri.authority().map(|authority| authority.as_str()));
    // A request with no host at all cannot be a rebinding attempt: browsers
    // always send one.
    host.map_or(true, is_loopback_authority)
}

fn origin_is_loopback(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else {
        return true;
    };
    let Ok(origin) = origin.to_str() else {
        return false;
    };
    origin
        .split_once("://")
        .is_some_and(|(_, authority)| is_loopback_authority(authority))
}

/// `authority` is `host[:port]`, where an IPv6 host is bracketed.
fn is_loopback_authority(authority: &str) -> bool {
    let authority = authority.trim().trim_end_matches('/');
    let host = if let Some(rest) = authority.strip_prefix('[') {
        match rest.split_once(']') {
            Some((host, _)) => host,
            None => return false,
        }
    } else {
        authority
            .rsplit_once(':')
            .map_or(authority, |(host, port)| {
                if port.bytes().all(|b| b.is_ascii_digit()) {
                    host
                } else {
                    authority
                }
            })
    };
    host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "::1"
}

fn presents_token(headers: &HeaderMap, uri: &Uri, expected: &str) -> bool {
    let header_value = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
    let bearer = header_value("authorization").map(|value| {
        value
            .strip_prefix("Bearer ")
            .or_else(|| value.strip_prefix("bearer "))
            .unwrap_or(value)
    });
    // Each agent sends its "API key" where its own provider expects it.
    let from_headers = [
        header_value(TOKEN_HEADER),
        header_value(LEGACY_TOKEN_HEADER),
        header_value("x-api-key"),
        header_value("x-goog-api-key"),
        bearer,
    ];
    if from_headers
        .into_iter()
        .flatten()
        .any(|candidate| constant_time_eq(candidate.trim(), expected))
    {
        return true;
    }
    // Hook commands and Gemini's `?key=` can only carry it in the URL.
    uri.query().is_some_and(|query| {
        query.split('&').any(|pair| {
            pair.split_once('=').is_some_and(|(name, value)| {
                (name == "token" || name == "key") && constant_time_eq(value, expected)
            })
        })
    })
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Build a random gateway token. It only has to be unguessable by a web page
/// or another user's process for the lifetime of one install or session.
pub fn generate_token() -> String {
    format!(
        "agt-{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.insert(
                header::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                value.parse().unwrap(),
            );
        }
        map
    }

    #[test]
    fn only_loopback_authorities_pass() {
        for ok in [
            "127.0.0.1",
            "127.0.0.1:8788",
            "localhost:8788",
            "LOCALHOST",
            "[::1]:8788",
        ] {
            assert!(is_loopback_authority(ok), "{ok}");
        }
        for bad in [
            "evil.example",
            "evil.example:8788",
            "127.0.0.1.evil.example",
            "localhost.evil.example:8788",
            "192.168.1.5:8788",
            "[::2]:8788",
            "[::1",
        ] {
            assert!(!is_loopback_authority(bad), "{bad}");
        }
    }

    #[test]
    fn rebinding_and_cross_site_requests_are_rejected() {
        let uri: Uri = "/v1/messages".parse().unwrap();
        assert!(host_is_loopback(
            &headers(&[("host", "127.0.0.1:8788")]),
            &uri
        ));
        assert!(host_is_loopback(&HeaderMap::new(), &uri));
        assert!(!host_is_loopback(
            &headers(&[("host", "attacker.example:8788")]),
            &uri
        ));

        assert!(origin_is_loopback(&HeaderMap::new()));
        assert!(origin_is_loopback(&headers(&[(
            "origin",
            "http://localhost:1420"
        )])));
        assert!(!origin_is_loopback(&headers(&[(
            "origin",
            "https://attacker.example"
        )])));
        assert!(!origin_is_loopback(&headers(&[("origin", "null")])));
    }

    #[test]
    fn token_is_accepted_wherever_an_agent_puts_its_key() {
        let uri: Uri = "/v1/messages".parse().unwrap();
        for carrier in [
            ("x-api-key", "tok"),
            ("authorization", "Bearer tok"),
            ("x-goog-api-key", "tok"),
            (TOKEN_HEADER, "tok"),
            (LEGACY_TOKEN_HEADER, "tok"),
        ] {
            assert!(
                presents_token(&headers(&[carrier]), &uri, "tok"),
                "{carrier:?}"
            );
        }
        assert!(!presents_token(
            &headers(&[("x-api-key", "runtimedeck-gateway")]),
            &uri,
            "tok"
        ));
        assert!(!presents_token(&HeaderMap::new(), &uri, "tok"));

        let hook: Uri = "/_agentacle/claude-hook?token=tok".parse().unwrap();
        assert!(presents_token(&HeaderMap::new(), &hook, "tok"));
        let gemini: Uri = "/v1beta/models/x:generateContent?alt=sse&key=tok"
            .parse()
            .unwrap();
        assert!(presents_token(&HeaderMap::new(), &gemini, "tok"));
        let wrong: Uri = "/_agentacle/claude-hook?token=nope".parse().unwrap();
        assert!(!presents_token(&HeaderMap::new(), &wrong, "tok"));
        // Hooks installed before the rename keep their old path.
        let legacy: Uri = "/_runtimedeck/claude-hook?token=tok".parse().unwrap();
        assert!(presents_token(&HeaderMap::new(), &legacy, "tok"));
    }

    #[test]
    fn generated_tokens_are_long_and_distinct() {
        let (a, b) = (generate_token(), generate_token());
        assert_ne!(a, b);
        assert_eq!(a.len(), 4 + 64);
        assert!(a.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
    }
}
