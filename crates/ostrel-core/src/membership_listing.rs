//! The types of a membership listing, as the control plane asks for one and reads the answer.

use ostrel_values::Ts;

use crate::audit::Paged;

pub use ostrel_backend::types::{
    GroupInfo, NodeCounts, NodeInfo, RegFilter, Registration, RegistrationInfo,
};

/// A page of the nodes the Backend lists, with the Backend time they were listed at: a node's health is
/// whether its lease has not ended at that time.
#[derive(Debug, Clone, PartialEq)]
pub struct NodesAt {
    pub at: Ts,
    pub nodes: Paged<NodeInfo>,
}

/// One shard of the Backend as a node sees it: where it is, which slots it holds (both ends included) and whether it
/// answered the node's last probe. The endpoint is a host and port, never a URL with credentials.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShardInfo {
    pub shard: u16,
    pub endpoint: String,
    pub first_slot: u16,
    pub last_slot: u16,
    pub reachable: bool,
    /// Whether this is the home shard, which holds the contracts, the node list, the data keys and the audit.
    pub home: bool,
}
