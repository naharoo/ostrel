//! Cross-origin requests from browsers. The edge never allows credentials: the data plane has no cookies, and a
//! user token in `Authorization` needs only the header to be allowed.

use std::time::Duration;

use axum::body::Body;
use axum::http::header::{
    ACCESS_CONTROL_ALLOW_HEADERS, ACCESS_CONTROL_ALLOW_METHODS, ACCESS_CONTROL_ALLOW_ORIGIN,
    ACCESS_CONTROL_EXPOSE_HEADERS, ACCESS_CONTROL_MAX_AGE, ACCESS_CONTROL_REQUEST_HEADERS,
    ACCESS_CONTROL_REQUEST_METHOD, ORIGIN, VARY,
};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::Response;
use ostrel_config::CorsConfig;

/// The request headers a browser may send to the edge whatever the metadata prefixes are.
const FIXED_REQUEST_HEADERS: [&str; 13] = [
    "authorization",
    "content-type",
    "accept",
    "idempotency-key",
    "ostrel-timeout",
    "ostrel-wait-for-responder",
    "ostrel-max-attempts",
    "ostrel-target-group",
    "ostrel-on-behalf-of",
    "prefer",
    "traceparent",
    "tracestate",
    "baggage",
];

/// The response headers a browser may read, which `Location` needs for the 202 flow to be usable at all.
const EXPOSED_RESPONSE_HEADERS: &str = "Ostrel-Call-Id, Ostrel-Outcome, Ostrel-Attempts, Location, Retry-After, RateLimit, RateLimit-Policy, Deprecation, Preference-Applied";

const ANY_ORIGIN: &str = "*";

/// The cross-origin rules of one listener.
#[derive(Debug, Clone)]
pub struct Cors {
    allowed_origins: Vec<String>,
    max_age: Option<Duration>,
    allowed_prefixes: Vec<String>,
}

impl Cors {
    pub fn new(config: &CorsConfig, allowed_prefixes: &[String]) -> Self {
        Self {
            allowed_origins: config.allowed_origins.clone(),
            max_age: config.max_age.map(Duration::from),
            allowed_prefixes: allowed_prefixes.to_vec(),
        }
    }

    /// The answer to a preflight request, which a browser sends without credentials and which therefore never
    /// reaches authentication; none for a request that is not a preflight.
    pub(crate) fn preflight(&self, method: &Method, headers: &HeaderMap) -> Option<Response> {
        if method != Method::OPTIONS
            || !headers.contains_key(ORIGIN)
            || !headers.contains_key(ACCESS_CONTROL_REQUEST_METHOD)
        {
            return None;
        }
        let mut response = Response::new(Body::empty());
        *response.status_mut() = StatusCode::NO_CONTENT;
        let answered = response.headers_mut();
        answered.insert(
            VARY,
            HeaderValue::from_static("Origin, Access-Control-Request-Headers"),
        );
        let Some(origin) = self.allowed_origin(headers) else {
            return Some(response);
        };
        answered.insert(ACCESS_CONTROL_ALLOW_ORIGIN, origin);
        answered.insert(
            ACCESS_CONTROL_ALLOW_METHODS,
            HeaderValue::from_static("GET, POST, OPTIONS"),
        );
        if let Some(allowed) = self.allowed_request_headers(headers)
            && let Ok(allowed) = HeaderValue::from_str(&allowed)
        {
            answered.insert(ACCESS_CONTROL_ALLOW_HEADERS, allowed);
        }
        if let Some(max_age) = self.max_age {
            answered.insert(ACCESS_CONTROL_MAX_AGE, HeaderValue::from(max_age.as_secs()));
        }
        Some(response)
    }

    /// Marks the response to a request as the cross-origin rules say: every response varies by origin, and one
    /// to an allowed origin says so and names the headers a browser may read.
    pub(crate) fn decorate(&self, request: &HeaderMap, response: &mut Response) {
        let headers = response.headers_mut();
        headers.append(VARY, HeaderValue::from_static("Origin"));
        if let Some(origin) = self.allowed_origin(request) {
            headers.insert(ACCESS_CONTROL_ALLOW_ORIGIN, origin);
            headers.insert(
                ACCESS_CONTROL_EXPOSE_HEADERS,
                HeaderValue::from_static(EXPOSED_RESPONSE_HEADERS),
            );
        }
    }

    /// The value of `Access-Control-Allow-Origin` for the request's origin, if the listener allows it.
    fn allowed_origin(&self, request: &HeaderMap) -> Option<HeaderValue> {
        if self
            .allowed_origins
            .iter()
            .any(|origin| origin == ANY_ORIGIN)
        {
            return Some(HeaderValue::from_static(ANY_ORIGIN));
        }
        let origin = request.get(ORIGIN)?;
        let text = origin.to_str().ok()?;
        self.allowed_origins
            .iter()
            .any(|allowed| allowed == text)
            .then(|| origin.clone())
    }

    /// The headers the preflight asks to send that a request may carry, as it listed them. CORS has no wildcard
    /// for a prefix, so each header is checked here.
    fn allowed_request_headers(&self, request: &HeaderMap) -> Option<String> {
        let asked = request.get(ACCESS_CONTROL_REQUEST_HEADERS)?.to_str().ok()?;
        let mut allowed: Vec<String> = Vec::new();
        for name in asked
            .split(',')
            .map(|name| name.trim().to_ascii_lowercase())
        {
            let permitted = FIXED_REQUEST_HEADERS.contains(&name.as_str())
                || self
                    .allowed_prefixes
                    .iter()
                    .any(|prefix| name.starts_with(prefix.as_str()));
            if permitted && !name.is_empty() && !allowed.contains(&name) {
                allowed.push(name);
            }
        }
        (!allowed.is_empty()).then(|| allowed.join(", "))
    }
}

#[cfg(test)]
#[path = "cors_test.rs"]
mod cors_test;
