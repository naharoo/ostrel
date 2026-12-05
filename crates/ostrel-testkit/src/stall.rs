//! Waits a test bounds, so that a test that hangs fails and says what it was waiting for.

use std::future::Future;
use std::time::Duration;

/// How long a test waits for something a node or a responder does, before it calls it a hang.
pub const PATIENCE: Duration = Duration::from_secs(60);

/// What did not finish, and how long it was given.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{what} did not finish within {after:?}")]
pub struct Stalled {
    pub what: String,
    pub after: Duration,
}

/// The answer of `future`, or the stall that names `what` if it takes longer than `after`.
pub async fn within<T>(
    what: &str,
    after: Duration,
    future: impl Future<Output = T>,
) -> Result<T, Stalled> {
    tokio::time::timeout(after, future)
        .await
        .map_err(|_elapsed| Stalled {
            what: what.to_owned(),
            after,
        })
}

#[cfg(test)]
#[path = "stall_test.rs"]
mod stall_test;
