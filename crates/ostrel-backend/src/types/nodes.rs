use ostrel_proto::identifiers::{NodeId, Ts};

/// A node's heartbeat record, listed by `nodes()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeInfo {
    pub node_id: NodeId,
    /// The Ostrel version the node runs.
    pub version: String,
    pub started_at: Ts,
}
