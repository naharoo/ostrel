//! JSON and protobuf, each into the other, by the descriptors of one revision.

use ostrel_gateway_proto::ostrel::JsonUnknownFields;
use prost::Message as _;
use prost_reflect::{
    DeserializeOptions, DynamicMessage, FieldDescriptor, Kind, MessageDescriptor, SerializeOptions,
};

/// How deep the JSON of a request may nest, which is far below the recursion limit of the JSON reader so that
/// a body of nothing but opening brackets is refused instead of reaching it.
pub(crate) const MAX_JSON_DEPTH: usize = 64;

/// Why a body is not the JSON of a message.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TranscodeError {
    #[error("the JSON nests deeper than {limit} levels")]
    TooDeep { limit: usize },
    #[error("the JSON nests deeper than the message can hold")]
    TooDeepToHold,
    #[error("the body is not the JSON of the message: {0}")]
    Invalid(String),
    #[error("the JSON names fields the message does not have: {}", .0.join(", "))]
    UnknownFields(Vec<String>),
}

/// What an empty body reads as, so that a call with no body is the same call in JSON as it is in protobuf.
const EMPTY_MESSAGE: &[u8] = b"{}";

/// The decoder's own refusal of a message nested past its recursion limit, which a `Struct` reaches in half
/// the levels of JSON that the bracket scan allows.
const DECODER_RECURSION_LIMIT: &str = "recursion limit reached";

/// The protobuf encoding of the message the `json` body spells, under the op's policy for the keys it does not
/// know. An empty body spells the empty message.
pub(crate) fn json_to_protobuf(
    message: &MessageDescriptor,
    json: &[u8],
    unknown_fields: JsonUnknownFields,
) -> Result<Vec<u8>, TranscodeError> {
    let json = if json.is_empty() { EMPTY_MESSAGE } else { json };
    check_depth(json)?;
    if unknown_fields != JsonUnknownFields::Ignore {
        let document: serde_json::Value = serde_json::from_slice(json)
            .map_err(|error| TranscodeError::Invalid(error.to_string()))?;
        let mut unknown = Vec::new();
        collect_unknown(message, &document, "", &mut unknown);
        if !unknown.is_empty() {
            return Err(TranscodeError::UnknownFields(unknown));
        }
    }
    let mut reader = serde_json::Deserializer::from_slice(json);
    let options =
        DeserializeOptions::new().deny_unknown_fields(unknown_fields != JsonUnknownFields::Ignore);
    let decoded = DynamicMessage::deserialize_with_options(message.clone(), &mut reader, &options)
        .map_err(|error| {
            let detail = error.to_string();
            if detail.contains(DECODER_RECURSION_LIMIT) {
                TranscodeError::TooDeepToHold
            } else {
                TranscodeError::Invalid(detail)
            }
        })?;
    reader
        .end()
        .map_err(|error| TranscodeError::Invalid(error.to_string()))?;
    Ok(decoded.encode_to_vec())
}

/// The canonical JSON of the message `protobuf` encodes. A field the revision does not know is left out, and
/// every field it knows is written, so a caller reads the same keys whatever the values are.
pub(crate) fn protobuf_to_json(
    message: &MessageDescriptor,
    protobuf: &[u8],
) -> Result<Vec<u8>, TranscodeError> {
    let decoded = DynamicMessage::decode(message.clone(), protobuf)
        .map_err(|error| TranscodeError::Invalid(error.to_string()))?;
    let mut writer = serde_json::Serializer::new(Vec::new());
    let options = SerializeOptions::new().skip_default_fields(false);
    decoded
        .serialize_with_options(&mut writer, &options)
        .map_err(|error| TranscodeError::Invalid(error.to_string()))?;
    Ok(writer.into_inner())
}

/// Refuses a document that nests deeper than [`MAX_JSON_DEPTH`], reading its brackets without building anything
/// so that no document can cost more than its length.
fn check_depth(json: &[u8]) -> Result<(), TranscodeError> {
    let mut depth = 0_usize;
    let mut in_string = false;
    let mut escaped = false;
    for byte in json {
        if in_string {
            match (escaped, byte) {
                (true, _) => escaped = false,
                (false, b'\\') => escaped = true,
                (false, b'"') => in_string = false,
                (false, _) => {}
            }
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'{' | b'[' => {
                depth += 1;
                if depth > MAX_JSON_DEPTH {
                    return Err(TranscodeError::TooDeep {
                        limit: MAX_JSON_DEPTH,
                    });
                }
            }
            b'}' | b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    Ok(())
}

/// The paths of the keys of `value` that `message` has no field for, in document order. A message of a
/// well-known type reads its JSON by rules of its own, which the reader judges; so does the name of an enum
/// value, which the reader refuses wherever the policy does not ignore unknown fields.
fn collect_unknown(
    message: &MessageDescriptor,
    value: &serde_json::Value,
    path: &str,
    unknown: &mut Vec<String>,
) {
    if message.full_name().starts_with(WELL_KNOWN_PACKAGE) {
        return;
    }
    let serde_json::Value::Object(entries) = value else {
        return;
    };
    for (key, entry) in entries {
        let here = if path.is_empty() {
            key.clone()
        } else {
            format!("{path}.{key}")
        };
        let Some(field) = message
            .get_field_by_json_name(key)
            .or_else(|| message.get_field_by_name(key))
        else {
            unknown.push(here);
            continue;
        };
        collect_unknown_in_field(&field, entry, &here, unknown);
    }
}

fn collect_unknown_in_field(
    field: &FieldDescriptor,
    entry: &serde_json::Value,
    path: &str,
    unknown: &mut Vec<String>,
) {
    if field.is_map() {
        let (Kind::Message(entry_type), serde_json::Value::Object(members)) = (field.kind(), entry)
        else {
            return;
        };
        let Kind::Message(value_type) = entry_type.map_entry_value_field().kind() else {
            return;
        };
        for (key, member) in members {
            collect_unknown(&value_type, member, &format!("{path}.{key}"), unknown);
        }
    } else if field.is_list() {
        let (Kind::Message(element_type), serde_json::Value::Array(elements)) =
            (field.kind(), entry)
        else {
            return;
        };
        for (index, element) in elements.iter().enumerate() {
            collect_unknown(&element_type, element, &format!("{path}[{index}]"), unknown);
        }
    } else if let Kind::Message(field_type) = field.kind() {
        collect_unknown(&field_type, entry, path, unknown);
    }
}

const WELL_KNOWN_PACKAGE: &str = "google.protobuf.";

#[cfg(test)]
#[path = "json_transcoding_test.rs"]
mod json_transcoding_test;
