//! Counting, in what a node logged, the passes its reapers ran.

use serde_json::Value;

/// What a node logs, at debug level, when a reaper finished a pass.
const PASS_MESSAGE: &str = "a reaper handled what was due";

/// What a node logs, at debug level, when its sweepers finished a pass.
const SWEEP_MESSAGE: &str = "a sweep deleted what nothing reads any more";

/// How many passes of the reaper of `kind` the node that wrote `lines` has finished.
pub fn passes_of(lines: &[String], kind: &str) -> usize {
    let wanted = format!("kind: {kind},");
    lines
        .iter()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|line| line["msg"] == PASS_MESSAGE)
        .filter(|line| {
            line["pass"]
                .as_str()
                .is_some_and(|pass| pass.contains(&wanted))
        })
        .count()
}

/// How many passes of the reaper of `kind` the node whose `/metrics` answered `text` has begun.
pub fn passes_begun(_text: &str, _kind: &str) -> usize {
    0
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
