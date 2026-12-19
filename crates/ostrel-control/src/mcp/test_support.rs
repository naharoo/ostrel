//! The MCP endpoint over a scripted Admin API, spoken to in raw JSON-RPC.

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use ostrel_auth::token_issuers::BearerToken;
use serde_json::{Value, json};
use tower::ServiceExt;

use super::{McpParts, routes};
use crate::admin_api::test_support::{control_auth, now, source};
use crate::admin_api::{AdminReads, AdminWrites};

pub(crate) const BASE: &str = "https://ostrel.acme.example";

/// What a test changes of the endpoint.
#[derive(Default)]
pub(crate) struct Setup {
    pub(crate) allow_writes: bool,
    pub(crate) allowed_hosts: Vec<String>,
    pub(crate) networks: Vec<&'static str>,
    /// Whether the node has no `control.public_url`, so that the resource is not named.
    pub(crate) unnamed: bool,
}

/// The endpoint over an Admin API that answers `reads` and `writes`.
pub(crate) fn app(setup: &Setup, reads: AdminReads, writes: AdminWrites) -> Router {
    let admin = crate::admin_api::test_support::app_over_all(reads, writes);
    routes(McpParts {
        auth: std::sync::Arc::new(control_auth()),
        now: std::sync::Arc::new(now),
        audit: std::sync::Arc::new(ostrel_core::audit::AuditLog::log_only(std::sync::Arc::new(
            || {
                Some(
                    ostrel_gateway_proto::identifiers::Ts::try_from(1_800_000_000_000_000).unwrap(),
                )
            },
        ))),
        failures: ostrel_core::auth_failures::AuthFailures::default(),
        source: source(1_000, &setup.networks),
        admin,
        allow_writes: setup.allow_writes,
        resource_base: (!setup.unnamed).then(|| BASE.to_owned()),
        authorization_servers: vec![crate::admin_api::test_support::CORP.to_owned()],
        allowed_hosts: setup.allowed_hosts.clone(),
    })
}

/// What the endpoint answered.
pub(crate) struct Reply {
    pub(crate) status: StatusCode,
    pub(crate) headers: HeaderMap,
    pub(crate) body: String,
}

impl Reply {
    pub(crate) fn json(&self) -> Value {
        serde_json::from_str(&self.body)
            .unwrap_or_else(|error| panic!("the body is not JSON ({error}): {}", self.body))
    }
}

/// A request of any method to `path`, with the headers given, from `peer`.
pub(crate) async fn send(
    app: &Router,
    method: Method,
    path: &str,
    headers: &[(&str, String)],
    body: Option<Value>,
    peer: [u8; 4],
) -> Reply {
    let mut request = Request::builder().method(method).uri(path);
    for (name, value) in headers {
        request = request.header(*name, value);
    }
    let mut request = request
        .body(body.map_or_else(Body::empty, |body| Body::from(body.to_string())))
        .unwrap();
    request
        .extensions_mut()
        .insert(ConnectInfo(std::net::SocketAddr::from((peer, 40_000))));
    let response = app.clone().oneshot(request).await.unwrap();
    let (parts, body) = response.into_parts();
    let bytes = axum::body::to_bytes(body, usize::MAX).await.unwrap();
    Reply {
        status: parts.status,
        headers: parts.headers,
        body: String::from_utf8(bytes.to_vec()).unwrap(),
    }
}

/// A JSON-RPC request to `/mcp`, bearing `token` when there is one.
pub(crate) async fn rpc(
    app: &Router,
    token: Option<&BearerToken>,
    method: &str,
    params: Value,
) -> Reply {
    rpc_from(app, token, method, params, &[], [10, 0, 0, 1]).await
}

pub(crate) async fn rpc_from(
    app: &Router,
    token: Option<&BearerToken>,
    method: &str,
    params: Value,
    extra: &[(&str, String)],
    peer: [u8; 4],
) -> Reply {
    let mut headers = vec![
        ("content-type", "application/json".to_owned()),
        ("accept", "application/json, text/event-stream".to_owned()),
    ];
    if !extra.iter().any(|(name, _)| *name == "host") {
        headers.push(("host", "ostrel.acme.example".to_owned()));
    }
    if let Some(token) = token {
        headers.push(("authorization", format!("Bearer {}", token.expose())));
    }
    headers.extend(extra.iter().cloned());
    send(
        app,
        Method::POST,
        "/mcp",
        &headers,
        Some(json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params})),
        peer,
    )
    .await
}

/// The names `tools/list` gives, in order.
pub(crate) async fn tool_names(app: &Router, token: &BearerToken) -> Vec<String> {
    let reply = rpc(app, Some(token), "tools/list", json!({})).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    reply.json()["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("no tools in {}", reply.body))
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect()
}
