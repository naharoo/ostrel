//! The loops a node runs for as long as it serves: its reapers, its sweepers, its lease and its warnings.

use std::future::Future;
use std::time::Duration;

use ostrel_backend::{Backend, BackendError, Clock, wait_on};
use ostrel_core::armed_waits::{BACKEND_PROBE_LABEL, announced};
use ostrel_registry::latest_revisions::LatestRevisions;
use ostrel_values::NodeId;

use ostrel_core::metrics::Metrics;

use super::readiness::{BACKEND_FRESHNESS, Readiness, ReadinessCheck};
use super::shard_view::{self, ShardReport};

/// How often a node on the in-memory Backend repeats that it is the only replica that Backend can serve.
pub const SINGLE_REPLICA_WARNING_INTERVAL: Duration = Duration::from_mins(10);

/// Runs `again` at once and then every `interval` of `clock`, until `stop` resolves.
async fn repeat(
    clock: &dyn Clock,
    interval: Duration,
    mut again: impl FnMut(),
    stop: impl Future<Output = ()>,
) {
    let mut stop = std::pin::pin!(stop);
    loop {
        again();
        tokio::select! {
            () = &mut stop => return,
            () = wait_on(clock, interval) => {}
        }
    }
}

/// How often a node asks its Backend for the time to keep its readiness current. It is well below the
/// freshness window, so a node that lost its Backend fails readiness within one window rather than at the
/// mercy of when its last probe happened to land.
pub const BACKEND_PROBE_INTERVAL: Duration = Duration::from_secs(2);

const _: () = assert!(
    BACKEND_PROBE_INTERVAL.as_nanos() < BACKEND_FRESHNESS.as_nanos(),
    "a probe must come well within the freshness window, on the one clock that stamps and judges it"
);

/// Asks the Backend for its time once and records that it answered now, or answers why it did not.
pub async fn probe_once(backend: &dyn Backend, readiness: &Readiness) -> Result<(), BackendError> {
    let _at = backend.now().await?;
    readiness.backend_answered();
    Ok(())
}

/// Probes the Backend every interval. This is the one readiness condition that comes and goes while a node
/// runs, so nothing else drives it after the node started.
pub async fn probe_backend(
    backend: &dyn Backend,
    readiness: &Readiness,
    stop: impl Future<Output = ()>,
) {
    let mut stop = std::pin::pin!(stop);
    loop {
        if let Err(error) = probe_once(backend, readiness).await {
            tracing::warn!(%error, "the backend did not answer this node's probe");
        }
        tokio::select! {
            () = &mut stop => return,
            () = announced(&BACKEND_PROBE_LABEL, wait_on(readiness.clock(), BACKEND_PROBE_INTERVAL)) => {}
        }
    }
}

/// Probes every shard of a sharded Backend every interval, which keeps the node ready while the home shard answers.
pub async fn probe_shards(
    shards: &dyn ShardReport,
    metrics: &Metrics,
    readiness: &Readiness,
    stop: impl Future<Output = ()>,
) {
    let mut stop = std::pin::pin!(stop);
    loop {
        if let Err(error) = shard_view::probe_shards_once(shards, metrics, readiness).await {
            tracing::warn!(%error, "the backend did not answer this node's probe");
        }
        tokio::select! {
            () = &mut stop => return,
            () = announced(&BACKEND_PROBE_LABEL, wait_on(readiness.clock(), BACKEND_PROBE_INTERVAL)) => {}
        }
    }
}

/// Keeps the node's contracts up to date until the returned future is dropped. The contracts are loaded for
/// readiness once the follower has subscribed and synced, which is when a write to the Backend can no longer
/// reach the node unnoticed.
pub async fn follow_contracts(
    latest: &LatestRevisions,
    backend: &dyn Backend,
    clock: &dyn Clock,
    poll_interval: Duration,
    readiness: &Readiness,
) {
    latest
        .follow_announcing(backend, clock, poll_interval, || {
            readiness.satisfy(ReadinessCheck::ContractsLoaded);
        })
        .await;
}

/// Warns that the in-memory Backend serves this node alone, at startup and every interval after it.
pub async fn warn_about_a_single_replica(
    clock: &dyn Clock,
    node_id: NodeId,
    stop: impl Future<Output = ()>,
) {
    repeat(
        clock,
        SINGLE_REPLICA_WARNING_INTERVAL,
        || {
            tracing::warn!(
                %node_id,
                "the in-memory backend serves one replica only; with more than one, correctness is undefined"
            );
        },
        stop,
    )
    .await;
}

#[cfg(test)]
#[path = "housekeeping_test.rs"]
mod housekeeping_test;
