//! The user of a call as its record and its invocation carry it.

use std::collections::HashMap;

use ostrel_auth::cel::{AttributeValue, Attributes};
use ostrel_gateway_proto::ostrel::gateway::v1::attribute_value::Kind;
use ostrel_gateway_proto::ostrel::gateway::v1::{
    AttributeValue as WireValue, Identity, StringList,
};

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

/// The user an invocation delivers: its subject as the id and every normalized attribute, each keeping its type.
/// None for a call with no user.
pub(crate) fn user_identity(user: &Attributes) -> Option<Identity> {
    if text(user, SUBJECT).is_empty() {
        return None;
    }
    Some(identity_message(user))
}

/// The identity message of `user`: its subject, which is empty when it has none, and every attribute.
pub(crate) fn identity_message(user: &Attributes) -> Identity {
    Identity {
        id: text(user, SUBJECT).to_owned(),
        attributes: user
            .into_iter()
            .map(|(name, value)| (name.clone(), wire_value(value)))
            .collect(),
        labels: HashMap::new(),
    }
}

fn text<'a>(user: &'a Attributes, name: &str) -> &'a str {
    match user.get(name) {
        Some(AttributeValue::String(value)) => value,
        Some(AttributeValue::StringList(_) | AttributeValue::Bool(_) | AttributeValue::Int(_))
        | None => "",
    }
}

fn wire_value(value: &AttributeValue) -> WireValue {
    let kind = match value {
        AttributeValue::String(text) => Kind::StringValue(text.clone()),
        AttributeValue::Bool(flag) => Kind::BoolValue(*flag),
        AttributeValue::Int(number) => Kind::IntValue(*number),
        AttributeValue::StringList(values) => Kind::StringListValue(StringList {
            values: values.clone(),
        }),
    };
    WireValue { kind: Some(kind) }
}

#[cfg(test)]
#[path = "user_identity_test.rs"]
mod user_identity_test;
