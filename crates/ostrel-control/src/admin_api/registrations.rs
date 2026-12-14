//! `GET /registrations`: the live registrations of Responders.

use axum::http::Uri;
use axum::response::{IntoResponse, Response};

use super::AdminApiState;
use super::response;

pub(super) async fn registrations(_state: &AdminApiState, _uri: &Uri) -> Response {
    response::missing("not built").into_response()
}
