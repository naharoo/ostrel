//! The sampler: the one node at a time that reads the cluster's counts from the Backend and shows them as the
//! four sampled gauges.

use std::convert::Infallible;
use std::future::Future;
use std::time::Duration;

use ostrel_backend::types::SamplerLease;
use ostrel_backend::{Backend, Clock};
use ostrel_proto::identifiers::NodeId;
use tokio::sync::watch;

use crate::armed_waits::{
    CLUSTER_SAMPLER_DEADLINE_LABEL, CLUSTER_SAMPLER_LABEL, CLUSTER_SAMPLER_TURN_LABEL, announced,
};
use crate::metrics::Metrics;
use crate::node_clock::wait_on;

/// How often the node that holds the sampler lease reads the counts, and how often the others ask for it.
pub(crate) const SAMPLE_INTERVAL: Duration = Duration::from_secs(5);

/// How long a lease the sampler takes or renews lasts: three intervals, so a holder survives two it could not
/// deliver and a standby takes over within this after a holder died without giving the lease up.
pub(crate) const SAMPLER_LEASE_TTL: Duration = Duration::from_secs(15);

/// How long after it asked for the lease a node shows what it read: the lease's ttl less one interval, which
/// covers the skew between the node's clock and the Backend's and the time an answer takes to arrive.
pub(crate) const SHOWN_FOR: Duration = Duration::from_secs(10);

/// The sampler of one node.
pub struct ClusterSampler<'a> {
    backend: &'a dyn Backend,
    clock: &'a dyn Clock,
    node: NodeId,
    metrics: &'a Metrics,
    /// The reading of the node's monotonic clock after which what is shown is hidden: when the turn that showed it
    /// asked for the lease, plus `SHOWN_FOR`. Nothing is shown while it is `None`.
    shown_until: watch::Sender<Option<Duration>>,
}

impl<'a> ClusterSampler<'a> {
    /// `clock` is the node's local clock, which the interval and the deadline of what is shown wait on.
    pub fn new(
        backend: &'a dyn Backend,
        clock: &'a dyn Clock,
        node: NodeId,
        metrics: &'a Metrics,
    ) -> Self {
        Self {
            backend,
            clock,
            node,
            metrics,
            shown_until: watch::Sender::new(None),
        }
    }

    /// One turn: asks for the lease and, if this node holds it, reads the counts and shows them.
    ///
    /// A node that does not hold the lease, and one that could not ask for it, shows none of the four gauges.
    /// What a holder shows is hidden at the latest `SHOWN_FOR` after the turn asked for its lease, whatever the
    /// Backend has not answered by then, so that no node shows while the lease may have passed to another.
    pub async fn sample(&self) {
        tokio::select! {
            () = self.turn_within_its_deadline() => {}
            never = self.keep_the_deadline() => match never {},
        }
    }

    /// Hides what is shown when its deadline passes, whenever that is, however long the turns or the waits
    /// between them are; never completes. A reading shown before the loop of turns starts is hidden by it too.
    pub async fn keep_the_deadline(&self) -> Infallible {
        let mut shown_until = self.shown_until.subscribe();
        loop {
            let deadline = *shown_until.borrow_and_update();
            let Some(deadline) = deadline else {
                if shown_until.changed().await.is_err() {
                    std::future::pending::<()>().await;
                }
                continue;
            };
            let remaining = deadline.saturating_sub(self.clock.monotonic_now());
            if remaining.is_zero() {
                self.hide();
                continue;
            }
            tokio::select! {
                () = announced(&CLUSTER_SAMPLER_DEADLINE_LABEL, wait_on(self.clock, remaining)) => {}
                _ = shown_until.changed() => {}
            }
        }
    }

    /// A turn the Backend has not answered by the deadline of its ask is dropped, which shows nothing it could
    /// still read: the loop goes on to its next turn, whatever a call of the Backend never does.
    async fn turn_within_its_deadline(&self) {
        let asked = self.clock.monotonic_now();
        tokio::select! {
            () = self.turn(asked) => {}
            () = announced(&CLUSTER_SAMPLER_TURN_LABEL, wait_on(self.clock, SHOWN_FOR)) => {
                self.hide();
                tracing::warn!(node_id = %self.node, "the Backend did not answer the sampler's turn in time; the next turn asks again");
            }
        }
    }

    async fn turn(&self, asked: Duration) {
        match self
            .backend
            .acquire_sampler(&self.node, SAMPLER_LEASE_TTL)
            .await
        {
            Ok(SamplerLease::Held) => self.read(asked).await,
            Ok(SamplerLease::HeldBy(_)) => self.hide(),
            Err(error) => {
                self.hide();
                tracing::warn!(%error, node_id = %self.node, "the sampler lease could not be asked for");
            }
        }
    }

    /// Shows the counts the Backend answers, unless the deadline of the turn's own ask has passed meanwhile. A
    /// holder that cannot read them gives the lease up, so that a node whose path to the Backend works can take
    /// it, and shows nothing meanwhile.
    async fn read(&self, asked: Duration) {
        match self.backend.cluster_counts().await {
            Ok(counts) => {
                let deadline = asked + SHOWN_FOR;
                if self.clock.monotonic_now() < deadline {
                    self.metrics.show_cluster_counts(&counts);
                    self.shown_until.send_replace(Some(deadline));
                } else {
                    self.hide();
                }
            }
            Err(error) => {
                tracing::warn!(%error, node_id = %self.node, "the counts of the cluster could not be read");
                self.give_up().await;
            }
        }
    }

    fn hide(&self) {
        self.shown_until.send_replace(None);
        self.metrics.hide_cluster_counts();
    }

    async fn give_up(&self) {
        self.hide();
        if let Err(error) = self.backend.release_sampler(&self.node).await {
            tracing::warn!(%error, node_id = %self.node, "the sampler lease could not be given up; it ends with its ttl");
        }
    }

    /// Samples at once and then every `SAMPLE_INTERVAL` until `stop` resolves, then gives the lease up. What is
    /// shown is hidden at its deadline through the turns and the waits alike, and a turn that hangs ends neither
    /// the loop nor the stop.
    pub async fn run_until(&self, stop: impl Future<Output = ()>) {
        let mut stop = std::pin::pin!(stop);
        let turns = async {
            loop {
                self.turn_within_its_deadline().await;
                announced(&CLUSTER_SAMPLER_LABEL, wait_on(self.clock, SAMPLE_INTERVAL)).await;
            }
        };
        tokio::select! {
            () = &mut stop => {}
            never = self.keep_the_deadline() => match never {},
            () = turns => {}
        }
        self.give_up().await;
    }
}

#[cfg(test)]
#[path = "cluster_sampler_test.rs"]
mod cluster_sampler_test;
