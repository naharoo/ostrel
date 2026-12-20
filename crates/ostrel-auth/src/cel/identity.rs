use std::collections::BTreeMap;
use std::collections::btree_map;

use ostrel_gateway_proto::identifiers::{CallId, OpId};

/// The calling client as CEL's `client` sees it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClientIdentity {
    pub id: String,
    pub labels: BTreeMap<String, String>,
}

/// One normalized identity attribute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttributeValue {
    String(String),
    StringList(Vec<String>),
    Bool(bool),
    Int(i64),
}

/// Attributes by name: CEL's `user` (empty without a user token) and `control`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Attributes(BTreeMap<String, AttributeValue>);

impl Attributes {
    pub fn get(&self, name: &str) -> Option<&AttributeValue> {
        self.0.get(name)
    }

    pub fn insert(&mut self, name: String, value: AttributeValue) {
        self.0.insert(name, value);
    }

    pub fn iter(&self) -> btree_map::Iter<'_, String, AttributeValue> {
        self.0.iter()
    }
}

impl FromIterator<(String, AttributeValue)> for Attributes {
    fn from_iter<I: IntoIterator<Item = (String, AttributeValue)>>(entries: I) -> Self {
        Self(entries.into_iter().collect())
    }
}

impl<'a> IntoIterator for &'a Attributes {
    type Item = (&'a String, &'a AttributeValue);
    type IntoIter = btree_map::Iter<'a, String, AttributeValue>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// The call a cancel request targets, as CEL's `call` sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallIdentity {
    pub id: CallId,
    pub op: OpId,
    pub tenant: String,
    pub scope: String,
    pub client_id: String,
    pub user_issuer: String,
    pub user_subject: String,
}

/// The party requesting a cancel, as CEL's `caller` sees it; `scope` is computed with the target op's scope
/// expression.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CallerIdentity {
    pub client: ClientIdentity,
    pub user: Attributes,
    pub tenant: String,
    pub scope: String,
}

/// A verified token's claim set, as CEL's `claims` sees it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Claims(serde_json::Map<String, serde_json::Value>);

impl Claims {
    pub fn new(claims: serde_json::Map<String, serde_json::Value>) -> Self {
        Self(claims)
    }

    pub(crate) fn as_map(&self) -> &serde_json::Map<String, serde_json::Value> {
        &self.0
    }
}

#[cfg(test)]
#[path = "identity_test.rs"]
mod identity_test;
