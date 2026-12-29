//! What a node knows of the shards of a sharded Backend: where each is, which slots it holds, whether it answered
//! the node's last probe, and how many reservations the router took back.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

use ostrel_backend::{BackendError, ShardIndex, ShardableBackend, ShardedBackend};
use ostrel_core::membership_listing::ShardInfo;
use ostrel_core::metrics::Metrics;

use crate::node::readiness::Readiness;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ShardViewError {
    #[error("{shards} shards but {endpoints} endpoints to name them by")]
    Endpoints { shards: u16, endpoints: usize },
}

/// The shards of one node's Backend, as the probe loop and the control plane see them.
#[derive(Debug)]
pub struct ShardView<B> {
    router: ShardedBackend<B>,
    endpoints: Vec<String>,
    reachable: Vec<AtomicBool>,
    published: AtomicU64,
}

/// A [`ShardView`] without the type of its shards.
pub trait ShardReport: Send + Sync {
    /// Asks every shard for its time, records which answered, and says whether the home shard did.
    fn probe<'a>(&'a self, metrics: &'a Metrics)
    -> Pin<Box<dyn Future<Output = bool> + Send + 'a>>;

    /// Every shard in the order of its index, as last probed.
    fn listing(&self) -> Vec<ShardInfo>;

    /// Counts the reservations the router took back since this was last called.
    fn publish_reclaimed(&self, metrics: &Metrics);
}

impl<B: ShardableBackend> ShardView<B> {
    pub fn new(router: ShardedBackend<B>, endpoints: Vec<String>) -> Result<Self, ShardViewError> {
        let shards = router.map().shard_count().get();
        if endpoints.len() != usize::from(shards) {
            return Err(ShardViewError::Endpoints {
                shards,
                endpoints: endpoints.len(),
            });
        }
        Ok(Self {
            reachable: endpoints.iter().map(|_| AtomicBool::new(false)).collect(),
            router,
            endpoints,
            published: AtomicU64::new(0),
        })
    }

    pub async fn probe(&self, metrics: &Metrics) -> bool {
        let home = self.router.map().home_shard();
        let probes = (0_u16..)
            .zip(&self.reachable)
            .filter_map(|(index, reachable)| {
                let shard = self.router.shard(ShardIndex::new(index))?;
                Some(async move {
                    let label = index.to_string();
                    let started = Instant::now();
                    let answered = shard.now().await;
                    metrics.backend_request(
                        &label,
                        "now",
                        started.elapsed(),
                        answered.as_ref().err(),
                    );
                    let up = answered.is_ok();
                    reachable.store(up, Ordering::SeqCst);
                    metrics.set_backend_shard_up(&label, up);
                    (ShardIndex::new(index), up)
                })
            });
        futures_util::future::join_all(probes)
            .await
            .into_iter()
            .any(|(index, up)| index == home && up)
    }

    pub fn listing(&self) -> Vec<ShardInfo> {
        (0_u16..)
            .zip(self.endpoints.iter().zip(&self.reachable))
            .filter_map(|(index, (endpoint, reachable))| {
                let slots = self.router.map().slots_of(ShardIndex::new(index))?;
                Some(ShardInfo {
                    shard: index,
                    endpoint: endpoint.clone(),
                    first_slot: slots.start,
                    last_slot: slots.end.saturating_sub(1),
                    reachable: reachable.load(Ordering::SeqCst),
                })
            })
            .collect()
    }

    pub fn publish_reclaimed(&self, metrics: &Metrics) {
        let total = self.router.reclaimed_reservations();
        let before = self.published.swap(total, Ordering::SeqCst);
        metrics.quota_reservations_reclaimed(total.saturating_sub(before));
    }
}

impl<B: ShardableBackend> ShardReport for ShardView<B> {
    fn probe<'a>(
        &'a self,
        metrics: &'a Metrics,
    ) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(Self::probe(self, metrics))
    }

    fn listing(&self) -> Vec<ShardInfo> {
        Self::listing(self)
    }

    fn publish_reclaimed(&self, metrics: &Metrics) {
        Self::publish_reclaimed(self, metrics);
    }
}

/// Probes every shard and records that the Backend answered when the home shard did: the node serves the slots of
/// the shards that are up, but its heartbeat, contracts, members and Backend clock live on the home shard alone.
pub async fn probe_shards_once(
    view: &(impl ShardReport + ?Sized),
    metrics: &Metrics,
    readiness: &Readiness,
) -> Result<(), BackendError> {
    let answered = view.probe(metrics).await;
    view.publish_reclaimed(metrics);
    if answered {
        readiness.backend_answered();
        Ok(())
    } else {
        Err(BackendError::NotExecuted {
            source: "the home shard of the Backend did not answer".into(),
        })
    }
}

#[cfg(test)]
#[path = "shard_view_test.rs"]
mod shard_view_test;
