//! The jitter that keeps the housekeeping loops of a cluster's nodes from falling into one rhythm.

use std::num::NonZeroU64;
use std::time::Duration;

use ostrel_backend::Clock;

use crate::node_clock::instant_after;

/// How far a jittered wait may fall either side of its interval, as a percentage of that interval.
const JITTER_PERCENT: u128 = 20;

/// Which wait of an interval's jitter a housekeeping loop takes: a draw answering a number below the bound it
/// is given, in microseconds. A number at or above the bound wraps, so no draw leaves the jitter.
pub struct IntervalJitter<'a> {
    pub below: &'a dyn Fn(NonZeroU64) -> u64,
}

impl IntervalJitter<'static> {
    /// Every wait the jitter holds with the same probability.
    pub const UNIFORM: Self = Self { below: &uniform };
}

fn uniform(bound: NonZeroU64) -> u64 {
    rand::random_range(0..bound.get())
}

/// How long a loop of `interval` waits before its next pass: the interval moved by up to a fifth of itself in
/// either direction. The draw is made afresh for every wait, which is what keeps the nodes of a cluster from
/// claiming and sweeping in step. An interval no jitter fits around saturates at the longest wait, rather than
/// wrapping into a short one that would turn a loop into a spin.
pub fn jittered(interval: Duration, jitter: &IntervalJitter<'_>) -> Duration {
    let micros = interval.as_micros();
    let reach = micros.saturating_mul(JITTER_PERCENT) / 100;
    let waits = reach.saturating_mul(2).saturating_add(1);
    let bound =
        NonZeroU64::new(u64::try_from(waits).unwrap_or(u64::MAX)).unwrap_or(NonZeroU64::MIN);
    let drawn = u128::from((jitter.below)(bound) % bound);
    let shortest = micros.saturating_sub(reach);
    Duration::from_micros(u64::try_from(shortest.saturating_add(drawn)).unwrap_or(u64::MAX))
}

/// Waits on `clock` for a jittered `interval` from its reading now. A wait that would end past the largest time
/// there is never ends.
pub async fn wait_a_jittered(clock: &dyn Clock, interval: Duration, jitter: &IntervalJitter<'_>) {
    match instant_after(clock.now(), jittered(interval, jitter)) {
        Some(until) => clock.sleep_until(until).await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
#[path = "jitter_test.rs"]
mod jitter_test;
