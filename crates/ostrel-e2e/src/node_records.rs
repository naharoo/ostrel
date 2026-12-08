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

/// What the Backend records of one branch of a call: where it stands and how many attempts it has begun.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchRecord {
    /// The state the Backend holds, such as `BACKOFF`.
    pub state: String,
    pub attempts: u64,
}

/// The field of a call's hash that holds `name` of the branch of `group`.
pub fn branch_field(group: &str, name: &str) -> String {
    format!("br:{group}:{name}")
}

/// The record of a branch from what the Backend answered for its state and the number of the last attempt it
/// dispatched: no record where it holds no state, and no attempt begun where it holds no number.
pub fn branch_record(state: &str, begun: &str) -> Option<BranchRecord> {
    let state = state.trim();
    if state.is_empty() {
        return None;
    }
    let attempt = begun.trim();
    let attempts = if attempt.is_empty() {
        0
    } else {
        attempt.parse().ok()?
    };
    Some(BranchRecord {
        state: state.to_owned(),
        attempts,
    })
}

#[cfg(test)]
#[path = "node_records_test.rs"]
mod node_records_test;
