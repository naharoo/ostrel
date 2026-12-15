//! The sampler: the one node at a time that reads the cluster's counts from the Backend and shows them as the
//! four sampled gauges.

use std::future::Future;
use std::time::Duration;

use ostrel_backend::types::{ClusterCounts, SamplerLease};
use ostrel_backend::{Backend, Clock};
use ostrel_proto::identifiers::NodeId;

use crate::armed_waits::{CLUSTER_SAMPLER_LABEL, announced};
use crate::metrics::Metrics;
use crate::node_clock::wait_on;

/// How often the node that holds the sampler lease reads the counts, and how often the others ask for it.
pub const SAMPLE_INTERVAL: Duration = Duration::from_secs(5);

/// How long a lease the sampler takes or renews lasts: three intervals, so a holder survives two it could not
/// deliver and a standby takes over within this after a holder died without giving the lease up.
pub const SAMPLER_LEASE_TTL: Duration = Duration::from_secs(15);

/// Where the four sampled gauges are shown or taken away.
pub trait ClusterGauges: Send + Sync {
    /// Shows exactly these counts.
    fn show(&self, counts: &ClusterCounts);
    /// Shows none of the four gauges.
    fn hide(&self);
}

impl ClusterGauges for Metrics {
    fn show(&self, counts: &ClusterCounts) {
        self.show_cluster_counts(counts);
    }

    fn hide(&self) {
        self.hide_cluster_counts();
    }
}

/// The sampler of one node.
pub struct ClusterSampler<'a> {
    backend: &'a dyn Backend,
    clock: &'a dyn Clock,
    node: NodeId,
    gauges: &'a dyn ClusterGauges,
}

impl<'a> ClusterSampler<'a> {
    /// `clock` is the node's local clock, which the interval waits on.
    pub fn new(
        backend: &'a dyn Backend,
        clock: &'a dyn Clock,
        node: NodeId,
        gauges: &'a dyn ClusterGauges,
    ) -> Self {
        Self {
            backend,
            clock,
            node,
            gauges,
        }
    }

    /// One turn: asks for the lease and, if this node holds it, reads the counts and shows them.
    ///
    /// A node that does not hold the lease, and one that could not ask for it, shows none of the four gauges, so
    /// the cluster never has two readings of one fact and never a stale one.
    pub async fn sample(&self) {
        match self
            .backend
            .acquire_sampler(&self.node, SAMPLER_LEASE_TTL)
            .await
        {
            Ok(SamplerLease::Held) => self.read().await,
            Ok(SamplerLease::HeldBy(_)) => self.gauges.hide(),
            Err(error) => {
                self.gauges.hide();
                tracing::warn!(%error, node_id = %self.node, "the sampler lease could not be asked for");
            }
        }
    }

    /// Shows the counts the Backend answers. A holder that cannot read them gives the lease up, so that a node
    /// whose path to the Backend works can take it, and shows nothing meanwhile.
    async fn read(&self) {
        match self.backend.cluster_counts().await {
            Ok(counts) => self.gauges.show(&counts),
            Err(error) => {
                tracing::warn!(%error, node_id = %self.node, "the counts of the cluster could not be read");
                self.give_up().await;
            }
        }
    }

    async fn give_up(&self) {
        self.gauges.hide();
        if let Err(error) = self.backend.release_sampler(&self.node).await {
            tracing::warn!(%error, node_id = %self.node, "the sampler lease could not be given up; it ends with its ttl");
        }
    }

    /// Samples at once and then every `SAMPLE_INTERVAL` until `stop` resolves, then gives the lease up.
    pub async fn run_until(&self, stop: impl Future<Output = ()>) {
        let mut stop = std::pin::pin!(stop);
        loop {
            self.sample().await;
            tokio::select! {
                () = &mut stop => break,
                () = announced(&CLUSTER_SAMPLER_LABEL, wait_on(self.clock, SAMPLE_INTERVAL)) => {}
            }
        }
        self.give_up().await;
    }
}

#[cfg(test)]
#[path = "cluster_sampler_test.rs"]
mod cluster_sampler_test;
