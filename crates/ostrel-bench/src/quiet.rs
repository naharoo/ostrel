//! The wait before each run of the remote rig for the calls of the last one to end: the gauge of calls in flight,
//! summed over the nodes, read until it is zero.

use std::time::Duration;

use ostrel_e2e::metrics::{parse, sum};

/// The calls in flight the nodes report together. The gauge is exposed by the one node that holds the sampler lease
/// and by no other, and an op that has no call in flight is not exposed, so a gauge that is absent counts none.
pub fn in_flight_of(metrics_texts: &[String]) -> u64 {
    let total: f64 = metrics_texts
        .iter()
        .map(|text| sum(&parse(text), "ostrel_calls_in_flight", &[]))
        .sum();
    format!("{total:.0}").parse().unwrap_or(0)
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum QuietError {
    #[error("{last} calls were still in flight after {polls} reads of the nodes")]
    NeverQuiet { polls: usize, last: u64 },
    #[error("the calls in flight could not be read: {0}")]
    Unreadable(String),
}

/// Reads the calls in flight up to `polls` times, `pace` apart, until one read says none.
pub async fn until_quiet(
    polls: usize,
    pace: Duration,
    mut read: impl AsyncFnMut() -> Result<u64, String>,
) -> Result<(), QuietError> {
    let mut last = 0;
    for poll in 1..=polls {
        last = read().await.map_err(QuietError::Unreadable)?;
        if last == 0 {
            return Ok(());
        }
        if poll < polls {
            tokio::time::sleep(pace).await;
        }
    }
    Err(QuietError::NeverQuiet { polls, last })
}

#[cfg(test)]
#[path = "quiet_test.rs"]
mod quiet_test;
