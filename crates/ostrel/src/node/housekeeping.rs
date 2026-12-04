//! The loops a node runs for as long as it serves: its reapers, its sweepers, its lease and its warnings.

use std::future::Future;
use std::time::{Duration, Instant};

use ostrel_backend::Backend;
use ostrel_proto::identifiers::NodeId;

use super::readiness::Readiness;

/// How often a node on the in-memory Backend repeats that it is the only replica that Backend can serve.
pub const SINGLE_REPLICA_WARNING_INTERVAL: Duration = Duration::from_mins(10);

/// Runs `again` at once and then every `interval`, until `stop` resolves.
async fn repeat(interval: Duration, mut again: impl FnMut(), stop: impl Future<Output = ()>) {
    let mut stop = std::pin::pin!(stop);
    loop {
        again();
        tokio::select! {
            () = &mut stop => return,
            () = tokio::time::sleep(interval) => {}
        }
    }
}

/// How often a node asks its Backend for the time to keep its readiness current. It is well below the
/// freshness window, so a node that lost its Backend fails readiness within one window rather than at the
/// mercy of when its last probe happened to land.
pub const BACKEND_PROBE_INTERVAL: Duration = Duration::from_secs(2);

/// Asks the Backend for its time every interval and records that it answered. This is the one readiness
/// condition that comes and goes while a node runs, so nothing else drives it.
pub async fn probe_backend(
    backend: &dyn Backend,
    readiness: &Readiness,
    stop: impl Future<Output = ()>,
) {
    let mut stop = std::pin::pin!(stop);
    loop {
        match backend.now().await {
            Ok(_at) => readiness.backend_answered(Instant::now()),
            Err(error) => tracing::warn!(%error, "the backend did not answer this node's probe"),
        }
        tokio::select! {
            () = &mut stop => return,
            () = tokio::time::sleep(BACKEND_PROBE_INTERVAL) => {}
        }
    }
}

/// Warns that the in-memory Backend serves this node alone, at startup and every interval after it.
pub async fn warn_about_a_single_replica(node_id: NodeId, stop: impl Future<Output = ()>) {
    repeat(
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
