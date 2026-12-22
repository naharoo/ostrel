//! What the remote rig is given: where the nodes are, who it is to them, where the Backend is and how to reset it.

use std::net::IpAddr;

/// A value that never shows in debug output.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Secret(..)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeUrls {
    pub data: String,
    pub control: String,
    pub ops: String,
}

impl NodeUrls {
    pub fn new(data: &str, control: &str, ops: &str) -> Self {
        Self {
            data: data.to_owned(),
            control: control.to_owned(),
            ops: ops.to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeSource {
    Listed(Vec<NodeUrls>),
    Named {
        name: String,
        data_port: u16,
        control_port: u16,
        ops_port: u16,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlAuth {
    ClientSecret { id: String, secret: Secret },
    Token(Secret),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteInput {
    pub nodes: NodeSource,
    pub client_id: String,
    pub client_secret: Secret,
    pub control: ControlAuth,
    pub backend_url: Secret,
    pub key_prefix: String,
    pub reset_command: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RemoteRefusal {
    #[error("`decomposition` is not run remotely")]
    Decomposition,
    #[error("`--profile` is not run remotely")]
    Profile,
    #[error("the remote rig has no node")]
    NoNode,
    #[error("the remote rig has no reset command: give `--reset-command`")]
    NoResetCommand,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ResolveError {
    #[error("`{host}` does not resolve to any address: {why}")]
    Unresolved { host: String, why: String },
    #[error("the node name `{name}` resolved to no address")]
    NoAddresses { name: String },
}

pub fn resolve(
    _nodes: &NodeSource,
    _lookup: &dyn Fn(&str) -> std::io::Result<Vec<IpAddr>>,
) -> Result<Vec<NodeUrls>, ResolveError> {
    Ok(Vec::new())
}

#[cfg(test)]
#[path = "remote_test.rs"]
mod remote_test;
