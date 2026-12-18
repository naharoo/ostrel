//! `GET /api/v1/login`: what the CLI needs to log a person in, served to anyone.

use axum::Json;
use axum::Router;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use serde::Serialize;

use super::method_not_allowed;
use super::response::{NOT_FOUND, ProblemResponse};

const LOGIN_PATH: &str = "/api/v1/login";

/// The public OIDC client the CLI logs in with. A public client has no secret, so nothing else exists to
/// leave.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginDiscovery {
    pub issuer: String,
    pub client_id: String,
    pub scopes: Vec<String>,
    /// What the issuer takes as an `audience` request parameter; absent where there is none to send.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audience: Option<String>,
}

/// The discovery route: it asks for no token and is not audited, since it answers static configuration.
/// A node that configures no CLI login answers a not-found problem.
pub fn login_route(discovery: Option<LoginDiscovery>) -> Router {
    Router::new()
        .route(
            LOGIN_PATH,
            get(move || {
                let answer = match &discovery {
                    Some(discovery) => Json(discovery).into_response(),
                    None => no_login(),
                };
                std::future::ready(answer)
            }),
        )
        .method_not_allowed_fallback(method_not_allowed)
}

fn no_login() -> Response {
    ProblemResponse::new(
        NOT_FOUND,
        "Not found",
        StatusCode::NOT_FOUND,
        "this control plane configures no `auth.control.cli`: use `OSTREL_TOKEN`".to_owned(),
    )
    .into_response()
}

#[cfg(test)]
#[path = "login_test.rs"]
mod login_test;
