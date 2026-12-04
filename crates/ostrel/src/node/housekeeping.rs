//! The loops a node runs for as long as it serves: its reapers, its sweepers, its lease and its warnings.

use std::future::Future;
use std::time::Duration;

use ostrel_proto::identifiers::NodeId;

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
