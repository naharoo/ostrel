//! The node records a cluster keeps in Redis, and the id a node's own metrics name it by.

use crate::metrics::parse;

/// The ids of the nodes whose record is among `keys`, sorted: a record is the key `node:<id>` under the
/// cluster's prefix.
pub fn node_ids(keys: &[String]) -> Vec<String> {
    let _ = keys;
    Vec::new()
}

/// The id the node whose `/metrics` answered `text` labels its samples with.
pub fn node_id_of(text: &str) -> Option<String> {
    let _ = parse(text);
    None
}

#[cfg(test)]
#[path = "node_records_test.rs"]
mod node_records_test;
