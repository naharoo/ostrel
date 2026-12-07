//! The node records a cluster keeps in Redis, and the id a node's own metrics name it by.

use crate::metrics::parse;

/// The ids of the nodes whose record is among `keys`, sorted: a record is the key `node:<id>` under the
/// cluster's prefix.
pub fn node_ids(keys: &[String]) -> Vec<String> {
    let mut ids: Vec<String> = keys
        .iter()
        .filter_map(|key| {
            let id = key
                .strip_prefix("node:")
                .or_else(|| key.rsplit_once(":node:").map(|(_prefix, id)| id))?;
            (!id.is_empty() && !id.contains(':')).then(|| id.to_owned())
        })
        .collect();
    ids.sort();
    ids
}

/// The id the node whose `/metrics` answered `text` labels its samples with.
pub fn node_id_of(text: &str) -> Option<String> {
    parse(text)
        .iter()
        .find_map(|sample| sample.label("node").map(str::to_owned))
}

#[cfg(test)]
#[path = "node_records_test.rs"]
mod node_records_test;
