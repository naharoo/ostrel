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

/// The calls in flight the nodes report together, or none where no node shows a registration the run made (so the
/// sampler is not known to be reporting for the run), or an error for a value that is no count.
///
/// An op with no call in flight has no `ostrel_calls_in_flight` series, so that series cannot be required: its
/// absence reads zero only beside a series of the same sampling that the run itself made present, and that is
/// `ostrel_registrations` of the Responders the run started before it asked.
pub fn in_flight_of(metrics_texts: &[String]) -> Result<Option<u64>, QuietError> {
    let mut sampler_reporting = false;
    let mut total: u64 = 0;
    for text in metrics_texts {
        for sample in parse(text) {
            if sample.name == "ostrel_registrations" && sample.value > 0.0 {
                sampler_reporting = true;
            }
            if sample.name != "ostrel_calls_in_flight" {
                continue;
            }
            sampler_reporting = true;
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
