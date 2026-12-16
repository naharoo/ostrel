use std::time::Duration;

use axum::Json;
use axum::http::header::{CACHE_CONTROL, PRAGMA, RETRY_AFTER, WWW_AUTHENTICATE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use ostrel_auth::client::{IssuedAccessToken, OAuthError, TokenEndpointError};
use serde_json::{Map, Value, json};

use super::token_form::TokenFormError;

const NO_STORE: HeaderValue = HeaderValue::from_static("no-store");
const NO_CACHE: HeaderValue = HeaderValue::from_static("no-cache");
const BASIC_CHALLENGE: HeaderValue = HeaderValue::from_static(r#"Basic realm="ostrel""#);
const BEARER_TOKEN_TYPE: &str = "Bearer";

/// An RFC 6749 error response of the token endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct OAuthErrorResponse {
    pub(super) error: OAuthError,
    /// Set only for malformed requests: a description of a refused credential would help guessing.
    pub(super) description: Option<String>,
    pub(super) retry_after: Option<Duration>,
}

impl From<&TokenEndpointError> for OAuthErrorResponse {
    fn from(refusal: &TokenEndpointError) -> Self {
        let description = match refusal {
            TokenEndpointError::Request(malformed) => Some(malformed.to_string()),
            TokenEndpointError::Client(_)
            | TokenEndpointError::Federation(_)
            | TokenEndpointError::PrivateKeyJwt(_)
            | TokenEndpointError::Issue(_)
            | TokenEndpointError::RateLimited(_) => None,
        };
        Self {
            error: refusal.oauth_error(),
            description,
            retry_after: refusal.retry_after(),
        }
    }
}

impl From<&TokenFormError> for OAuthErrorResponse {
    fn from(malformed: &TokenFormError) -> Self {
        Self {
            error: malformed.oauth_error(),
            description: Some(malformed.to_string()),
            retry_after: None,
        }
    }
}

pub(super) fn status_of(error: OAuthError) -> StatusCode {
    match error {
        OAuthError::InvalidRequest
        | OAuthError::UnsupportedGrantType
        | OAuthError::InvalidScope => StatusCode::BAD_REQUEST,
        OAuthError::InvalidClient => StatusCode::UNAUTHORIZED,
        OAuthError::ServerError => StatusCode::INTERNAL_SERVER_ERROR,
        OAuthError::TemporarilyUnavailable => StatusCode::TOO_MANY_REQUESTS,
    }
}

impl IntoResponse for OAuthErrorResponse {
    fn into_response(self) -> Response {
        let mut body = Map::new();
        body.insert("error".to_owned(), self.error.code().into());
        if let Some(description) = self.description {
            body.insert("error_description".to_owned(), description.into());
        }
        let status = status_of(self.error);
        let mut response = uncached_json(status, &Value::Object(body));
        let headers = response.headers_mut();
        if status == StatusCode::UNAUTHORIZED {
            headers.insert(WWW_AUTHENTICATE, BASIC_CHALLENGE);
        }
        if let Some(retry_after) = self.retry_after {
            headers.insert(RETRY_AFTER, whole_seconds_rounded_up(retry_after).into());
        }
        response
    }
}

/// The RFC 6749 successful response: a bearer token and its lifetime in seconds.
pub(super) fn token_response(issued: &IssuedAccessToken) -> Response {
    uncached_json(
        StatusCode::OK,
        &json!({
            "access_token": issued.token.expose(),
            "token_type": BEARER_TOKEN_TYPE,
            "expires_in": issued.expires_in.as_secs(),
        }),
    )
}

fn uncached_json(status: StatusCode, body: &Value) -> Response {
    let mut response = (status, Json(body)).into_response();
    let headers = response.headers_mut();
    headers.insert(CACHE_CONTROL, NO_STORE);
    headers.insert(PRAGMA, NO_CACHE);
    response
}

fn whole_seconds_rounded_up(duration: Duration) -> u64 {
    if duration.subsec_nanos() == 0 {
        duration.as_secs()
    } else {
        duration.as_secs().saturating_add(1)
    }
}

#[cfg(test)]
#[path = "response_test.rs"]
mod response_test;
