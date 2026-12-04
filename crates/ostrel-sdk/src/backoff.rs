//! How long a caller waits before it opens a new stream for a call whose own broke.

use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Duration;

/// Draws a wait at or below the window it is given; `uniform` in production.
pub type Draw = Arc<dyn Fn(Duration) -> Duration + Send + Sync>;

/// The wait before the stream a caller opens after a failed one: full jitter over a window that doubles with
/// every consecutive failure, up to a bound.
#[derive(Clone)]
pub struct ReconnectBackoff {
    draw: Draw,
}

impl ReconnectBackoff {
    /// The window of the first failure.
    pub const FIRST_WINDOW: Duration = Duration::from_millis(100);
    /// The window no number of failures grows past.
    pub const MAX_WINDOW: Duration = Duration::from_secs(10);

    /// Every wait in its window with the same probability.
    pub fn uniform() -> Self {
        Self::drawn_by(Arc::new(uniform))
    }

    pub fn drawn_by(draw: Draw) -> Self {
        Self { draw }
    }

    /// The wait after `failures` consecutive failures of one call's streams. A draw that answers more than
    /// its window is bounded by it, so no draw can wait longer than the bound.
    pub fn after(&self, failures: NonZeroU32) -> Duration {
        let window = Self::window(failures);
        (self.draw)(window).min(window)
    }

    fn window(failures: NonZeroU32) -> Duration {
        2_u32
            .checked_pow(failures.get() - 1)
            .and_then(|doublings| Self::FIRST_WINDOW.checked_mul(doublings))
            .unwrap_or(Self::MAX_WINDOW)
            .min(Self::MAX_WINDOW)
    }
}

fn uniform(window: Duration) -> Duration {
    let nanos = u64::try_from(window.as_nanos()).unwrap_or(u64::MAX);
    Duration::from_nanos(rand::random_range(0..=nanos))
}

#[cfg(test)]
#[path = "backoff_test.rs"]
mod backoff_test;
