//! The support window of the SDK this harness is built from, read against the version a node announces.

use ostrel_e2e::metrics;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Supported,
    Deprecated,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WindowError {
    #[error("node {node} announced no version: its /metrics has no ostrel_build_info")]
    NoVersion { node: String },
    #[error("node {node} announced the version `{version}`, which is not a semantic version")]
    Malformed { node: String, version: String },
    #[error(
        "node {node} announced version {node_version}, of another major than this harness's SDK {sdk_version}: outside the support window"
    )]
    OtherMajor {
        node: String,
        node_version: String,
        sdk_version: String,
    },
    #[error(
        "node {node} announced version {node_version}, which no longer serves this harness's SDK {sdk_version}: outside the support window"
    )]
    Unsupported {
        node: String,
        node_version: String,
        sdk_version: String,
    },
}

/// Where the SDK of this harness stands in the window of the release `node_version`: refused where it is older
/// than six minors behind that release or of another major.
pub fn check(_node: &str, _node_version: &str, _sdk_version: &str) -> Result<Status, WindowError> {
    Err(WindowError::NoVersion { node: String::new() })
}

/// The `version` label of the `ostrel_build_info` of a node's `/metrics`.
pub fn announced_version(_node: &str, _metrics_text: &str) -> Result<String, WindowError> {
    let _ = metrics::parse("");
    Err(WindowError::NoVersion { node: String::new() })
}

#[cfg(test)]
#[path = "support_window_test.rs"]
mod support_window_test;
