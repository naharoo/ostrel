//! The request payload of a call: its size, its type and its validation rules.

use ostrel_config::ByteSize;
use ostrel_registry::schema_validation::{PayloadError, PayloadSchema};
use prost_reflect::DynamicMessage;

use crate::admission::rejection::Rejection;

/// The request of a call, decoded and checked against the op's rules.
pub fn validate_request(
    schema: &PayloadSchema,
    type_name: Option<&str>,
    payload: Option<&[u8]>,
    limit: ByteSize,
) -> Result<DynamicMessage, Rejection> {
    let expected = schema.message().full_name();
    if let Some(type_name) = type_name
        && type_name != expected
    {
        return Err(Rejection::Payload(PayloadError::MessageTypeMismatch {
            expected: expected.to_owned(),
            found: type_name.to_owned(),
        }));
    }
    let Some(payload) = payload else {
        return Err(Rejection::PayloadMissing);
    };
    schema.validate(payload, limit).map_err(Rejection::Payload)
}

#[cfg(test)]
#[path = "request_payload_test.rs"]
mod request_payload_test;
