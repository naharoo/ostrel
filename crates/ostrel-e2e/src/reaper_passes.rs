//! Counting the passes a node's reapers and sweepers made, from its metrics.

use std::time::Duration;

use ostrel_core::sweepers::NATIVE_EXPIRY_FACTOR;

use crate::metrics::parse;

const REAPER_PASSES: &str = "ostrel_reaper_passes_total";
const SWEEPER_PASSES: &str = "ostrel_sweeper_passes_total";

/// How many passes of the reaper of `kind` the node whose `/metrics` answered `text` has made that are over: the
/// claim was answered and every entry it claimed was handled. A pass whose claim failed had no chance to handle
/// anything and is not counted. A node's reaper of one kind runs one pass at a time, so once it reads `n` more
/// than it did at a call, the `n`th pass after the call claimed after it and has handled what it claimed; the
/// first of the `n` may have claimed before the call, which is why two passes order a claim after a call.
pub fn passes_over(text: &str, kind: &str) -> usize {
    counted(text, REAPER_PASSES, kind)
}

/// How many passes of the sweeper of `kind` the Backend answered; it reads as [`passes_over`] does.
pub fn sweeps_over(text: &str, kind: &str) -> usize {
    counted(text, SWEEPER_PASSES, kind)
}

/// The longest a reaper waits between two passes: its interval and the fifth of it that its jitter adds.
pub fn longest_reaper_wait(interval: Duration) -> Duration {
    interval.saturating_add(interval / 5)
}

/// The longest a sweeper waits between two passes on a Backend that expires its own records, as Redis does.
pub fn longest_sweeper_wait(interval: Duration) -> Duration {
    longest_reaper_wait(interval.saturating_mul(NATIVE_EXPIRY_FACTOR))
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a counter reads as a whole number that is never negative, and a test node never runs 2^64 passes"
)]
fn counted(text: &str, name: &str, kind: &str) -> usize {
    parse(text)
        .iter()
        .filter(|sample| sample.name == name && sample.label("kind") == Some(kind))
        .map(|sample| sample.value as usize)
        .sum()
}

#[cfg(test)]
#[path = "reaper_passes_test.rs"]
mod reaper_passes_test;
