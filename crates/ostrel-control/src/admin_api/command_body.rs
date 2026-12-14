//! The JSON body of a write's command: an object whose members the route names, read once and checked the same
//! way by every write.

use axum::body::Body;
use axum::http::HeaderValue;
use axum::response::{IntoResponse, Response};
use ostrel_core::operator_cancel::{CancelReason, CancelReasonError};
use serde_json::{Map, Value};

use super::response;

const MAX_BODY_BYTES: usize = 64 * 1024;
const JSON: &str = "application/json";

/// Why the body of a write's command was refused.
pub(super) enum BodyError {
    /// The body is not sent as JSON.
    UnsupportedMediaType(String),
    /// The body is larger than the Admin API reads.
    TooLarge(String),
    /// The body is not what the route reads.
    Invalid(String),
}

impl BodyError {
    pub(super) fn detail(&self) -> &str {
        match self {
            Self::UnsupportedMediaType(detail) | Self::TooLarge(detail) | Self::Invalid(detail) => {
                detail
            }
        }
    }

    pub(super) fn answer(&self) -> Response {
        let detail = self.detail().to_owned();
        match self {
            Self::UnsupportedMediaType(_) => response::unsupported_media_type(detail),
            Self::TooLarge(_) => response::payload_too_large(detail),
            Self::Invalid(_) => response::bad_request(detail),
        }
        .into_response()
    }
}

impl From<String> for BodyError {
    fn from(detail: String) -> Self {
        Self::Invalid(detail)
    }
}

/// The members of the JSON object a body carries, when only `allowed` ones are named and the request says it is
/// JSON.
pub(super) async fn object(
    body: Body,
    content_type: Option<&HeaderValue>,
    allowed: &[&str],
) -> Result<Map<String, Value>, BodyError> {
    let is_json = content_type
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|media| media.trim().eq_ignore_ascii_case(JSON));
    if !is_json {
        return Err(BodyError::UnsupportedMediaType(format!(
            "the request body must be sent as {JSON}"
        )));
    }
    let bytes = axum::body::to_bytes(body, MAX_BODY_BYTES)
        .await
        .map_err(|error| {
            if exceeded_the_limit(&error) {
                BodyError::TooLarge(format!(
                    "the request body is larger than {MAX_BODY_BYTES} bytes"
                ))
            } else {
                BodyError::Invalid("the request body could not be read".to_owned())
            }
        })?;
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|error| format!("the request body is not valid JSON: {error}"))?;
    let Value::Object(object) = value else {
        return Err("the request body is not valid JSON: it is not an object"
            .to_owned()
            .into());
    };
    if let Some(field) = object
        .keys()
        .find(|field| !allowed.contains(&field.as_str()))
    {
        return Err(format!("the request has an unknown field `{field}`").into());
    }
    Ok(object)
}

/// Whether the failure to read a body is the limit being exceeded, which the body type reports by its text.
fn exceeded_the_limit(error: &axum::Error) -> bool {
    let mut cause: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(error) = cause {
        if error.to_string().contains("length limit exceeded") {
            return true;
        }
        cause = error.source();
    }
    false
}

/// The text of a member that may be absent; it is refused when it is not text or is empty.
pub(super) fn optional_text<'a>(
    object: &'a Map<String, Value>,
    field: &str,
) -> Result<Option<&'a str>, String> {
    match object.get(field) {
        None => Ok(None),
        Some(Value::String(text)) if text.is_empty() => {
            Err(format!("the request's `{field}` is empty"))
        }
        Some(Value::String(text)) => Ok(Some(text)),
        Some(_) => Err(format!("the request's `{field}` is not a string")),
    }
}

/// The cancel reason the body carries.
pub(super) fn reason(object: &Map<String, Value>) -> Result<CancelReason, String> {
    let reason = match object.get("reason") {
        Some(Value::String(reason)) => reason.clone(),
        Some(_) => return Err("the request's `reason` is not a string".to_owned()),
        None => return Err("the request names no `reason`".to_owned()),
    };
    CancelReason::try_from(reason).map_err(|error| match error {
        CancelReasonError::TooLong { characters } => format!(
            "the request's `reason` has {characters} characters, more than {}",
            CancelReason::MAX_CHARACTERS
        ),
    })
}
