//! Counting the passes a node's reapers began, from its metrics, and the passes its sweepers ran, from its log.

use serde_json::Value;

use crate::metrics::parse;

const PASSES_SAMPLE: &str = "ostrel_reaper_passes_total";

/// What a node logs, at debug level, when its sweepers finished a pass.
const SWEEP_MESSAGE: &str = "a sweep deleted what nothing reads any more";

/// How many passes of the reaper of `kind` the node whose `/metrics` answered `text` has begun. The counter
/// counts a pass as it begins and a node's reaper of one kind runs one pass at a time, so once it reads `n` more
/// than it did at a call, the pass that was the `n`th after the call has ended.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a counter reads as a whole number that is never negative, and a test node never runs 2^64 passes"
)]
pub fn passes_begun(text: &str, kind: &str) -> usize {
    parse(text)
        .iter()
        .filter(|sample| sample.name == PASSES_SAMPLE && sample.label("kind") == Some(kind))
        .map(|sample| sample.value as usize)
        .sum()
}

/// How many passes the sweepers of the node that wrote `lines` have finished.
pub fn sweep_passes(lines: &[String]) -> usize {
    lines
        .iter()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|line| line["msg"] == SWEEP_MESSAGE)
        .count()
}

#[cfg(test)]
#[path = "reaper_passes_test.rs"]
mod reaper_passes_test;
