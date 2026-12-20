//! The attributes the node resolved for an identity, read by name.

use std::collections::{BTreeMap, HashMap};

use ostrel_gateway_proto::ostrel::gateway::v1::{AttributeValue as Wire, attribute_value::Kind};

/// The attributes of an identity: a map from a name to a value.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Attributes {
    fields: BTreeMap<String, AttributeValue>,
}

/// One value of an attribute, in the type the node resolved it to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttributeValue {
    Bool(bool),
    /// A 64-bit integer, exact whatever its size.
    Int(i64),
    String(String),
    StringList(Vec<String>),
}

impl Attributes {
    /// The attributes of a message from the node. A value without a kind, which a node of this version does not
    /// send, is left out.
    pub(crate) fn of(wire: HashMap<String, Wire>) -> Self {
        let fields = wire
            .into_iter()
            .filter_map(|(name, value)| AttributeValue::of(value).map(|value| (name, value)))
            .collect();
        Self { fields }
    }

    pub fn get(&self, name: &str) -> Option<&AttributeValue> {
        self.fields.get(name)
    }

    pub fn len(&self) -> usize {
        self.fields.len()
    }

    pub fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &AttributeValue)> {
        self.fields
            .iter()
            .map(|(name, value)| (name.as_str(), value))
    }
}

impl AttributeValue {
    fn of(wire: Wire) -> Option<Self> {
        Some(match wire.kind? {
            Kind::StringValue(value) => Self::String(value),
            Kind::BoolValue(value) => Self::Bool(value),
            Kind::IntValue(value) => Self::Int(value),
            Kind::StringListValue(list) => Self::StringList(list.values),
        })
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            Self::Int(_) | Self::String(_) | Self::StringList(_) => None,
        }
    }

    pub fn as_int(&self) -> Option<i64> {
        match self {
            Self::Int(value) => Some(*value),
            Self::Bool(_) | Self::String(_) | Self::StringList(_) => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(value) => Some(value),
            Self::Bool(_) | Self::Int(_) | Self::StringList(_) => None,
        }
    }

    pub fn as_string_list(&self) -> Option<&[String]> {
        match self {
            Self::StringList(values) => Some(values),
            Self::Bool(_) | Self::Int(_) | Self::String(_) => None,
        }
    }
}

#[cfg(test)]
#[path = "attributes_test.rs"]
mod attributes_test;
