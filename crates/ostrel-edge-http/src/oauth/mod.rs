//! The OAuth routes a listener with `serve_oauth` serves next to its API: the token endpoint, the
//! authorization server metadata under both well-known paths, and the JWKS of the signing keys.

mod forwarded_for;
mod response;
#[cfg(test)]
pub(crate) mod test_support;
mod token_form;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::body::Body;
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

use crate::body::{BodyRefusal, read_body};

use self::forwarded_for::forwarded_for;
use self::response::{OAuthErrorResponse, token_response};
use self::token_form::{TOKEN_REQUEST_BODY_LIMIT, TokenFormError, parse_token_request};

use ostrel_core::auth_failures::{AuthFailureReason, AuthFailures, AuthSurface};
use ostrel_core::waits::Wait;
use ostrel_core::wall_clock::WallClock;

/// The OAuth routes of one listener: the node's client auth, its token endpoint limits (one set for every listener
/// and the control port), the metadata document, and the listener's trusted proxies.
#[derive(Clone)]
pub struct OAuthRoutes {
    client_auth: Arc<ClientAuth>,
    limits: Arc<TokenEndpointLimits>,
    metadata: Arc<Value>,
    trusted_proxies: Arc<TrustedProxies>,
    now: WallClock,
    limited_at: WallClock,
    failures: AuthFailures,
    arrived_at: Option<Arc<str>>,
    body_read_timeout: Duration,
    body_read: Wait,
}

/// The longest a token request body may take to arrive unless the routes are told otherwise: the default of
/// `http.body_read_timeout`.
const DEFAULT_BODY_READ_TIMEOUT: Duration = Duration::from_mins(1);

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
            limited_at: Arc::clone(&now),
            now,
            failures: AuthFailures::default(),
            arrived_at: None,
            body_read_timeout: DEFAULT_BODY_READ_TIMEOUT,
            body_read: Wait::on_runtime(),
        }
    }

    /// These routes, counting each credential the token endpoint refuses into `failures`.
    #[must_use]
    pub fn counting(self, failures: AuthFailures) -> Self {
        Self { failures, ..self }
    }

    /// These routes, whose token request bodies have `timeout` to arrive as a whole, counted on `wait`.
    #[must_use]
    pub fn reading_bodies_within(self, timeout: Duration, wait: Wait) -> Self {
        Self {
            body_read_timeout: timeout,
            body_read: wait,
            ..self
        }
    }

    /// These routes, told the URL their token endpoint is served at, which a client assertion may name as its
    /// audience beside the configured token endpoint and issuer.
    #[must_use]
    pub fn arriving_at(self, token_endpoint_url: &str) -> Self {
        Self {
            arrived_at: Some(Arc::from(token_endpoint_url)),
            ..self
        }
    }

    /// These routes, whose limits are decided at the reading of `limited_at`, a clock that never steps back, instead
    /// of at the wall time the tokens are made of.
    #[must_use]
    pub fn limited_at(self, limited_at: WallClock) -> Self {
        Self { limited_at, ..self }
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
    body: Body,
) -> Response {
    let now = (routes.now)();
    let limited_at = (routes.limited_at)();
    let hops = forwarded_for(&headers).unwrap_or_default();
    let source = routes.trusted_proxies.client_address(peer.ip(), &hops);
    if let Err(limited) = routes.limits.admit_source(source, limited_at) {
        return OAuthErrorResponse::from(&TokenEndpointError::from(limited)).into_response();
    }
    let timeout = routes.body_read.sleep(routes.body_read_timeout);
    let request = match read_body(body, TOKEN_REQUEST_BODY_LIMIT, timeout).await {
        Ok(body) => parse_token_request(&headers, &body),
        Err(BodyRefusal::TooSlow) => Err(TokenFormError::BodyTooSlow),
        Err(BodyRefusal::OverTheLimit | BodyRefusal::Unreadable) => {
            Err(TokenFormError::UnreadableBody)
        }
    };
    let request = match request {
        Ok(request) => request,
        Err(malformed) => return OAuthErrorResponse::from(&malformed).into_response(),
    };
    match routes
        .client_auth
        .issue_token_on(
            &request,
            &routes.limits,
            now,
            limited_at,
            routes.arrived_at.as_deref(),
        )
        .await
    {
        Ok(issued) => token_response(&issued),
        Err(refusal) => {
            if let Some(reason) = AuthFailureReason::of_token_endpoint(&refusal) {
                routes.failures.refused(AuthSurface::Token, reason);
            }
            OAuthErrorResponse::from(&refusal).into_response()
        }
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
