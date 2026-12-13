//! The one home of how an outcome is told to an HTTP caller: its status, its problem document and the headers
//! that name it. A rejection is told as the outcome it ends the call with, so no refusal has a mapping of its own.

use axum::http::StatusCode;
use axum::response::Response;
use ostrel_proto::ostrel::gateway::v1::Outcome;

/// What a problem document carries besides the outcome, which only the party that read the call can supply.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProblemExtras {
    /// The payload of a declared error, as JSON of its message type.
    pub app_error_payload: Option<serde_json::Value>,
    /// The outcome and result of each branch of a Broadcast that ended `INCOMPLETE`.
    pub branches: Option<serde_json::Value>,
}

/// The status an outcome is answered with; none for the outcome that never answers a request.
pub fn status_of(outcome: &Outcome) -> Option<StatusCode> {
    let _ = outcome;
    Some(StatusCode::INTERNAL_SERVER_ERROR)
}

/// The problem response of an outcome that is not `OK`: RFC 9457 `application/problem+json`, with the headers
/// that name the outcome.
pub fn problem(outcome: &Outcome, extras: &ProblemExtras) -> Response {
    let _ = (outcome, extras);
    Response::default()
}

#[cfg(test)]
#[path = "status_test.rs"]
mod status_test;
