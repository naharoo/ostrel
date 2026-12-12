//! The request payload of a call: its size, its type and its validation rules.

use ostrel_config::ByteSize;
use ostrel_registry::schema_validation::{PayloadError, PayloadSchema};
use prost_reflect::DynamicMessage;

use crate::admission::rejection::Rejection;

/// How much of an item's rules the node checks before it takes the item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemChecks {
    /// The item decodes: the node needs its fields to judge the call, whatever the op says of validation.
    Decodes,
    /// The item decodes and breaks none of its message's validation rules.
    Validated,
}

/// The request of a call, decoded and checked against the op's rules.
pub fn validate_request(
    schema: &PayloadSchema,
    type_name: Option<&str>,
    payload: Option<&[u8]>,
    limit: ByteSize,
) -> Result<DynamicMessage, Rejection> {
    check_type_name(schema, type_name)?;
    let Some(payload) = payload else {
        return Err(Rejection::PayloadMissing);
    };
    schema.validate(payload, limit).map_err(Rejection::Payload)
}

/// The header payload of a call whose caller sends items, which is item 1 of what it sends and which a header
/// may leave out: an empty message stands in for the item that is not there.
pub fn validate_first_item(
    schema: &PayloadSchema,
    type_name: Option<&str>,
    payload: Option<&[u8]>,
    limit: ByteSize,
    checks: ItemChecks,
) -> Result<DynamicMessage, Rejection> {
    check_type_name(schema, type_name)?;
    let Some(payload) = payload else {
        return Ok(DynamicMessage::new(schema.message().clone()));
    };
    match checks {
        ItemChecks::Validated => schema.validate(payload, limit).map_err(Rejection::Payload),
        ItemChecks::Decodes => {
            let size = u64::try_from(payload.len()).unwrap_or(u64::MAX);
            if size > limit.bytes() {
                return Err(Rejection::Payload(PayloadError::TooLarge { size, limit }));
            }
            DynamicMessage::decode(schema.message().clone(), payload)
                .map_err(|error| Rejection::Payload(PayloadError::Undecodable(error)))
        }
    }
}

fn check_type_name(schema: &PayloadSchema, type_name: Option<&str>) -> Result<(), Rejection> {
    let expected = schema.message().full_name();
    match type_name {
        Some(found) if found != expected => {
            Err(Rejection::Payload(PayloadError::MessageTypeMismatch {
                expected: expected.to_owned(),
                found: found.to_owned(),
            }))
        }
        Some(_) | None => Ok(()),
    }
}

#[cfg(test)]
#[path = "request_payload_test.rs"]
mod request_payload_test;
