//! The JSON body of a write's command: an object whose members the route names, read once and checked the same
//! way by every write.

use axum::body::Body;
use ostrel_core::operator_cancel::{CancelReason, CancelReasonError};
use serde_json::{Map, Value};

const MAX_BODY_BYTES: usize = 64 * 1024;

/// The members of the JSON object a body carries, when only `allowed` ones are named.
pub(super) async fn object(body: Body, allowed: &[&str]) -> Result<Map<String, Value>, String> {
    let bytes = axum::body::to_bytes(body, MAX_BODY_BYTES)
        .await
        .map_err(|_error| "the request body could not be read".to_owned())?;
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|error| format!("the request body is not valid JSON: {error}"))?;
    let Value::Object(object) = value else {
        return Err("the request body is not valid JSON: it is not an object".to_owned());
    };
    if let Some(field) = object
        .keys()
        .find(|field| !allowed.contains(&field.as_str()))
    {
        return Err(format!("the request has an unknown field `{field}`"));
    }
    Ok(object)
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
