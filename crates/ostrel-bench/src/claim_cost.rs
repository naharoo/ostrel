//! What one claim costs the Backend when many attempts of an unlimited op already run in its group: the scripts the
//! claim ran, the commands they ran and the time they took, read from the Backend's own command counters over the
//! one claim.

use crate::command_stats::{CommandStats, CommandStatsError};
use crate::valkey_reading::ReadingError;

/// The counts of running attempts the benchmark measures when the command line names none, besides the row with none.
pub const DEFAULT_RUNNING: [usize; 2] = [1_000, 10_000];

/// The commands that read the counters or start a script and so are not what a script did.
const BOOKKEEPING: [&str; 3] = ["info", "evalsha", "eval"];

/// Why a claim has no cost to tell.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ClaimCostError {
    #[error("the Backend's counters could not be read: {0}")]
    Read(ReadingError),
    #[error("the command counters of the Backend: {0}")]
    Commands(CommandStatsError),
    #[error("the claim ran no script between the two readings: the window did not see it")]
    NoScript,
    #[error("a median needs at least one claim")]
    NoWindows,
}

/// What the Backend ran while one claim was made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClaimWindow {
    /// How many scripts were started.
    pub scripts: u64,
    /// How many commands the scripts ran, the `INFO` that read the counters and the scripts' own start left out.
    pub commands: u64,
    /// The microseconds the scripts took in all, the commands they ran included.
    pub script_usec: u64,
}

impl ClaimWindow {
    /// What ran between two `INFO commandstats` reports.
    ///
    /// # Errors
    ///
    /// A report that is none, counters that went back, or a window in which no script ran: a claim that no script
    /// served is a window that missed it, and is never a cost of zero.
    pub fn between(before: &str, after: &str) -> Result<Self, ClaimCostError> {
        let before = CommandStats::parse(before).map_err(ClaimCostError::Commands)?;
        let after = CommandStats::parse(after).map_err(ClaimCostError::Commands)?;
        let ran = after.since(&before).map_err(ClaimCostError::Commands)?;
        let mut window = Self {
            scripts: 0,
            commands: 0,
            script_usec: 0,
        };
        for (name, stat) in ran.iter() {
            if name == "info" {
                continue;
            }
            if matches!(name, "evalsha" | "eval") {
                window.scripts += stat.calls;
                window.script_usec += stat.usec;
            } else if !BOOKKEEPING.contains(&name) {
                window.commands += stat.calls;
            }
        }
        if window.scripts == 0 {
            return Err(ClaimCostError::NoScript);
        }
        Ok(window)
    }
}

/// What `claim` ran, read from the counters before and after it: the window and what `claim` answered. A reading that
/// fails fails the row, and the claim is not run when the first one does.
///
/// # Errors
///
/// A reading that fails or cannot be parsed, or a claim no script served.
pub async fn claim_window<T>(
    read: impl AsyncFn() -> Result<String, ReadingError>,
    claim: impl Future<Output = T>,
) -> Result<(ClaimWindow, T), ClaimCostError> {
    let before = read().await.map_err(ClaimCostError::Read)?;
    let answer = claim.await;
    let after = read().await.map_err(ClaimCostError::Read)?;
    Ok((ClaimWindow::between(&before, &after)?, answer))
}

/// Why a list of counts of running attempts is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CountError {
    #[error("`--running-attempts` names no count")]
    Empty,
    #[error("`--running-attempts` has `{0}`, which is not a number")]
    NotANumber(String),
    #[error("`--running-attempts` has {0}: a count of running attempts cannot be negative")]
    Negative(String),
    #[error(
        "`--running-attempts` has a zero: the row with no running attempt is always measured, name only the counts above it"
    )]
    Zero,
    #[error("`--running-attempts` names {0} twice")]
    Twice(usize),
}

/// The counts a comma-separated list names, in the order given.
///
/// # Errors
///
/// A list that names none, or a count that is no number, is negative, is zero or is named twice.
pub fn counts_of(list: &str) -> Result<Vec<usize>, CountError> {
    if list.trim().is_empty() {
        return Err(CountError::Empty);
    }
    let mut counts = Vec::new();
    for text in list.split(',').map(str::trim) {
        let count = match text.parse::<i64>() {
            Err(_not_a_number) => return Err(CountError::NotANumber(text.to_owned())),
            Ok(negative) if negative < 0 => return Err(CountError::Negative(text.to_owned())),
            Ok(0) => return Err(CountError::Zero),
            Ok(count) => usize::try_from(count)
                .map_err(|_too_large| CountError::NotANumber(text.to_owned()))?,
        };
        if counts.contains(&count) {
            return Err(CountError::Twice(count));
        }
        counts.push(count);
    }
    Ok(counts)
}

/// The counts to measure: none running first, then the ones named.
#[must_use]
pub fn measured(named: &[usize]) -> Vec<usize> {
    std::iter::once(0).chain(named.iter().copied()).collect()
}

/// The name of the row of a claim made while `running` attempts run in its group.
#[must_use]
pub fn row_name(running: usize) -> String {
    let attempts = if running == 1 { "attempt" } else { "attempts" };
    format!("claim with {running} running {attempts}")
}

fn middle(mut values: Vec<u64>) -> u64 {
    values.sort_unstable();
    let half = values.len() / 2;
    match (values.get(half.wrapping_sub(1)), values.get(half)) {
        (Some(&low), Some(&high)) if values.len().is_multiple_of(2) => low + (high - low) / 2,
        (_, Some(&value)) => value,
        _else => 0,
    }
}

/// The median of each figure of `windows`, each alone.
///
/// # Errors
///
/// No window at all.
pub fn median_of(windows: &[ClaimWindow]) -> Result<ClaimWindow, ClaimCostError> {
    if windows.is_empty() {
        return Err(ClaimCostError::NoWindows);
    }
    let of = |pick: fn(&ClaimWindow) -> u64| middle(windows.iter().map(pick).collect());
    Ok(ClaimWindow {
        scripts: of(|window| window.scripts),
        commands: of(|window| window.commands),
        script_usec: of(|window| window.script_usec),
    })
}

/// The line that tells what the claims made while `running` attempts ran cost the Backend.
///
/// # Errors
///
/// No window at all.
pub fn window_line(running: usize, windows: &[ClaimWindow]) -> Result<String, ClaimCostError> {
    let median = median_of(windows)?;
    Ok(format!(
        "{}: median of {} claims: {} scripts, {} commands, {} us of script time",
        row_name(running),
        windows.len(),
        median.scripts,
        median.commands,
        median.script_usec
    ))
}

#[cfg(test)]
#[path = "claim_cost_test.rs"]
mod claim_cost_test;
