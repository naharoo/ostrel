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
    /// Whether the calls of the row entered the nodes in turn, in every run.
    pub spread_over_nodes: bool,
}

/// The median (the mean of the two middle values for an even count) and the extremes of `values`.
pub fn spread_of_durations(values: &[Duration]) -> Result<Spread<Duration>, SummaryError> {
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let (min, max) = ends(&sorted)?;
    let median = match middle(&sorted) {
        Middle::One(value) => value,
        Middle::Two(low, high) => low + high.saturating_sub(low) / 2,
    };
    Ok(Spread { median, min, max })
}

/// The median (the mean of the two middle values for an even count) and the extremes of `values`.
pub fn spread_of_rates(values: &[f64]) -> Result<Spread<f64>, SummaryError> {
    let mut sorted = values.to_vec();
    sorted.sort_unstable_by(f64::total_cmp);
    let (min, max) = ends(&sorted)?;
    let median = match middle(&sorted) {
        Middle::One(value) => value,
        Middle::Two(low, high) => f64::midpoint(low, high),
    };
    Ok(Spread { median, min, max })
}

/// The rows of the runs grouped by name, in the order the names first appeared across the runs.
pub fn by_name(runs: &[Vec<Row>]) -> Vec<(String, Vec<Row>)> {
    let mut grouped: Vec<(String, Vec<Row>)> = Vec::new();
    for row in runs.iter().flatten() {
        match grouped.iter_mut().find(|(name, _)| *name == row.name) {
            Some((_, rows)) => rows.push(row.clone()),
            None => grouped.push((row.name.clone(), vec![row.clone()])),
        }
    }
    grouped
}

/// The runs of one benchmark as one row of spreads.
pub fn aggregate(rows: &[Row]) -> Result<Aggregate, SummaryError> {
    let first = rows.first().ok_or(SummaryError::NoSamples)?;
    for row in rows {
        if row.name != first.name {
            return Err(SummaryError::DifferentBenchmarks {
                first: first.name.clone(),
                other: row.name.clone(),
            });
        }
        if row.n != first.n {
            return Err(SummaryError::DifferentSamples {
                name: first.name.clone(),
                first: first.n,
                other: row.n,
            });
        }
        if row.rate.is_some() != first.rate.is_some() {
            return Err(SummaryError::RateInSomeRuns {
                name: first.name.clone(),
            });
        }
    }
    let of = |pick: fn(&Row) -> Duration| {
        spread_of_durations(&rows.iter().map(pick).collect::<Vec<_>>())
    };
    let rates: Vec<f64> = rows.iter().filter_map(|row| row.rate).collect();
    Ok(Aggregate {
        name: first.name.clone(),
        runs: rows.len(),
        n: first.n,
        p50: of(|row| row.p50)?,
        p99: of(|row| row.p99)?,
        max: of(|row| row.max)?,
        rate: if first.rate.is_some() {
            Some(spread_of_rates(&rates)?)
        } else {
            None
        },
        spread_over_nodes: rows.iter().all(|row| row.spread_over_nodes),
    })
}

enum Middle<T> {
    One(T),
    Two(T, T),
}

fn middle<T: Copy>(sorted: &[T]) -> Middle<T> {
    let half = sorted.len() / 2;
    match (sorted.get(half.wrapping_sub(1)), sorted.get(half)) {
        (Some(&low), Some(&high)) if sorted.len().is_multiple_of(2) => Middle::Two(low, high),
        (_, Some(&value)) => Middle::One(value),
        _else => unreachable!("a sorted slice with a first value has a middle one"),
    }
}

fn ends<T: Copy>(sorted: &[T]) -> Result<(T, T), SummaryError> {
    match (sorted.first(), sorted.last()) {
        (Some(&min), Some(&max)) => Ok((min, max)),
        _else => Err(SummaryError::NoSamples),
    }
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
    /// Whether the calls this row timed entered the nodes in turn, so that a node saw a share of its rate.
    pub spread_over_nodes: bool,
}

impl Row {
    /// This row, whose calls entered the nodes in turn.
    #[must_use]
    pub fn spread_over_nodes(self) -> Self {
        Self {
            spread_over_nodes: true,
            ..self
        }
    }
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
        spread_over_nodes: false,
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
