//! The canonical rendering of the effective config and its hash.
//!
//! The rendering is JSON of the config with every default applied, object keys sorted and no whitespace between
//! tokens, so it is the same on every node of one config whatever the build, the order the file wrote its keys in
//! or whether it spelled a default out. A secret appears as the reference that names it, never as its value.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde_json::Value;
use sha2::{Digest as _, Sha256};

use crate::ClusterConfig;

/// Why a config has no canonical rendering.
#[derive(Debug, thiserror::Error)]
#[error("the config cannot be rendered: {0}")]
pub struct CanonicalConfigError(#[from] serde_json::Error);

/// The canonical rendering of a config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanonicalConfig {
    bytes: Vec<u8>,
}

impl CanonicalConfig {
    pub fn of(config: &ClusterConfig) -> Result<Self, CanonicalConfigError> {
        Self::of_with_clients(config, &BTreeMap::new())
    }

    /// The rendering of `config` and of the clients the node loaded, by id with the digest of each: the file
    /// patterns of `auth.client.clients_files` are in the config, the clients they name are not, so two nodes
    /// whose client files differ would otherwise report one hash. None loaded adds nothing.
    pub fn of_with_clients(
        config: &ClusterConfig,
        loaded_clients: &BTreeMap<String, String>,
    ) -> Result<Self, CanonicalConfigError> {
        let mut document = serde_json::to_value(config)?;
        if !loaded_clients.is_empty()
            && let Value::Object(members) = &mut document
        {
            members.insert(
                "loaded_clients".to_owned(),
                serde_json::to_value(loaded_clients)?,
            );
        }
        let mut bytes = Vec::new();
        write_sorted(&Node::from(document), &mut bytes)?;
        Ok(Self { bytes })
    }

    /// The bytes the hash is of, which the Admin API serves as they are.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// `sha256:` and the lowercase hex of the SHA-256 of [`CanonicalConfig::bytes`].
    pub fn hash(&self) -> String {
        hex_digest(&self.bytes)
    }
}

/// `sha256:` and the hex of the SHA-256 of the canonical rendering of `value`, which identifies what a record
/// holds without holding it.
pub fn digest_of<T: serde::Serialize>(value: &T) -> Result<String, CanonicalConfigError> {
    let mut bytes = Vec::new();
    write_sorted(&Node::from(serde_json::to_value(value)?), &mut bytes)?;
    Ok(hex_digest(&bytes))
}

fn hex_digest(bytes: &[u8]) -> String {
    let mut hash = String::from("sha256:");
    for byte in Sha256::digest(bytes) {
        // Writing to a String cannot fail.
        let _infallible = write!(hash, "{byte:02x}");
    }
    hash
}

/// A document with its object members in the order the serializer gave them, which depends on how `serde_json`
/// is built in the workspace; the rendering sorts them itself.
enum Node {
    Object(Vec<(String, Node)>),
    Array(Vec<Node>),
    Scalar(Value),
}

impl From<Value> for Node {
    fn from(value: Value) -> Self {
        match value {
            Value::Object(members) => Self::Object(
                members
                    .into_iter()
                    .map(|(key, member)| (key, Self::from(member)))
                    .collect(),
            ),
            Value::Array(items) => Self::Array(items.into_iter().map(Self::from).collect()),
            scalar @ (Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)) => {
                Self::Scalar(scalar)
            }
        }
    }
}

fn write_sorted(node: &Node, out: &mut Vec<u8>) -> Result<(), serde_json::Error> {
    match node {
        Node::Object(members) => {
            let mut members: Vec<&(String, Node)> = members.iter().collect();
            members.sort_by(|(left, _), (right, _)| left.cmp(right));
            out.push(b'{');
            for (index, (key, member)) in members.into_iter().enumerate() {
                if index > 0 {
                    out.push(b',');
                }
                serde_json::to_writer(&mut *out, key)?;
                out.push(b':');
                write_sorted(member, out)?;
            }
            out.push(b'}');
        }
        Node::Array(items) => {
            out.push(b'[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(b',');
                }
                write_sorted(item, out)?;
            }
            out.push(b']');
        }
        Node::Scalar(value) => serde_json::to_writer(&mut *out, value)?,
    }
    Ok(())
}

#[cfg(test)]
#[path = "canonical_test.rs"]
mod canonical_test;
