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
    pub(crate) fn of(_wire: prost_types::Struct) -> Self {
        Self::default()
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
    pub fn is_null(&self) -> bool {
        false
    }

    pub fn as_bool(&self) -> Option<bool> {
        None
    }

    pub fn as_number(&self) -> Option<f64> {
        None
    }

    pub fn as_str(&self) -> Option<&str> {
        None
    }

    pub fn as_list(&self) -> Option<&[AttributeValue]> {
        None
    }

    pub fn as_map(&self) -> Option<&Attributes> {
        None
    }
}

#[cfg(test)]
#[path = "attributes_test.rs"]
mod attributes_test;
