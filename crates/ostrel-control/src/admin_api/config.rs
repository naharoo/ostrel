//! `GET /config`: the effective config with its secrets as references, and the hash of it.

use axum::http::header::CONTENT_TYPE;
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};

use super::AdminApiState;
use super::response;

/// The answer is the canonical document verbatim under `config`, so that what the hash is of is what is served.
pub(super) async fn config(state: &AdminApiState) -> Response {
    match state.reads.config.read(()).await {
        Ok(canonical) => {
            let mut body = br#"{"config":"#.to_vec();
            body.extend_from_slice(canonical.bytes());
            body.extend_from_slice(br#","hash":""#);
            body.extend_from_slice(canonical.hash().as_bytes());
            body.extend_from_slice(br#""}"#);
            let mut response = (StatusCode::OK, body).into_response();
            response
                .headers_mut()
                .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
            response
        }
        Err(error) => response::read_problem(&error).into_response(),
    }
}

#[cfg(test)]
#[path = "config_test.rs"]
pub(crate) mod config_test;
