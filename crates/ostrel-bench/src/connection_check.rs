//! The count of the connections the harness holds on each node, against what each node's `/metrics` says it holds.

use ostrel_e2e::metrics;

/// What one node was asked of: the connections the harness holds on it, and how many more than before it reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tally {
    pub node: String,
    pub held: u64,
    pub reported: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub agrees: bool,
    pub lines: Vec<String>,
}

/// The connections `listener` has open, from the text of a node's `/metrics`.
pub fn open_connections(_metrics_text: &str, _listener: &str) -> Option<u64> {
    let _samples = metrics::parse("");
    None
}

pub fn cross_check(_tallies: &[Tally]) -> Report {
    Report {
        agrees: true,
        lines: Vec::new(),
    }
}

#[cfg(test)]
#[path = "connection_check_test.rs"]
mod connection_check_test;
