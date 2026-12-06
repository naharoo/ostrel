//! Counting the passes a node's reapers and sweepers began, from its metrics.

use crate::metrics::parse;

const REAPER_PASSES: &str = "ostrel_reaper_passes_total";
const SWEEPER_PASSES: &str = "ostrel_sweeper_passes_total";

/// How many passes of the reaper of `kind` the node whose `/metrics` answered `text` has made whose claim the
/// Backend answered: a pass whose claim failed had no chance to handle anything and is not counted. A node's
/// reaper of one kind runs one pass at a time, so once it reads `n` more than it did at a call, the pass that
/// was the `n`th after the call has claimed what was due.
pub fn passes_begun(text: &str, kind: &str) -> usize {
    counted(text, REAPER_PASSES, kind)
}

/// How many passes of the sweeper of `kind` the Backend answered; it reads as [`passes_begun`] does.
pub fn sweeps_begun(text: &str, kind: &str) -> usize {
    counted(text, SWEEPER_PASSES, kind)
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
