use std::collections::HashMap;
use std::sync::Arc;
use std::time::SystemTime;

use cel::Value;
use cel::objects::Key;
use chrono::{DateTime, TimeDelta, Utc};
use ostrel_gateway_proto::identifiers::{GroupName, OpId};
use prost_reflect::{DynamicMessage, MapKey, ReflectMessage, Value as FieldValue};

use super::error::{EvaluationError, EvaluationFailure};
use super::identity::{
    AttributeValue, Attributes, CallIdentity, CallerIdentity, Claims, ClientIdentity,
};

const TIMESTAMP_MESSAGE: &str = "google.protobuf.Timestamp";
const DURATION_MESSAGE: &str = "google.protobuf.Duration";

/// A request message as CEL's `request`: a map keyed by proto field name.
///
/// A field with explicit presence (a message, an `optional` or `oneof` field) is a key only while set, so `has()`
/// reports presence and reading an unset one is a missing value; every other field is always a key, holding its
/// default while unset.
pub(crate) fn request_value(request: &DynamicMessage) -> Result<Value, EvaluationError> {
    message_value(request)
}

fn message_value(message: &DynamicMessage) -> Result<Value, EvaluationError> {
    let descriptor = message.descriptor();
    match descriptor.full_name() {
        TIMESTAMP_MESSAGE => return timestamp_value(message),
        DURATION_MESSAGE => return duration_value(message),
        _ => {}
    }
    let mut fields = HashMap::new();
    for field in descriptor.fields() {
        if field.supports_presence() && !message.has_field(&field) {
            continue;
        }
        fields.insert(
            field.name().to_owned(),
            field_value(&message.get_field(&field))?,
        );
    }
    Ok(Value::from(fields))
}

fn field_value(value: &FieldValue) -> Result<Value, EvaluationError> {
    Ok(match value {
        FieldValue::Bool(value) => Value::Bool(*value),
        FieldValue::I32(value) | FieldValue::EnumNumber(value) => Value::Int(i64::from(*value)),
        FieldValue::I64(value) => Value::Int(*value),
        FieldValue::U32(value) => Value::UInt(u64::from(*value)),
        FieldValue::U64(value) => Value::UInt(*value),
        FieldValue::F32(value) => Value::Float(f64::from(*value)),
        FieldValue::F64(value) => Value::Float(*value),
        FieldValue::String(value) => Value::from(value.as_str()),
        FieldValue::Bytes(value) => Value::Bytes(Arc::new(value.to_vec())),
        FieldValue::Message(message) => message_value(message)?,
        FieldValue::List(values) => Value::List(Arc::new(
            values.iter().map(field_value).collect::<Result<_, _>>()?,
        )),
        FieldValue::Map(entries) => {
            let mut map = HashMap::with_capacity(entries.len());
            for (key, value) in entries {
                map.insert(map_key(key), field_value(value)?);
            }
            Value::from(map)
        }
    })
}

fn map_key(key: &MapKey) -> Key {
    match key {
        MapKey::Bool(value) => Key::Bool(*value),
        MapKey::I32(value) => Key::Int(i64::from(*value)),
        MapKey::I64(value) => Key::Int(*value),
        MapKey::U32(value) => Key::Uint(u64::from(*value)),
        MapKey::U64(value) => Key::Uint(*value),
        MapKey::String(value) => Key::from(value.as_str()),
    }
}

fn seconds_and_nanos(message: &DynamicMessage) -> (i64, i32) {
    let seconds = message
        .get_field_by_name("seconds")
        .and_then(|value| value.as_i64())
        .unwrap_or_default();
    let nanos = message
        .get_field_by_name("nanos")
        .and_then(|value| value.as_i32())
        .unwrap_or_default();
    (seconds, nanos)
}

fn timestamp_value(message: &DynamicMessage) -> Result<Value, EvaluationError> {
    let (seconds, nanos) = seconds_and_nanos(message);
    u32::try_from(nanos)
        .ok()
        .and_then(|nanos| DateTime::from_timestamp(seconds, nanos))
        .map(|timestamp| Value::Timestamp(timestamp.fixed_offset()))
        .ok_or_else(|| EvaluationError::Failed {
            message: format!("timestamp {seconds}s {nanos}ns is out of range"),
            source: EvaluationFailure::invalid_value(format!(
                "timestamp {seconds}s {nanos}ns is out of range"
            )),
        })
}

fn duration_value(message: &DynamicMessage) -> Result<Value, EvaluationError> {
    let (seconds, nanos) = seconds_and_nanos(message);
    TimeDelta::try_seconds(seconds)
        .and_then(|duration| duration.checked_add(&TimeDelta::nanoseconds(i64::from(nanos))))
        .map(Value::Duration)
        .ok_or_else(|| EvaluationError::Failed {
            message: format!("duration {seconds}s {nanos}ns is out of range"),
            source: EvaluationFailure::invalid_value(format!(
                "duration {seconds}s {nanos}ns is out of range"
            )),
        })
}

