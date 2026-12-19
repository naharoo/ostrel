//! The node's own lease: the heartbeat that renews it, and what the expiry of one nobody renewed means.

use std::future::Future;
use std::time::Duration;

use ostrel_backend::types::{ClaimId, ExpiryId, ExpiryKind, NodeCounts, NodeInfo};
use ostrel_backend::{Backend, BackendError, Clock};
use ostrel_gateway_proto::identifiers::NodeId;

use crate::armed_waits::{NODE_LEASE_HEARTBEAT_LABEL, announced};
use crate::node_clock::wait_on;
use crate::stream_end::interrupt_streams_of;

/// How often a node renews its own lease.
pub const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);

/// How long a renewed lease lasts: three heartbeats, so a node survives two it could not deliver.
pub const LEASE_TTL: Duration = Duration::from_secs(15);

/// The lease of one node, which says that the node is alive and keeps it in `nodes()`.
pub struct NodeLease<'a> {
    backend: &'a dyn Backend,
    clock: &'a dyn Clock,
    node: NodeInfo,
    counts: Option<&'a (dyn Fn() -> NodeCounts + Send + Sync)>,
}

impl<'a> NodeLease<'a> {
    /// `clock` is the node's local clock, which the heartbeat waits on.
    pub fn new(backend: &'a dyn Backend, clock: &'a dyn Clock, node: NodeInfo) -> Self {
        Self {
            backend,
            clock,
            node,
            counts: None,
        }
    }

    /// Publishes with every renewal what `counts` answers at that renewal. A lease without it publishes none.
    #[must_use]
    pub fn with_counts(mut self, counts: &'a (dyn Fn() -> NodeCounts + Send + Sync)) -> Self {
        self.counts = Some(counts);
        self
    }

    /// Renews the lease for another `LEASE_TTL`, which also moves the `NodeLease` expiry entry the Backend
    /// keeps for the node.
    pub async fn renew(&self) -> Result<(), BackendError> {
        let node = NodeInfo {
            counts: self.counts.map(|counts| counts()),
            ..self.node.clone()
        };
        self.backend.node_heartbeat(&node, LEASE_TTL).await
    }

    /// Gives the lease up, so the cluster never waits out the lease of a node that drained.
    pub async fn leave(&self) -> Result<(), BackendError> {
        self.backend.node_leave(&self.node.node_id).await
    }

    /// Renews the lease at once and then every `HEARTBEAT_INTERVAL`, until `stop` resolves. Renewing at once
    /// is what puts a node that has just started into the cluster before its first interval has passed.
    ///
    /// A renewal that fails is logged and left to the next one: the lease outlives two of them, and a node
    /// whose Backend stays unreachable is one the cluster is right to give up on.
    pub async fn hold(&self, stop: impl Future<Output = ()>) {
        let mut stop = std::pin::pin!(stop);
        loop {
            if let Err(error) = self.renew().await {
                tracing::warn!(%error, node_id = %self.node.node_id, "a node could not renew its lease");
            }
            tokio::select! {
                () = &mut stop => return,
                () = announced(&NODE_LEASE_HEARTBEAT_LABEL, wait_on(self.clock, HEARTBEAT_INTERVAL)) => {}
            }
        }
    }
}

/// The `NodeLease` reaper's handler: the node stopped renewing its lease, so the cluster gives it up.
///
/// The lost node is named by `lost_node_id`, because `node_id` on a log line is always the logging node.
///
/// The node's own record is left to the `Nodes` sweeper, which is all a record every read already treats as
/// absent needs. The registrations of the responders that were connected to the node are deliberately left to
/// their own leases, because a responder may have reconnected to another node already. Nothing is announced
/// either: a `MembershipChanged` names one op, and a node's death changed no op's membership. The streaming
/// calls the node held are interrupted, because a stream is never resumed and its other side must not wait for a
/// lease; the entry is acknowledged only once every one of them was resolved or found ended, so a Backend
/// failure part way brings the entry back, and a repeat finds the calls it resolved ended already.
pub async fn node_lost(
    backend: &dyn Backend,
    entry: &ExpiryId,
    claim_id: &ClaimId,
    node_id: NodeId,
) -> Result<(), BackendError> {
    tracing::info!(lost_node_id = %node_id, "a node stopped heartbeating; the cluster gives up its lease");
    let interrupted = interrupt_streams_of(backend, &node_id).await?;
    if interrupted.applied > 0 {
        tracing::info!(lost_node_id = %node_id, streams = interrupted.applied, "the streams of a lost node were interrupted");
    }
    backend
        .ack_expired(ExpiryKind::NodeLease, claim_id, std::slice::from_ref(entry))
        .await
}

#[cfg(test)]
#[path = "node_lease_test.rs"]
mod node_lease_test;
