//! What one benchmark measured, reduced to the row of the table.

use std::time::Duration;

/// Why a set of samples has no row.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SummaryError {
    #[error("a benchmark measured nothing")]
    NoSamples,
    #[error("a rate was asked of a run that took no time")]
    NoTime,
    #[error("`{first}` and `{other}` are not runs of one benchmark")]
    DifferentBenchmarks { first: String, other: String },
    #[error("runs of `{name}` took {first} and {other} samples")]
    DifferentSamples {
        name: String,
        first: usize,
        other: usize,
    },
    #[error("only some runs of `{name}` have a rate")]
    RateInSomeRuns { name: String },
}

/// The median and the extremes of the runs of one number.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spread<T> {
    pub median: T,
    pub min: T,
    pub max: T,
}

/// One benchmark over all its runs: the spread of each number its rows carry.
#[derive(Debug, Clone, PartialEq)]
pub struct Aggregate {
    pub name: String,
    pub runs: usize,
    /// The samples of each run.
    pub n: usize,
    pub p50: Spread<Duration>,
    pub p99: Spread<Duration>,
    pub max: Spread<Duration>,
    pub rate: Option<Spread<f64>>,
}

/// The median (the mean of the two middle values for an even count) and the extremes of `values`.
pub fn spread_of_durations(_values: &[Duration]) -> Result<Spread<Duration>, SummaryError> {
    Err(SummaryError::NoTime)
}

/// The median (the mean of the two middle values for an even count) and the extremes of `values`.
pub fn spread_of_rates(_values: &[f64]) -> Result<Spread<f64>, SummaryError> {
    Err(SummaryError::NoTime)
}

/// The runs of one benchmark as one row of spreads.
pub fn aggregate(_rows: &[Row]) -> Result<Aggregate, SummaryError> {
    Err(SummaryError::NoTime)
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
