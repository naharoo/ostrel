//! The lines told beside a row for what the Backends and the node used over the window the row was measured in.

use crate::per_call::node_cpu_line;
use crate::postgres_reading::Reading as PostgresReading;
use crate::valkey_reading::Reading;

type BoxedError = Box<dyn std::error::Error + Send + Sync>;

/// The clock ticks a node's process used over a window, and how many of them make a second.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NodeCpu {
    pub ticks: u64,
    pub per_second: u64,
}

/// The lines for `row`: what each Backend the rig read used and ran over the window, then, for a section of `calls`
/// calls, the Backend's figures divided by them and the CPU of the node. A Backend or a node the rig did not read
/// has no line.
///
/// # Errors
///
/// A Backend whose counters went back, or a window of no calls.
pub fn window_lines(
    row: &str,
    calls: Option<u64>,
    valkey: Option<&(Reading, Reading)>,
    postgres: Option<&(PostgresReading, PostgresReading)>,
    node: Option<NodeCpu>,
) -> Result<Vec<String>, BoxedError> {
    let mut told = Vec::new();
    if let Some((before, after)) = valkey {
        told.push(after.since(before)?.line(row));
    }
    if let Some((before, after)) = postgres {
        told.push(after.since(before)?.line(row));
    }
    if let (Some(calls), Some((before, after))) = (calls, valkey) {
        told.push(after.since(before)?.per_call_line(row, calls)?);
    }
    if let (Some(calls), Some(node)) = (calls, node) {
        told.push(node_cpu_line(row, node.ticks, node.per_second, calls)?);
    }
    Ok(told)
}

#[cfg(test)]
#[path = "window_lines_test.rs"]
mod window_lines_test;
