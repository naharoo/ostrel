//! The OAuth routes a listener with `serve_oauth` serves next to the gateway service: the token endpoint, the
//! authorization server metadata under both well-known paths, and the JWKS of the signing keys.

mod forwarded_for;
mod response;
#[cfg(test)]
mod test_support;
mod token_form;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::SystemTime;

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::rejection::BytesRejection;
use axum::extract::{ConnectInfo, DefaultBodyLimit, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use ostrel_auth::client::{
    AUTHORIZATION_SERVER_METADATA_PATH, AuthorizationServerMetadata, ClientAuth, JWKS_PATH,
    OPENID_CONFIGURATION_PATH, TOKEN_ENDPOINT_PATH, TokenEndpointError, TokenEndpointLimits,
    TrustedProxies,
};
use serde_json::Value;

use self::forwarded_for::forwarded_for;
use self::response::{OAuthErrorResponse, token_response};
use self::token_form::{TOKEN_REQUEST_BODY_LIMIT, TokenFormError, parse_token_request};

/// Reads the current time; `SystemTime::now` in production.
pub type WallClock = Arc<dyn Fn() -> SystemTime + Send + Sync>;

/// The OAuth routes of one listener: the node's client auth, its token endpoint limits (one set for every listener
/// and the control port), the metadata document, and the listener's trusted proxies.
#[derive(Clone)]
pub struct OAuthRoutes {
    client_auth: Arc<ClientAuth>,
    limits: Arc<TokenEndpointLimits>,
    metadata: Arc<Value>,
    trusted_proxies: Arc<TrustedProxies>,
    now: WallClock,
}

impl OAuthRoutes {
    pub fn new(
        client_auth: Arc<ClientAuth>,
        limits: Arc<TokenEndpointLimits>,
        metadata: &AuthorizationServerMetadata,
        trusted_proxies: TrustedProxies,
        now: WallClock,
    ) -> Self {
        Self {
            client_auth,
            limits,
            metadata: Arc::new(metadata.document()),
            trusted_proxies: Arc::new(trusted_proxies),
            now,
        }
    }

    /// The token endpoint limits requests by the client address the peer and `X-Forwarded-For` give, so the router must be served with
    /// `into_make_service_with_connect_info::<SocketAddr>()`; without it every token request is a 500.
    pub fn into_router(self) -> Router {
        Router::new()
            .route(
                TOKEN_ENDPOINT_PATH,
                post(token).layer(DefaultBodyLimit::max(TOKEN_REQUEST_BODY_LIMIT)),
            )
            .route(AUTHORIZATION_SERVER_METADATA_PATH, get(metadata))
            .route(OPENID_CONFIGURATION_PATH, get(metadata))
            .route(JWKS_PATH, get(jwks))
            .with_state(self)
    }
}

async fn token(
    State(routes): State<OAuthRoutes>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let now = (routes.now)();
    let hops = forwarded_for(&headers).unwrap_or_default();
    let source = routes.trusted_proxies.client_address(peer.ip(), &hops);
    if let Err(limited) = routes.limits.admit_source(source, now) {
        return OAuthErrorResponse::from(&TokenEndpointError::from(limited)).into_response();
    }
    let request = body
        .map_err(|_unreadable| TokenFormError::UnreadableBody)
        .and_then(|body| parse_token_request(&headers, &body));
    let request = match request {
        Ok(request) => request,
        Err(malformed) => return OAuthErrorResponse::from(&malformed).into_response(),
    };
    match routes
        .client_auth
        .issue_token(&request, &routes.limits, now)
        .await
    {
        Ok(issued) => token_response(&issued),
        Err(refusal) => OAuthErrorResponse::from(&refusal).into_response(),
    }
}

async fn metadata(State(routes): State<OAuthRoutes>) -> Response {
    Json(routes.metadata.as_ref()).into_response()
}

async fn jwks(State(routes): State<OAuthRoutes>) -> Response {
    Json(routes.client_auth.jwks()).into_response()
}

#[cfg(test)]
#[path = "mod_test.rs"]
mod mod_test;
