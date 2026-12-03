use std::collections::BTreeMap;

use ostrel_backend::types::NodeInfo;
use ostrel_proto::identifiers::{NodeId, Ts};

/// Live nodes and their leases.
#[derive(Debug, Default)]
pub(crate) struct NodesState {
    nodes: BTreeMap<NodeId, NodeLease>,
}

#[derive(Debug)]
struct NodeLease {
    info: NodeInfo,
    expires_at: Ts,
}

impl NodesState {
    pub(crate) fn heartbeat(&mut self, info: NodeInfo, expires_at: Ts) {
        self.nodes
            .insert(info.node_id, NodeLease { info, expires_at });
    }

    pub(crate) fn leave(&mut self, node_id: &NodeId) {
        self.nodes.remove(node_id);
    }

    /// The nodes whose lease has not ended at `now`, by node id.
    pub(crate) fn live(&self, now: Ts) -> Vec<NodeInfo> {
        self.nodes
            .values()
            .filter(|lease| lease.expires_at > now)
            .map(|lease| lease.info.clone())
            .collect()
    }
}

#[cfg(test)]
#[path = "nodes_test.rs"]
mod nodes_test;
