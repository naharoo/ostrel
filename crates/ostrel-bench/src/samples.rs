//! What one benchmark measured, reduced to the row of the table.

use std::time::Duration;

/// Why a set of samples has no row.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SummaryError {
    #[error("a benchmark measured nothing")]
    NoSamples,
    #[error("a rate was asked of a run that took no time")]
    NoTime,
}

/// One benchmark: its name, how many samples it took and what they say.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub name: String,
    pub n: usize,
    pub p50: Duration,
    pub p99: Duration,
    pub max: Duration,
    /// Samples per second over the time the run took, for a benchmark that has one.
    pub rate: Option<f64>,
}

/// The row of `samples`, with a rate when `over` says how long the run took.
///
/// A percentile is the smallest sample that is at least that share of them.
pub fn summarize(
    name: &str,
    samples: &[Duration],
    over: Option<Duration>,
) -> Result<Row, SummaryError> {
    let mut sorted = samples.to_vec();
    sorted.sort_unstable();
    let n = sorted.len();
    let max = *sorted.last().ok_or(SummaryError::NoSamples)?;
    let rate = match over {
        None => None,
        Some(took) if took.is_zero() => return Err(SummaryError::NoTime),
        Some(took) => Some(rate_of(n, took)),
    };
    Ok(Row {
        name: name.to_owned(),
        n,
        p50: percentile(&sorted, 50),
        p99: percentile(&sorted, 99),
        max,
        rate,
    })
}

#[expect(
    clippy::cast_precision_loss,
    reason = "a sample count far below 2^52 is exact as a float"
)]
fn rate_of(samples: usize, took: Duration) -> f64 {
    samples as f64 / took.as_secs_f64()
}

fn percentile(sorted: &[Duration], share: usize) -> Duration {
    let rank = (share * sorted.len()).div_ceil(100).max(1);
    sorted.get(rank - 1).copied().unwrap_or(Duration::ZERO)
}

#[cfg(test)]
#[path = "samples_test.rs"]
mod samples_test;
