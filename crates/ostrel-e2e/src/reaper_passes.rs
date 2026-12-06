//! Counting, in what a node logged, the passes its reapers ran.

use serde_json::Value;

/// What a node logs, at debug level, when a reaper finished a pass.
const PASS_MESSAGE: &str = "a reaper handled what was due";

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

#[cfg(test)]
#[path = "reaper_passes_test.rs"]
mod reaper_passes_test;
