//! JSON and protobuf, each into the other, by the descriptors of one revision.

use ostrel_proto::ostrel::JsonUnknownFields;
use prost_reflect::MessageDescriptor;

/// How deep the JSON of a request may nest, which is far below the recursion limit of the JSON reader so that
/// a body of nothing but opening brackets is refused instead of reaching it.
pub const MAX_JSON_DEPTH: usize = 64;

/// Why a body is not the JSON of a message.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TranscodeError {
    #[error("the JSON nests deeper than {limit} levels")]
    TooDeep { limit: usize },
    #[error("the body is not the JSON of the message: {0}")]
    Invalid(String),
    #[error("the JSON names fields the message does not have: {}", .0.join(", "))]
    UnknownFields(Vec<String>),
}

/// The protobuf encoding of the message the `json` body spells, under the op's policy for the keys it does not
/// know.
pub fn json_to_protobuf(
    message: &MessageDescriptor,
    json: &[u8],
    unknown_fields: JsonUnknownFields,
) -> Result<Vec<u8>, TranscodeError> {
    let _ = (message, json, unknown_fields);
    Err(TranscodeError::Invalid(String::new()))
}

/// The canonical JSON of the message `protobuf` encodes.
pub fn protobuf_to_json(
    message: &MessageDescriptor,
    protobuf: &[u8],
) -> Result<Vec<u8>, TranscodeError> {
    let _ = (message, protobuf);
    Err(TranscodeError::Invalid(String::new()))
}

#[cfg(test)]
#[path = "json_transcoding_test.rs"]
mod json_transcoding_test;
