//! What a page of the guide may cite of the node: the metrics it exposes and the config keys it reads.

use std::collections::BTreeSet;

use serde_json::Value;

/// The metric names `text` cites, each once and sorted, without the `_bucket`, `_sum` and `_count` a histogram's
/// series add.
pub fn metric_names(text: &str) -> Vec<String> {
    let _ = text;
    Vec::new()
}

/// The metrics `text` cites that are not among `known`.
pub fn unknown_metrics(text: &str, known: &[&str]) -> Vec<String> {
    let _ = (text, known);
    Vec::new()
}

/// The config keys `text` cites: each backticked token of lowercase words joined by dots, that does not end in
/// the extension of a file, sorted and once each.
pub fn cited_keys(text: &str) -> Vec<String> {
    let _ = text;
    Vec::new()
}

/// Every dotted path of the objects in `config`; the path of an array is in it, what is inside an array is not.
pub fn config_paths(config: &Value) -> BTreeSet<String> {
    let _ = config;
    BTreeSet::new()
}

/// The keys `text` cites that are not among `paths`.
pub fn unknown_keys(text: &str, paths: &BTreeSet<String>) -> Vec<String> {
    let _ = (text, paths);
    Vec::new()
}

#[cfg(test)]
#[path = "guide_check_test.rs"]
mod guide_check_test;
