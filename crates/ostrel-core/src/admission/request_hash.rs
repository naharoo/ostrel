//! The hash of a call's request that tells a duplicate from another request under the same key.

use prost::encoding::{WireType, encode_key, encode_varint};
use prost_reflect::{DynamicMessage, FieldDescriptor, Kind, MapKey, Value};
use sha2::{Digest as _, Sha256};

/// The SHA-256 of the canonical encoding of `request`.
pub fn request_hash(request: &DynamicMessage) -> [u8; 32] {
    Sha256::digest(canonical_encoding(request)).into()
}

/// The deterministic protobuf encoding of `request`: its fields in the order of their numbers, the entries of
/// a map in the order of their keys, a repeated scalar field packed, and the fields it does not know after the
/// ones it does, in the order they were received. Two requests of the same content encode to the same bytes
/// however their maps were built or their fields were sent.
pub fn canonical_encoding(request: &DynamicMessage) -> Vec<u8> {
    let mut bytes = Vec::new();
    encode_message(request, &mut bytes);
    bytes
}

fn encode_message(message: &DynamicMessage, bytes: &mut Vec<u8>) {
    for (field, value) in message.fields() {
        encode_field(&field, value, bytes);
    }
    for unknown in message.unknown_fields() {
        unknown.encode(bytes);
    }
}

fn encode_field(field: &FieldDescriptor, value: &Value, bytes: &mut Vec<u8>) {
    match value {
        Value::Map(entries) => {
            let mut ordered = entries.iter().collect::<Vec<_>>();
            ordered.sort_by_key(|(key, _)| *key);
            for (key, entry_value) in ordered {
                encode_map_entry(field, key, entry_value, bytes);
            }
        }
        Value::List(values) if field.is_packed() => {
            if values.is_empty() {
                return;
            }
            let mut payload = Vec::new();
            for element in values {
                encode_payload(&field.kind(), element, &mut payload);
            }
            encode_delimited(field.number(), &payload, bytes);
        }
        Value::List(values) => {
            for element in values {
                encode_single(field.number(), &field.kind(), element, bytes);
            }
        }
        single @ (Value::Bool(_)
        | Value::I32(_)
        | Value::I64(_)
        | Value::U32(_)
        | Value::U64(_)
        | Value::F32(_)
        | Value::F64(_)
        | Value::String(_)
        | Value::Bytes(_)
        | Value::EnumNumber(_)
        | Value::Message(_)) => encode_single(field.number(), &field.kind(), single, bytes),
    }
}

fn encode_map_entry(field: &FieldDescriptor, key: &MapKey, value: &Value, bytes: &mut Vec<u8>) {
    let Kind::Message(entry) = field.kind() else {
        return;
    };
    let key_field = entry.map_entry_key_field();
    let value_field = entry.map_entry_value_field();
    let mut payload = Vec::new();
    encode_single(
        key_field.number(),
        &key_field.kind(),
        &Value::from(key.clone()),
        &mut payload,
    );
    encode_single(
        value_field.number(),
        &value_field.kind(),
        value,
        &mut payload,
    );
    encode_delimited(field.number(), &payload, bytes);
}

fn encode_single(number: u32, kind: &Kind, value: &Value, bytes: &mut Vec<u8>) {
    encode_key(number, wire_type(kind), bytes);
    encode_payload(kind, value, bytes);
}

fn encode_delimited(number: u32, payload: &[u8], bytes: &mut Vec<u8>) {
    encode_key(number, WireType::LengthDelimited, bytes);
    encode_length(payload.len(), bytes);
    bytes.extend(payload);
}

fn encode_length(length: usize, bytes: &mut Vec<u8>) {
    encode_varint(u64::try_from(length).unwrap_or(u64::MAX), bytes);
}

fn wire_type(kind: &Kind) -> WireType {
    match kind {
        Kind::Double | Kind::Fixed64 | Kind::Sfixed64 => WireType::SixtyFourBit,
        Kind::Float | Kind::Fixed32 | Kind::Sfixed32 => WireType::ThirtyTwoBit,
        Kind::Int32
        | Kind::Int64
        | Kind::Uint32
        | Kind::Uint64
        | Kind::Sint32
        | Kind::Sint64
        | Kind::Bool
        | Kind::Enum(_) => WireType::Varint,
        Kind::String | Kind::Bytes | Kind::Message(_) => WireType::LengthDelimited,
    }
}

/// How a scalar kind writes its value after the key of the field.
enum Scalar {
    Varint,
    ZigZag,
    Fixed,
    Delimited,
}

fn scalar(kind: &Kind) -> Scalar {
    match kind {
        Kind::Int32 | Kind::Int64 | Kind::Uint32 | Kind::Uint64 | Kind::Bool | Kind::Enum(_) => {
            Scalar::Varint
        }
        Kind::Sint32 | Kind::Sint64 => Scalar::ZigZag,
        Kind::Fixed32
        | Kind::Fixed64
        | Kind::Sfixed32
        | Kind::Sfixed64
        | Kind::Float
        | Kind::Double => Scalar::Fixed,
        Kind::String | Kind::Bytes | Kind::Message(_) => Scalar::Delimited,
    }
}

/// The bytes of `value` as its `kind` writes them after the key of the field.
fn encode_payload(kind: &Kind, value: &Value, bytes: &mut Vec<u8>) {
    let scalar = scalar(kind);
    match value {
        Value::Bool(flag) => encode_varint(u64::from(*flag), bytes),
        Value::I32(number) => match scalar {
            Scalar::ZigZag => encode_varint(u64::from(zigzag32(*number)), bytes),
            Scalar::Fixed => bytes.extend(number.to_le_bytes()),
            Scalar::Varint | Scalar::Delimited => {
                encode_varint(i64::from(*number).cast_unsigned(), bytes);
            }
        },
        Value::I64(number) => match scalar {
            Scalar::ZigZag => encode_varint(zigzag64(*number), bytes),
            Scalar::Fixed => bytes.extend(number.to_le_bytes()),
            Scalar::Varint | Scalar::Delimited => encode_varint(number.cast_unsigned(), bytes),
        },
        Value::U32(number) => match scalar {
            Scalar::Fixed => bytes.extend(number.to_le_bytes()),
            Scalar::Varint | Scalar::ZigZag | Scalar::Delimited => {
                encode_varint(u64::from(*number), bytes);
            }
        },
        Value::U64(number) => match scalar {
            Scalar::Fixed => bytes.extend(number.to_le_bytes()),
            Scalar::Varint | Scalar::ZigZag | Scalar::Delimited => encode_varint(*number, bytes),
        },
        Value::F32(number) => bytes.extend(number.to_le_bytes()),
        Value::F64(number) => bytes.extend(number.to_le_bytes()),
        Value::EnumNumber(number) => encode_varint(i64::from(*number).cast_unsigned(), bytes),
        Value::String(text) => {
            encode_length(text.len(), bytes);
            bytes.extend(text.as_bytes());
        }
        Value::Bytes(content) => {
            encode_length(content.len(), bytes);
            bytes.extend(content);
        }
        Value::Message(message) => {
            let mut payload = Vec::new();
            encode_message(message, &mut payload);
            encode_length(payload.len(), bytes);
            bytes.extend(payload);
        }
        Value::List(_) | Value::Map(_) => {}
    }
}

fn zigzag32(number: i32) -> u32 {
    ((number << 1) ^ (number >> 31)).cast_unsigned()
}

fn zigzag64(number: i64) -> u64 {
    ((number << 1) ^ (number >> 63)).cast_unsigned()
}

#[cfg(test)]
#[path = "request_hash_test.rs"]
mod request_hash_test;
