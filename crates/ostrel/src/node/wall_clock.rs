//! The time access tokens are checked against.

use std::sync::Arc;
use std::time::SystemTime;

use ostrel_auth::client::WarmupClock;
use ostrel_auth::user_auth::{REFUSAL_LOG_INTERVAL, RefusalLog};
use ostrel_backend::Clock;
use ostrel_core::admission::backend_confirmation::BackendConfirmation;
use ostrel_core::node_clock::{NodeClock, instant_after, system_time};

/// Reads the node's local clock as a system time, which is what every access token is checked against: a
/// token's lifetime passes by the clock the node was given, so a clock a test moves moves it. A host's wall
/// clock is read as it is: the floor that keeps the node's waits from running long after a step back would
/// make tokens, which the outside world's wall time decides, expire for the life of the process.
pub(super) fn wall_clock(clock: &'static NodeClock) -> Arc<dyn Fn() -> SystemTime + Send + Sync> {
    Arc::new(move || system_time(clock.local_wall_now()))
}

/// The reading the token endpoint's limits are decided on: the node's monotonic reading, which is only ever
/// compared with itself, so a step of the host's wall clock neither stops a spent bucket from refilling nor refills it.
pub(super) fn steady_clock(clock: &'static NodeClock) -> Arc<dyn Fn() -> SystemTime + Send + Sync> {
    Arc::new(move || SystemTime::UNIX_EPOCH + clock.local().monotonic_now())
}

/// The time a background warm-up of key sets reads and waits on: the node's clock, so that a clock a test moves
/// moves its retries.
pub(super) fn warmup_clock(clock: &'static NodeClock) -> WarmupClock {
    WarmupClock {
        wall_now: wall_clock(clock),
        wait: Arc::new(move |wait| {
            let until = instant_after(clock.local_now(), wait);
            Box::pin(async move {
                match until {
                    Some(until) => clock.local().sleep_until(until).await,
                    None => std::future::pending().await,
                }
            })
        }),
    }
}

/// The log of the refusals of user tokens, whose interval runs on the node's monotonic reading, so that a clock a
/// test moves moves it.
pub(super) fn refusal_log(clock: Arc<dyn Clock>) -> RefusalLog {
    RefusalLog::new(
        REFUSAL_LOG_INTERVAL,
        Arc::new(move || clock.monotonic_now()),
    )
}

/// What the node's admissions know of its Backend confirming them, whose probe interval runs on the node's
/// monotonic reading, so that a clock a test moves moves it.
pub(super) fn backend_confirmation(clock: Arc<dyn Clock>) -> BackendConfirmation {
    let transitions = refusal_log(Arc::clone(&clock));
    BackendConfirmation::new(Arc::new(move || clock.monotonic_now()), transitions)
}

#[cfg(test)]
#[path = "wall_clock_test.rs"]
mod wall_clock_test;
