//! The user of a call as its record and its invocation carry it.

use std::collections::{BTreeMap, HashMap};

use ostrel_auth::cel::{AttributeValue, Attributes};
use ostrel_proto::ostrel::gateway::v1::Identity;
use prost_types::value::Kind;
use prost_types::{ListValue, Struct, Value};

use super::rejection::Rejection;

const SUBJECT: &str = "subject";
const ISSUER: &str = "issuer";

/// What identifies a user on the call record: its subject and the issuer that vouched for it, both empty for
/// a call with no user.
pub(crate) struct UserKey<'a> {
    pub subject: &'a str,
    pub issuer: &'a str,
}

impl<'a> UserKey<'a> {
    pub(crate) fn of(user: &'a Attributes) -> Self {
        Self {
            subject: text(user, SUBJECT),
            issuer: text(user, ISSUER),
        }
    }
}

/// The user an invocation delivers: its subject as the id and every normalized attribute. None for a call with
/// no user.
pub(crate) fn user_identity(user: &Attributes) -> Result<Option<Identity>, Rejection> {
    let subject = text(user, SUBJECT);
    if subject.is_empty() {
        return Ok(None);
    }
    let mut fields = BTreeMap::new();
    for (name, value) in user.iter() {
        let value = wire_value(value).ok_or_else(|| Rejection::UserAttributeNotRepresentable {
            attribute: name.clone(),
        })?;
        fields.insert(name.clone(), value);
    }
    Ok(Some(Identity {
        id: subject.to_owned(),
        attributes: Some(Struct { fields }),
        labels: HashMap::new(),
    }))
}

fn text<'a>(user: &'a Attributes, name: &str) -> &'a str {
    match user.get(name) {
        Some(AttributeValue::String(value)) => value,
        Some(AttributeValue::StringList(_) | AttributeValue::Bool(_) | AttributeValue::Int(_))
        | None => "",
    }
}

/// The `Value` that carries `value` exactly, none for an integer it cannot carry exactly.
fn wire_value(value: &AttributeValue) -> Option<Value> {
    let kind = match value {
        AttributeValue::String(text) => Kind::StringValue(text.clone()),
        AttributeValue::Bool(flag) => Kind::BoolValue(*flag),
        AttributeValue::Int(number) => Kind::NumberValue(exact_double(*number)?),
        AttributeValue::StringList(items) => Kind::ListValue(ListValue {
            values: items
                .iter()
                .map(|item| Value {
                    kind: Some(Kind::StringValue(item.clone())),
                })
                .collect(),
        }),
    };
    Some(Value { kind: Some(kind) })
}

/// 2^63, the first double above every `i64`, which a cast back to `i64` would otherwise saturate to `i64::MAX`.
const FIRST_DOUBLE_ABOVE_I64: f64 = 9_223_372_036_854_775_808.0;

/// A protobuf `Value` holds numbers as doubles: the double that is `number`, none where converting it back would
/// give another number.
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "the round trip below is the check that neither cast lost anything"
)]
fn exact_double(number: i64) -> Option<f64> {
    let double = number as f64;
    (double < FIRST_DOUBLE_ABOVE_I64 && double as i64 == number).then_some(double)
}

#[cfg(test)]
#[path = "user_identity_test.rs"]
mod user_identity_test;
