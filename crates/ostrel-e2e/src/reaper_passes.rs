//! Counting, in what a node logged, the passes its reapers ran.

/// How many passes of the reaper of `kind` the node that wrote `lines` has finished.
pub fn passes_of(_lines: &[String], _kind: &str) -> usize {
    0
}

#[cfg(test)]
#[path = "reaper_passes_test.rs"]
mod reaper_passes_test;
