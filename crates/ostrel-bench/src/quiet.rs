//! The wait before each run of the remote rig for the calls of the last one to end: the gauge of calls in flight,
//! summed over the nodes, read until it is zero.

use std::time::Duration;

use ostrel_e2e::metrics::parse;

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
pub fn in_flight_of(metrics_texts: &[String]) -> Result<Option<u64>, QuietError> {
    let mut sampler_reporting = false;
    let mut total: u64 = 0;
    for text in metrics_texts {
        for sample in parse(text) {
            if !SAMPLED.contains(&sample.name.as_str()) {
                continue;
            }
            sampler_reporting = true;
            if sample.name != "ostrel_calls_in_flight" {
                continue;
            }
            let value = sample.value;
            let not_a_count = || QuietError::NotACount {
                series: sample.name.clone(),
                value: value.to_string(),
            };
            if !value.is_finite() || value < 0.0 || value.fract() != 0.0 {
                return Err(not_a_count());
            }
            let count: u64 = format!("{value:.0}")
                .parse()
                .map_err(|_bad| not_a_count())?;
            total = total.saturating_add(count);
        }
    }
    Ok(sampler_reporting.then_some(total))
}

/// The four gauges the one node that holds the sampler lease exposes.
const SAMPLED: [&str; 4] = [
    "ostrel_calls_in_flight",
    "ostrel_queue_depth",
    "ostrel_registrations",
    "ostrel_responder_free_credits",
];

/// Reads the calls in flight up to `polls` times, `pace` apart, until one read says none.
pub async fn until_quiet(
    polls: usize,
    pace: Duration,
    mut read: impl AsyncFnMut() -> Result<Option<u64>, String>,
) -> Result<(), QuietError> {
    let mut last = None;
    for poll in 1..=polls {
        last = read().await.map_err(QuietError::Unreadable)?;
        if last == Some(0) {
            return Ok(());
        }
        if poll < polls {
            tokio::time::sleep(pace).await;
        }
    }
    Err(match last {
        Some(last) => QuietError::NeverQuiet { polls, last },
        None => QuietError::NoSampler { polls },
    })
}

#[cfg(test)]
#[path = "quiet_test.rs"]
mod quiet_test;
