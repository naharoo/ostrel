//! Bounded, named waits: a test never sleeps for a duration, it waits for a condition and says which.

use std::future::Future;
use std::time::Duration;

/// How often a condition is looked at again.
pub const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The time every wait on a thing the cluster does is given on top of the spec quantity it is bounded by, so
/// that a loaded two-core runner does not turn a correct run into a failure.
pub const GRACE: Duration = Duration::from_secs(10);

/// A call deadline that no scenario, whatever its load, reaches on real time: ten times the longest failure bound
/// of any scenario. A scenario whose subject is the deadline moves a manual clock instead.
pub const CALL_TIMEOUT_NO_DELAY_REACHES: Duration = Duration::from_mins(10);

/// What did not happen, and how long it was given.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{what} did not happen within {within:?}")]
pub struct Stalled {
    pub what: &'static str,
    pub within: Duration,
}

/// The first answer of `probe` that is `Some`, asked again every [`POLL_INTERVAL`], or the stall naming `what`.
pub async fn until<T, Probe, Probing>(
    what: &'static str,
    within: Duration,
    mut probe: Probe,
) -> Result<T, Stalled>
where
    Probe: FnMut() -> Probing,
    Probing: Future<Output = Option<T>>,
{
    let looking = async {
        loop {
            if let Some(found) = probe().await {
                return found;
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    };
    bounded(what, within, looking).await
}

/// The answer of `future`, or the stall naming `what`.
pub async fn bounded<T>(
    what: &'static str,
    within: Duration,
    future: impl Future<Output = T>,
) -> Result<T, Stalled> {
    tokio::time::timeout(within, future)
        .await
        .map_err(|_elapsed| Stalled { what, within })
}

#[cfg(test)]
#[path = "wait_test.rs"]
mod wait_test;
