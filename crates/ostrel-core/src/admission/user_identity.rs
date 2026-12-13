//! The user of a call as its record and its invocation carry it.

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
    Ok(Some(Identity {
        id: subject.to_owned(),
        attributes: Some(Struct {
            fields: user
                .iter()
                .map(|(name, value)| (name.clone(), wire_value(value)))
                .collect(),
        }),
        labels: std::collections::HashMap::new(),
    }))
}

fn text<'a>(user: &'a Attributes, name: &str) -> &'a str {
    match user.get(name) {
        Some(AttributeValue::String(value)) => value,
        Some(AttributeValue::StringList(_) | AttributeValue::Bool(_) | AttributeValue::Int(_))
        | None => "",
    }
}

fn wire_value(value: &AttributeValue) -> Value {
    let kind = match value {
        AttributeValue::String(text) => Kind::StringValue(text.clone()),
        AttributeValue::Bool(flag) => Kind::BoolValue(*flag),
        AttributeValue::Int(number) => Kind::NumberValue(number_of(*number)),
        AttributeValue::StringList(items) => Kind::ListValue(ListValue {
            values: items
                .iter()
                .map(|item| Value {
                    kind: Some(Kind::StringValue(item.clone())),
                })
                .collect(),
        }),
    };
    Value { kind: Some(kind) }
}

/// A protobuf `Value` holds numbers as doubles, so an integer attribute past 2^53 is rounded: it reaches the
/// Responder as another number (a row of `DEFERRED.md`).
#[expect(
    clippy::cast_precision_loss,
    reason = "protobuf `Value` has only doubles"
)]
fn number_of(number: i64) -> f64 {
    number as f64
}

#[cfg(test)]
#[path = "user_identity_test.rs"]
mod user_identity_test;
