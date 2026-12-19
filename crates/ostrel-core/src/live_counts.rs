//! The counts the UI's Overview and rail show: what the Backend holds now, with the instant it answered.

pub use ostrel_backend::types::{ClusterCounts, QueueGroup};
use ostrel_backend::{Backend, BackendError};
use ostrel_gateway_proto::identifiers::Ts;

/// The cluster's counts at one instant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveCounts {
    pub sampled_at: Ts,
    pub counts: ClusterCounts,
}

/// The counts from the Backend itself, so that every node answers alike whether or not it holds the sampler
/// lease; current values only, never a history.
pub async fn live_counts(backend: &dyn Backend) -> Result<LiveCounts, BackendError> {
    let sampled_at = backend.now().await?;
    let counts = backend.cluster_counts().await?;
    Ok(LiveCounts { sampled_at, counts })
}

#[cfg(test)]
#[path = "live_counts_test.rs"]
mod live_counts_test;