pub(crate) fn timestamp(now: SystemTime) -> Value {
    Value::Timestamp(DateTime::<Utc>::from(now).fixed_offset())
}

pub(crate) fn client_value(client: &ClientIdentity) -> Value {
    let labels: HashMap<String, Value> = client
        .labels
        .iter()
        .map(|(name, value)| (name.clone(), Value::from(value.as_str())))
        .collect();
    Value::from(HashMap::from([
        ("id".to_owned(), Value::from(client.id.as_str())),
        ("labels".to_owned(), labels.into()),
    ]))
}

pub(crate) fn attributes_value(attributes: &Attributes) -> Value {
    let entries: HashMap<String, Value> = attributes
        .iter()
        .map(|(name, value)| (name.clone(), attribute_value(value)))
        .collect();
    Value::from(entries)
}

fn attribute_value(attribute: &AttributeValue) -> Value {
    match attribute {
        AttributeValue::String(value) => Value::from(value.as_str()),
        AttributeValue::StringList(values) => Value::List(Arc::new(
            values
                .iter()
                .map(|value| Value::from(value.as_str()))
                .collect(),
        )),
        AttributeValue::Bool(value) => Value::Bool(*value),
        AttributeValue::Int(value) => Value::Int(*value),
    }
}

/// The fields of CEL's `op`, all strings.
pub(crate) const OP_FIELDS: [&str; 4] = ["id", "package", "service", "method"];

/// The fields of CEL's `call`, all strings.
pub(crate) const CALL_FIELDS: [&str; 7] = [
    "id",
    "op",
    "tenant",
    "scope",
    "client_id",
    "user_issuer",
    "user_subject",
];

pub(crate) fn op_value(op: &OpId) -> Value {
    strings_map(
        OP_FIELDS,
        [
            &op.to_string(),
            op.package().as_str(),
            op.service(),
            op.method(),
        ],
    )
}

pub(crate) fn call_value(call: &CallIdentity) -> Value {
    strings_map(
        CALL_FIELDS,
        [
            &call.id.to_string(),
            &call.op.to_string(),
            &call.tenant,
            &call.scope,
            &call.client_id,
            &call.user_issuer,
            &call.user_subject,
        ],
    )
}

/// `op` and `call` with every field `""`, for the default-request probe, which has no op or call.
pub(crate) fn empty_op_value() -> Value {
    strings_map(OP_FIELDS, [""; 4])
}

pub(crate) fn empty_call_value() -> Value {
    strings_map(CALL_FIELDS, [""; 7])
}

pub(crate) fn group_value(group: &GroupName) -> Value {
    Value::from(group.as_str())
}

pub(crate) fn caller_value(caller: &CallerIdentity) -> Value {
    Value::from(HashMap::from([
        ("client".to_owned(), client_value(&caller.client)),
        ("user".to_owned(), attributes_value(&caller.user)),
        ("tenant".to_owned(), Value::from(caller.tenant.as_str())),
        ("scope".to_owned(), Value::from(caller.scope.as_str())),
    ]))
}

fn strings_map<const N: usize>(names: [&str; N], values: [&str; N]) -> Value {
    Value::from(
        names
            .into_iter()
            .zip(values)
            .map(|(name, value)| (name.to_owned(), Value::from(value)))
            .collect::<HashMap<_, _>>(),
    )
}

pub(crate) fn claims_value(claims: &Claims) -> Value {
    json_object(claims.as_map())
}

fn json_object(object: &serde_json::Map<String, serde_json::Value>) -> Value {
    Value::from(
        object
            .iter()
            .map(|(name, value)| (name.clone(), json_value(value)))
            .collect::<HashMap<_, _>>(),
    )
}

fn json_value(value: &serde_json::Value) -> Value {
    match value {
        serde_json::Value::Null => Value::Null,
        serde_json::Value::Bool(value) => Value::Bool(*value),
        serde_json::Value::Number(number) => number
            .as_i64()
            .map(Value::Int)
            .or_else(|| number.as_u64().map(Value::UInt))
            .unwrap_or_else(|| Value::Float(number.as_f64().unwrap_or(f64::NAN))),
        serde_json::Value::String(value) => Value::from(value.as_str()),
        serde_json::Value::Array(values) => {
            Value::List(Arc::new(values.iter().map(json_value).collect()))
        }
        serde_json::Value::Object(object) => json_object(object),
    }
}

/// The CEL type name of a value, for error messages.
pub(crate) fn type_name(value: &Value) -> &'static str {
    match value {
        Value::List(_) => "list",
        Value::Map(_) => "map",
        Value::Function(..) => "function",
        Value::Int(_) => "int",
        Value::UInt(_) => "uint",
        Value::Float(_) => "double",
        Value::String(_) => "string",
        Value::Bytes(_) => "bytes",
        Value::Bool(_) => "bool",
        Value::Duration(_) => "duration",
        Value::Timestamp(_) => "timestamp",
        Value::Opaque(_) => "opaque",
        Value::Struct(_) => "struct",
        Value::Null => "null",
    }
}

#[cfg(test)]
#[path = "value_test.rs"]
mod value_test;
