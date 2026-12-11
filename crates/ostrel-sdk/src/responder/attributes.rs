//! The attributes the node resolved for an identity, read by name.

use std::collections::BTreeMap;

/// The attributes of an identity: a map from a name to a value.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Attributes {
    fields: BTreeMap<String, AttributeValue>,
}

/// One value of an attribute: the shapes JSON has.
#[derive(Debug, Clone, PartialEq)]
pub enum AttributeValue {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    List(Vec<AttributeValue>),
    Map(Attributes),
}

impl Attributes {
    pub(crate) fn of(wire: prost_types::Struct) -> Self {
        let fields = wire
            .fields
            .into_iter()
            .map(|(name, value)| (name, AttributeValue::of(value)))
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
    /// A value the node sent without a kind is null as well.
    fn of(wire: prost_types::Value) -> Self {
        use prost_types::value::Kind;
        match wire.kind {
            None | Some(Kind::NullValue(_)) => Self::Null,
            Some(Kind::BoolValue(value)) => Self::Bool(value),
            Some(Kind::NumberValue(value)) => Self::Number(value),
            Some(Kind::StringValue(value)) => Self::String(value),
            Some(Kind::ListValue(list)) => {
                Self::List(list.values.into_iter().map(Self::of).collect())
            }
            Some(Kind::StructValue(fields)) => Self::Map(Attributes::of(fields)),
        }
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            Self::Null | Self::Number(_) | Self::String(_) | Self::List(_) | Self::Map(_) => None,
        }
    }

    pub fn as_number(&self) -> Option<f64> {
        match self {
            Self::Number(value) => Some(*value),
            Self::Null | Self::Bool(_) | Self::String(_) | Self::List(_) | Self::Map(_) => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(value) => Some(value),
            Self::Null | Self::Bool(_) | Self::Number(_) | Self::List(_) | Self::Map(_) => None,
        }
    }

    pub fn as_list(&self) -> Option<&[AttributeValue]> {
        match self {
            Self::List(values) => Some(values),
            Self::Null | Self::Bool(_) | Self::Number(_) | Self::String(_) | Self::Map(_) => None,
        }
    }

    pub fn as_map(&self) -> Option<&Attributes> {
        match self {
            Self::Map(attributes) => Some(attributes),
            Self::Null | Self::Bool(_) | Self::Number(_) | Self::String(_) | Self::List(_) => None,
        }
    }
}

#[cfg(test)]
#[path = "attributes_test.rs"]
mod attributes_test;
