//! The time access tokens are checked against.

use std::sync::Arc;
use std::time::SystemTime;

use ostrel_core::node_clock::{NodeClock, system_time};

/// Reads the node's local clock as a system time, which is what every access token is checked against: a
/// token's lifetime passes by the clock the node was given, so a clock a test moves moves it.
pub(super) fn wall_clock(clock: &'static NodeClock) -> Arc<dyn Fn() -> SystemTime + Send + Sync> {
    Arc::new(move || system_time(clock.local_now()))
}

#[cfg(test)]
#[path = "wall_clock_test.rs"]
mod wall_clock_test;
