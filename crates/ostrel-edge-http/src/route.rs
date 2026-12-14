//! What a request path names. The edge parses it itself: an op id contains `/`, and both cancel forms put
//! `:cancel` inside the last segment, which no path template can say.

use axum::http::Method;
use percent_encoding::percent_decode_str;

const OPS: &str = "/v1/ops/";
const CALLS: &str = "/v1/calls/";
const CANCEL_SUFFIX: &str = ":cancel";
const EVENTS_SUFFIX: &str = "/events";

/// What a path asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// Call the op, which is named as the text of an op id.
    Invoke { op: String },
    /// Cancel the call the caller's scope holds under a key, for the op.
    CancelByKey { op: String },
    /// Read where a call stands.
    Call { call_id: String },
    /// Cancel a call by its id.
    CancelCall { call_id: String },
    /// Follow a call as server-sent events.
    CallEvents { call_id: String },
}

/// Why a request names no route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RouteError {
    NotFound,
    /// The path names a route that does not take the method.
    MethodNotAllowed {
        allow: Method,
    },
}

impl Route {
    /// The one method the route takes.
    pub(crate) fn method(&self) -> Method {
        match self {
            Self::Invoke { .. } | Self::CancelByKey { .. } | Self::CancelCall { .. } => {
                Method::POST
            }
            Self::Call { .. } | Self::CallEvents { .. } => Method::GET,
        }
    }
}

/// The route of a request, from its method and its path as it was sent.
///
/// The path is percent-decoded once, whole, before it is read: an encoded `/` or `:` is the character it
/// stands for, so `Orders%2FCreate%3Acancel` and `Orders/Create:cancel` are one route. A second level of
/// encoding stays literal and names no op.
pub(crate) fn route_of(method: &Method, path: &str) -> Result<Route, RouteError> {
    let route = parse(path)?;
    if route.method() == *method {
        Ok(route)
    } else {
        Err(RouteError::MethodNotAllowed {
            allow: route.method(),
        })
    }
}

fn parse(path: &str) -> Result<Route, RouteError> {
    let decoded = percent_decode_str(path)
        .decode_utf8()
        .map_err(|_not_utf8| RouteError::NotFound)?;
    if let Some(op) = decoded.strip_prefix(OPS) {
        return match op.strip_suffix(CANCEL_SUFFIX) {
            Some(op) => named(op).map(|op| Route::CancelByKey { op }),
            None => named(op).map(|op| Route::Invoke { op }),
        };
    }
    if let Some(rest) = decoded.strip_prefix(CALLS) {
        if let Some(call_id) = rest.strip_suffix(CANCEL_SUFFIX) {
            return named(call_id).map(|call_id| Route::CancelCall { call_id });
        }
        if let Some(call_id) = rest.strip_suffix(EVENTS_SUFFIX) {
            return named(call_id).map(|call_id| Route::CallEvents { call_id });
        }
        return named(rest).map(|call_id| Route::Call { call_id });
    }
    Err(RouteError::NotFound)
}

/// A name the path carries, which is one a request can name: not empty, and not a path of its own.
fn named(name: &str) -> Result<String, RouteError> {
    if name.is_empty() || name.ends_with('/') {
        return Err(RouteError::NotFound);
    }
    Ok(name.to_owned())
}

#[cfg(test)]
#[path = "route_test.rs"]
mod route_test;
