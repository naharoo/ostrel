//! `GET /me`: who the bearer token is and what it may do.

use axum::Json;
use axum::response::{IntoResponse, Response};
use ostrel_auth::control::ControlRole;
use serde::Serialize;

use super::Caller;

/// The role `/me` needs: any principal that holds a role may ask who it is.
pub(super) const ME_ROLE: ControlRole = ControlRole::Viewer;

#[derive(Serialize)]
struct Me {
    subject: String,
    role: &'static str,
    /// Every role the principal holds, the least privileged first.
    roles: Vec<&'static str>,
}

/// What `/me` reports is at least `proven`, the role the route's gate proved the principal holds, and the
/// highest role above it the principal holds.
pub(super) fn me(caller: &Caller, proven: ControlRole) -> Response {
    let principal = &caller.principal;
    Json(Me {
        subject: principal.subject.clone(),
        role: [ControlRole::Admin, ControlRole::Operator]
            .into_iter()
            .find(|held| principal.holds(*held))
            .unwrap_or(proven)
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
