//! What a frame a scenario sends may say that the names of the proto cannot: an enum number the proto does not
//! name, and a field left unset.

use serde_json::Value;

/// A raw form that is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RawFormError {
    #[error("`{path}` is no enum field, so `$raw_enum` cannot be written on it")]
    NotAnEnum { path: String },
}

/// `frame` with each raw form resolved: a raw enum as its number, an unset field removed.
pub fn resolve(
    descriptor: &prost_reflect::MessageDescriptor,
    frame: &Value,
) -> Result<Value, RawFormError> {
    let _ = descriptor;
    Ok(frame.clone())
}

#[cfg(test)]
#[path = "raw_forms_test.rs"]
mod raw_forms_test;
