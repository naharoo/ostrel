//! `GET /me`: who the bearer token is and what it may do.

use axum::Json;
use axum::response::{IntoResponse, Response};
use ostrel_auth::control::ControlRole;
use serde::Serialize;

use super::Caller;

#[derive(Serialize)]
struct Me {
    subject: String,
    role: &'static str,
    /// Every role the principal holds, the least privileged first.
    roles: Vec<&'static str>,
}

pub(super) fn me(caller: &Caller) -> Response {
    let principal = &caller.principal;
    Json(Me {
        subject: principal.subject.clone(),
        role: [ControlRole::Admin, ControlRole::Operator]
            .into_iter()
            .find(|held| principal.holds(*held))
            .unwrap_or(ControlRole::Viewer)
            .name(),
        roles: [
            ControlRole::Viewer,
            ControlRole::Operator,
            ControlRole::Admin,
        ]
        .into_iter()
        .filter(|held| principal.holds(*held))
        .map(ControlRole::name)
        .collect(),
    })
    .into_response()
}
