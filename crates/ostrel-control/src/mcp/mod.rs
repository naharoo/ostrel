//! The MCP endpoint of the control port: Streamable HTTP at `/mcp`, stateless, with the Admin API's bearer tokens
//! and its roles, and the protected resource metadata that tells a client where to get a token.

mod handler;
mod tools;

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::header::{CACHE_CONTROL, WWW_AUTHENTICATE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, middleware};
use ostrel_auth::control::ControlAuth;
use ostrel_core::audit::AuditLog;
use ostrel_core::auth_failures::AuthFailures;
use rmcp::transport::streamable_http_server::session::never::NeverSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use serde_json::json;
use tower::ServiceExt;

use self::handler::{Server, Shared};
use crate::ClientSource;
use crate::admin_api::{Gate, WallClock, authenticate_request};

/// The path of the endpoint.
pub const MCP_PATH: &str = "/mcp";
/// Where a client learns which authorization servers issue the tokens the endpoint takes (RFC 9728).
pub const RESOURCE_METADATA_PATH: &str = "/.well-known/oauth-protected-resource";

/// What the endpoint needs of the node.
pub struct McpParts {
    pub auth: Arc<ControlAuth>,
    pub now: WallClock,
    pub audit: Arc<AuditLog>,
    pub failures: AuthFailures,
    pub source: ClientSource,
    /// The Admin API's routes, which every tool asks in process.
    pub admin: Router,
    /// Whether `cancel_call` is offered (`control.mcp.allow_writes`).
    pub allow_writes: bool,
    /// The URL clients reach the control port at, with no trailing slash.
    pub resource_base: Option<String>,
    /// The issuers of the tokens the control port takes, named in the resource metadata.
    pub authorization_servers: Vec<String>,
    /// The `Host` values the endpoint answers to; any when empty.
    pub allowed_hosts: Vec<String>,
}

#[derive(Clone)]
struct Endpoint {
    auth: Arc<ControlAuth>,
    now: WallClock,
    audit: Arc<AuditLog>,
    failures: AuthFailures,
    source: ClientSource,
    service: StreamableHttpService<Server, NeverSessionManager>,
    metadata: Option<Arc<serde_json::Value>>,
}

/// The most a request to `/mcp` may carry: the Admin API's largest body, a contract, and the envelope around it.
const MAX_REQUEST_BYTES: usize = 16 * 1024 * 1024 + 64 * 1024;

/// The routes of the endpoint and of its resource metadata.
pub fn routes(parts: McpParts) -> Router {
    let McpParts {
        auth,
        now,
        audit,
        failures,
        source,
        admin,
        allow_writes,
        resource_base,
        authorization_servers,
        allowed_hosts,
    } = parts;
    let shared = Arc::new(Shared {
        admin,
        audit: Arc::clone(&audit),
        allow_writes,
    });
    let mut config = StreamableHttpServerConfig::default()
        .with_max_request_body_bytes(MAX_REQUEST_BYTES)
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .with_sse_keep_alive(None);
    config = if allowed_hosts.is_empty() {
        config.disable_allowed_hosts()
    } else {
        config.with_allowed_hosts(allowed_hosts)
    };
    let service = StreamableHttpService::new(
        move || {
            Ok(Server {
                shared: Arc::clone(&shared),
            })
        },
        Arc::new(NeverSessionManager::default()),
        config,
    );
    let metadata = resource_base.as_ref().map(|resource_base| {
        json!({
            "resource": format!("{resource_base}{MCP_PATH}"),
            "authorization_servers": authorization_servers,
            "bearer_methods_supported": ["header"],
        })
    });
    let endpoint = Endpoint {
        auth,
        now,
        audit,
        failures,
        source,
        service,
        metadata: metadata.map(Arc::new),
    };
    let mut router = Router::new().route(
        MCP_PATH,
        axum::routing::any(serve).layer(middleware::from_fn(no_store)),
    );
    if endpoint.metadata.is_some() {
        router = router
            .route(RESOURCE_METADATA_PATH, get(resource_metadata))
            .route(
                &format!("{RESOURCE_METADATA_PATH}{MCP_PATH}"),
                get(resource_metadata),
            );
    }
    router.with_state(endpoint)
}

async fn no_store(request: Request, next: middleware::Next) -> Response {
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn resource_metadata(State(endpoint): State<Endpoint>) -> Response {
    match &endpoint.metadata {
        Some(metadata) => Json(metadata.as_ref().clone()).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn serve(State(endpoint): State<Endpoint>, mut request: Request) -> Response {
    let caller = {
        let gate = Gate {
            auth: &endpoint.auth,
            now: &endpoint.now,
            audit: &endpoint.audit,
            failures: &endpoint.failures,
            source: &endpoint.source,
        };
        match authenticate_request(&gate, &request).await {
            Ok(caller) => caller,
            Err(refusal) => return refusal,
        }
    };
    request.extensions_mut().insert(caller);
    let service = endpoint.service.clone();
    match service.oneshot(request).await {
        Ok(response) => response.map(Body::new),
        Err(never) => match never {},
    }
}

/// `router` with the resource metadata URL in every `WWW-Authenticate: Bearer` challenge of a 401 it answers.
pub fn challenging_with_resource_metadata(router: Router, base: &str) -> Router {
    let url = format!("{base}{RESOURCE_METADATA_PATH}");
    let challenge = HeaderValue::from_str(&format!("Bearer resource_metadata=\"{url}\"")).ok();
    router.layer(middleware::map_response(move |mut response: Response| {
        let challenge = challenge.clone();
        async move {
            if response.status() == StatusCode::UNAUTHORIZED
                && let Some(challenge) = challenge
                && response
                    .headers()
                    .get(WWW_AUTHENTICATE)
                    .is_some_and(|value| value.as_bytes() == b"Bearer")
            {
                response.headers_mut().insert(WWW_AUTHENTICATE, challenge);
            }
            response
        }
    }))
}

#[cfg(test)]
#[path = "mcp_test.rs"]
mod mcp_test;
#[cfg(test)]
pub(crate) mod test_support;
