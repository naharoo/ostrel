use std::sync::Arc;
use std::time::Duration;

use crate::{Clock, Result, wait_on};

/// How a router asks again for a group lock another claim holds: after each refusal it waits on the clock it was
/// given and asks again, up to a count of asks. A router without one asks once and gives the group no room.
#[derive(Clone)]
pub struct LockRetry {
    clock: Option<Arc<dyn Clock>>,
    asks: u32,
    pause: Duration,
}

impl std::fmt::Debug for LockRetry {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("LockRetry")
            .field("waits", &self.clock.is_some())
            .field("asks", &self.asks)
            .field("pause", &self.pause)
            .finish()
    }
}

impl LockRetry {
    /// The asks of a retry on a clock unless it is told otherwise: claims on real shards meet at the lock while the
    /// claim that holds it is still deciding, which takes a few round trips.
    pub const ASKS: u32 = 400;
    /// The wait between two asks unless it is told otherwise.
    pub const PAUSE: Duration = Duration::from_millis(5);

    /// One ask, no wait.
    #[must_use]
    pub fn never() -> Self {
        Self {
            clock: None,
            asks: 1,
            pause: Duration::ZERO,
        }
    }

    /// [`Self::ASKS`] asks [`Self::PAUSE`] apart, the pauses waited on `clock`.
    #[must_use]
    pub fn on(clock: Arc<dyn Clock>) -> Self {
        Self {
            clock: Some(clock),
            asks: Self::ASKS,
            pause: Self::PAUSE,
        }
    }

    #[must_use]
    pub fn asks(self, asks: u32) -> Self {
        Self {
            asks: asks.max(1),
            ..self
        }
    }

    #[must_use]
    pub fn pause(self, pause: Duration) -> Self {
        Self { pause, ..self }
    }

    /// Whether `ask` was granted within the asks: the answer of the first grant, or of the last ask.
    pub(super) async fn until_granted<F, Fut>(&self, mut ask: F) -> Result<bool>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = Result<bool>>,
    {
        let mut granted = ask().await?;
        for _ in 1..self.asks {
            if granted {
                break;
            }
            let Some(clock) = &self.clock else { break };
            wait_on(clock.as_ref(), self.pause).await;
            granted = ask().await?;
        }
        Ok(granted)
    }
}

#[cfg(test)]
#[path = "lock_retry_test.rs"]
mod lock_retry_test;
