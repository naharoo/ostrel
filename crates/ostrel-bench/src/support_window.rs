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

/// The harness itself, named where its own version is the one that cannot be read.
const HARNESS: &str = "the harness";

/// The major and minor of a `major.minor.patch` version, with a pre-release or build suffix allowed.
fn major_minor(version: &str) -> Option<(u64, u64)> {
    let core = version.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let _patch: u64 = parts.next()?.parse().ok()?;
    parts.next().is_none().then_some((major, minor))
}

/// Where the SDK of this harness stands in the window of the release `node_version`: an SDK minor at most four
/// behind the release is supported, at most six behind is deprecated and still served, and anything older or of
/// another major is outside the window.
pub fn check(node: &str, node_version: &str, sdk_version: &str) -> Result<Status, WindowError> {
    let (node_major, node_minor) =
        major_minor(node_version).ok_or_else(|| WindowError::Malformed {
            node: node.to_owned(),
            version: node_version.to_owned(),
        })?;
    let (sdk_major, sdk_minor) =
        major_minor(sdk_version).ok_or_else(|| WindowError::Malformed {
            node: HARNESS.to_owned(),
            version: sdk_version.to_owned(),
        })?;
    if node_major != sdk_major {
        return Err(WindowError::OtherMajor {
            node: node.to_owned(),
            node_version: node_version.to_owned(),
            sdk_version: sdk_version.to_owned(),
        });
    }
    if sdk_minor >= node_minor.saturating_sub(4) {
        Ok(Status::Supported)
    } else if sdk_minor >= node_minor.saturating_sub(6) {
        Ok(Status::Deprecated)
    } else {
        Err(WindowError::Unsupported {
            node: node.to_owned(),
            node_version: node_version.to_owned(),
            sdk_version: sdk_version.to_owned(),
        })
    }
}

/// Every node's announced version against the SDK's, in node order: the first node outside the window ends the
/// check, naming itself, and the nodes after it are not read.
pub fn check_nodes(
    nodes: &[(String, String)],
    sdk_version: &str,
) -> Result<Vec<(String, Status)>, WindowError> {
    nodes
        .iter()
        .map(|(node, metrics_text)| {
            let version = announced_version(node, metrics_text)?;
            Ok((node.clone(), check(node, &version, sdk_version)?))
        })
        .collect()
}

/// The `version` label of the `ostrel_build_info` of a node's `/metrics`.
pub fn announced_version(node: &str, metrics_text: &str) -> Result<String, WindowError> {
    metrics::parse(metrics_text)
        .iter()
        .filter(|sample| sample.name == "ostrel_build_info")
        .find_map(|sample| sample.label("version"))
        .map(str::to_owned)
        .ok_or_else(|| WindowError::NoVersion {
            node: node.to_owned(),
        })
}

#[cfg(test)]
#[path = "support_window_test.rs"]
mod support_window_test;
