//! The idempotency key of a call: where it comes from, what it may be and how it is written.

use std::borrow::Cow;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ostrel_gateway_proto::ostrel::Delivery;
use ostrel_registry::op_policy::IdempotencyKeySource;
use prost_reflect::{DynamicMessage, FieldDescriptor, Kind, ReflectMessage as _, Value};

/// The longest a key may be once it is written, in bytes.
pub const MAX_KEY_BYTES: usize = ostrel_gateway_proto::frame_bounds::MAX_IDEMPOTENCY_KEY_BYTES;

/// A key as the Backend names a Dedup Record by it: between one and [`MAX_KEY_BYTES`] bytes of printable text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdempotencyKey(String);

/// Why a call has no usable idempotency key.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KeyError {
    #[error("the idempotency key is empty")]
    Empty,
    #[error(
        "the idempotency key is {bytes} bytes, over the limit of {} bytes",
        MAX_KEY_BYTES
    )]
    TooLong { bytes: usize },
    #[error("the idempotency key holds a character that does not print")]
    NotPrintable,
    #[error("the idempotency key field {path} is missing or empty")]
    FieldMissing { path: String },
    #[error("an AT_LEAST_ONCE op needs the idempotency key in the header of the call")]
    HeaderMissing,
}

impl IdempotencyKey {
    /// The key `text` writes. A character prints unless it is a control character, a line or paragraph
    /// separator or a bidirectional control, so a space and a letter of any script do.
    pub fn parse(text: &str) -> Result<Self, KeyError> {
        if text.is_empty() {
            return Err(KeyError::Empty);
        }
        if text.len() > MAX_KEY_BYTES {
            return Err(KeyError::TooLong { bytes: text.len() });
        }
        if text.chars().any(does_not_print) {
            return Err(KeyError::NotPrintable);
        }
        Ok(Self(text.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn does_not_print(character: char) -> bool {
    character.is_control()
        || matches!(
            character,
            '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
        )
}

/// The key a call claims, or none when it claims none.
///
/// An op that reads its key from a field of the request takes it from the decoded request, whatever key the
/// caller sent beside it, and a call whose field is missing or empty has no key to claim, which is an error.
/// An op that reads it from the header takes the key the caller sent; a caller that sent none claims none.
pub fn key_of_call(
    source: &IdempotencyKeySource,
    request: &DynamicMessage,
    header_key: Option<&str>,
) -> Result<Option<IdempotencyKey>, KeyError> {
    match source {
        IdempotencyKeySource::Field(path) => {
            if header_key.is_some() {
                tracing::debug!(
                    path,
                    "a key the caller sent is ignored: the op reads its key from a field of the request"
                );
            }
            field_key(request, path).map(Some)
        }
        IdempotencyKeySource::Header => header_key.map(IdempotencyKey::parse).transpose(),
    }
}

/// The key a call of `delivery` claims, given the key it carries: an at-least-once call may be delivered more
/// than once, so one whose key comes from the header cannot go without it.
pub fn require_key(
    delivery: Delivery,
    source: &IdempotencyKeySource,
    key: Option<IdempotencyKey>,
) -> Result<Option<IdempotencyKey>, KeyError> {
    match (delivery, source, key) {
        (Delivery::AtLeastOnce, IdempotencyKeySource::Header, None) => Err(KeyError::HeaderMissing),
        (_delivery, _source, key) => Ok(key),
    }
}

/// The key the field at the dotted `path` holds: a string as it is, bytes in base64url without padding and
/// an integer in decimal. A field of an absent message is missing, and so is an integer field that has
/// explicit presence and is not set; an integer field without it is a key whatever its value.
fn field_key(request: &DynamicMessage, path: &str) -> Result<IdempotencyKey, KeyError> {
    let missing = || KeyError::FieldMissing {
        path: path.to_owned(),
    };
    let (parents, last) = path.rsplit_once('.').unwrap_or(("", path));
    let mut message = request;
    for segment in parents.split('.').filter(|segment| !segment.is_empty()) {
        let field = message
            .descriptor()
            .get_field_by_name(segment)
            .ok_or_else(missing)?;
        let Cow::Borrowed(value) = message.get_field(&field) else {
            return Err(missing());
        };
        message = value.as_message().ok_or_else(missing)?;
    }
    let field = message
        .descriptor()
        .get_field_by_name(last)
        .ok_or_else(missing)?;
    let value = message.get_field(&field);
    let text = match (field.kind(), value.as_ref()) {
        (Kind::String, Value::String(text)) => text.clone(),
        (Kind::Bytes, Value::Bytes(bytes)) => URL_SAFE_NO_PAD.encode(bytes),
        (_integer, Value::I32(number)) if integer_is_set(message, &field) => number.to_string(),
        (_integer, Value::I64(number)) if integer_is_set(message, &field) => number.to_string(),
        (_integer, Value::U32(number)) if integer_is_set(message, &field) => number.to_string(),
        (_integer, Value::U64(number)) if integer_is_set(message, &field) => number.to_string(),
        _other => return Err(missing()),
    };
    if text.is_empty() {
        return Err(missing());
    }
    IdempotencyKey::parse(&text)
}

fn integer_is_set(message: &DynamicMessage, field: &FieldDescriptor) -> bool {
    !field.supports_presence() || message.has_field(field)
}

#[cfg(test)]
#[path = "idempotency_key_test.rs"]
mod idempotency_key_test;
