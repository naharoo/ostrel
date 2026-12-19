use std::collections::BTreeMap;
use std::num::NonZeroU32;

use ostrel_backend::types::NodeInfo;
use ostrel_gateway_proto::identifiers::{NodeId, Ts};

use super::sweep::{batch_size, count};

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

    /// Removes up to `batch` nodes whose lease has ended at `now`; how many it removed.
    pub(crate) fn sweep(&mut self, now: Ts, batch: NonZeroU32) -> u64 {
        let dead: Vec<NodeId> = self
            .nodes
            .iter()
            .filter(|(_, lease)| lease.expires_at <= now)
            .map(|(node_id, _)| *node_id)
            .take(batch_size(batch))
            .collect();
        for node_id in &dead {
            self.nodes.remove(node_id);
        }
        count(dead.len())
    }

    /// The nodes whose lease has not ended at `now`, by node id.
    pub(crate) fn live(&self, now: Ts) -> Vec<NodeInfo> {
        self.nodes
            .values()
            .filter(|lease| lease.expires_at > now)
            .map(|lease| NodeInfo {
                lease_ends_at: Some(lease.expires_at),
                ..lease.info.clone()
            })
            .collect()
    }
}

#[cfg(test)]
#[path = "nodes_test.rs"]
mod nodes_test;
