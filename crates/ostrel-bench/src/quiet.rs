//! The wait before each run of the remote rig for the calls of the last one to end: the gauge of calls in flight,
//! summed over the nodes, read until it is zero.

use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum QuietError {
    #[error("{last} calls were still in flight after {polls} reads of the nodes")]
    NeverQuiet { polls: usize, last: u64 },
    #[error(
        "no node exposed the sampled gauges in {polls} reads of the nodes: the calls in flight cannot be told"
    )]
    NoSampler { polls: usize },
    #[error("the series `{series}` reads {value}, which is not a count of calls")]
    NotACount { series: String, value: String },
    #[error("the calls in flight could not be read: {0}")]
    Unreadable(String),
}

/// The calls in flight the nodes report together, or none where no node exposes any of the four gauges the sampler
/// writes (so nobody can say), or an error for a value that is no count.
///
/// The gauges are exposed by the one node that holds the sampler lease and by no other, and an op that has no call
/// in flight is not exposed: so `ostrel_calls_in_flight` absent reads zero only where another sampled gauge shows
/// the sampler is reporting.
pub fn in_flight_of(_metrics_texts: &[String]) -> Result<Option<u64>, QuietError> {
    Ok(None)
}

/// Reads the calls in flight up to `polls` times, `pace` apart, until one read says none.
pub async fn until_quiet(
    _polls: usize,
    _pace: Duration,
    _read: impl AsyncFnMut() -> Result<Option<u64>, String>,
) -> Result<(), QuietError> {
    Err(QuietError::Unreadable("not read".to_owned()))
}

#[cfg(test)]
#[path = "quiet_test.rs"]
mod quiet_test;
