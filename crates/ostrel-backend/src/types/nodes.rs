use ostrel_gateway_proto::identifiers::{NodeId, Ts};

/// A node's heartbeat record, listed by `nodes()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeInfo {
    pub node_id: NodeId,
    /// The Ostrel version the node runs.
    pub version: String,
    pub started_at: Ts,
    /// What the node published with its last renewal; none for a record written without them.
    pub counts: Option<NodeCounts>,
    /// The Backend time at which the node's lease ends, as `nodes()` answers it; a heartbeat does not carry it,
    /// the Backend computes it from the ttl.
    pub lease_ends_at: Option<Ts>,
}

/// What a node counts of itself and publishes with the renewal of its lease.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NodeCounts {
    /// The connections open on every Listener of the node and its control port.
    pub connections: u64,
    /// The Responder Sessions open on the node.
    pub sessions: u64,
    /// Whether the node drains: it is not ready and ends when its connections are gone.
    pub draining: bool,
}
