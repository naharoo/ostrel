//! Where the time of unary calls goes on Postgres: what the server counted per function of the Backend over a
//! window (`pg_stat_user_functions`, which needs `track_functions = all`), told per call beside the CPU of the node
//! and of the server's container.
//!
//! `pg_stat_statements` counts the statements of a call, not the steps inside a function, so the functions are
//! the finest grain the server tells; their own time is what a function ran apart from the functions it called.

use std::collections::BTreeMap;
use std::time::Duration;

use crate::decomposition::CpuMicros;
use crate::postgres_reading::Delta;

/// One row for each function of the Backend: its name, the calls, the time with what it called and its own time, the
/// times in microseconds.
pub const FUNCTIONS_SQL: &str = "SELECT funcname, calls, (total_time * 1000)::bigint, (self_time * 1000)::bigint \
     FROM pg_stat_user_functions ORDER BY funcname";

const COLUMNS: usize = 4;
const MICROS_PER_SECOND: f64 = 1_000_000.0;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FunctionsError {
    #[error("a row of the functions has {got} columns, not {COLUMNS}: the row is not measured")]
    Columns { got: usize },
    #[error("`{0}` is not a number in the functions of the server: the row is not measured")]
    NotANumber(String),
    #[error(
        "the counters of `{0}` are lower than in the earlier reading: the server restarted or its statistics were reset"
    )]
    WentBack(String),
    #[error("a window of no calls tells nothing per call")]
    NoCalls,
}

/// What the server counted of one function over a window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionCost {
    pub name: String,
    pub calls: u64,
    pub total_micros: u64,
    pub self_micros: u64,
}

/// What the server had counted of each function at one moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FunctionsReading {
    rows: BTreeMap<String, [u64; 3]>,
}

impl FunctionsReading {
    /// The reading the rows of [`FUNCTIONS_SQL`] make.
    ///
    /// # Errors
    ///
    /// When a row does not have its columns, or a counter is no number.
    pub fn parse(rows: &str) -> Result<Self, FunctionsError> {
        let mut parsed = BTreeMap::new();
        for row in rows.lines().filter(|row| !row.trim().is_empty()) {
            let columns: Vec<&str> = row.split('|').collect();
            let [name, counters @ ..] = columns.as_slice() else {
                return Err(FunctionsError::Columns { got: 0 });
            };
            if columns.len() != COLUMNS {
                return Err(FunctionsError::Columns { got: columns.len() });
            }
            let mut numbers = [0; 3];
            for (number, column) in numbers.iter_mut().zip(counters) {
                *number = column
                    .trim()
                    .parse()
                    .map_err(|_not_a_number| FunctionsError::NotANumber((*column).to_owned()))?;
            }
            parsed.insert((*name).to_owned(), numbers);
        }
        Ok(Self { rows: parsed })
    }

    /// What each function counted after `earlier` was read, the one with the most own time first; a function that
    /// was not called is left out.
    ///
    /// # Errors
    ///
    /// When a counter is lower than it was.
    pub fn since(&self, earlier: &Self) -> Result<Vec<FunctionCost>, FunctionsError> {
        let mut costs = Vec::new();
        for (name, now) in &self.rows {
            let then = earlier.rows.get(name).copied().unwrap_or([0; 3]);
            let went_back = || FunctionsError::WentBack(name.clone());
            let calls = now[0].checked_sub(then[0]).ok_or_else(went_back)?;
            let total_micros = now[1].checked_sub(then[1]).ok_or_else(went_back)?;
            let self_micros = now[2].checked_sub(then[2]).ok_or_else(went_back)?;
            if calls > 0 {
                costs.push(FunctionCost {
                    name: name.clone(),
                    calls,
                    total_micros,
                    self_micros,
                });
            }
        }
        costs.sort_by(|a, b| {
            b.self_micros
                .cmp(&a.self_micros)
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(costs)
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "counters of a window are far below the 2^53 an f64 holds exactly"
)]
fn ratio(amount: u64, calls: u64) -> f64 {
    amount as f64 / calls as f64
}

/// The window told per call: the node, the server's container, the commits and statements, and each function.
///
/// # Errors
///
/// When the window has no calls.
#[expect(
    clippy::cast_precision_loss,
    reason = "CPU counts and microseconds of a window are far below the 2^53 an f64 holds exactly"
)]
pub fn lines(
    calls: u64,
    wall: Duration,
    node: CpuMicros,
    node_cpus: usize,
    postgres: &Delta,
    functions: &[FunctionCost],
) -> Result<Vec<String>, FunctionsError> {
    if calls == 0 {
        return Err(FunctionsError::NoCalls);
    }
    let wall_micros = wall.as_secs_f64() * MICROS_PER_SECOND;
    let per_call_ms = |micros: u64| ratio(micros, calls) / 1_000.0;
    let node_cores = node.total() as f64 / wall_micros;
    let server_cores = postgres.cpu_micros as f64 / wall_micros;
    let mut told = vec![
        format!(
            "node cpu: {:.3} ms user + {:.3} ms system per call; {node_cores:.2} CPUs of its {node_cpus} busy over the {:.3} s window ({:.0}%)",
            per_call_ms(node.user),
            per_call_ms(node.system),
            wall.as_secs_f64(),
            node_cores / node_cpus as f64 * 100.0,
        ),
        format!(
            "postgres cpu: {:.3} ms per call; {server_cores:.2} CPUs busy over the window",
            per_call_ms(postgres.cpu_micros),
        ),
        format!(
            "postgres commits per call: {:.2}; every transition calls pg_notify, and a commit that notifies takes the notify-queue lock, whether or not a node listens (ADR 1322)",
            ratio(postgres.commits, calls),
        ),
        format!(
            "postgres statements per call: {:.2} (pg_stat_statements)",
            ratio(postgres.statements, calls),
        ),
    ];
    let mut own = 0;
    for function in functions {
        own += function.self_micros;
        told.push(format!(
            "postgres function {}: {:.2} per call, {:.1} us of its own time per call, {:.1} us with what it calls",
            function.name,
            ratio(function.calls, calls),
            ratio(function.self_micros, calls),
            ratio(function.total_micros, calls),
        ));
    }
    told.push(format!(
        "postgres functions together: {:.1} us of their own time per call (track_functions counts the functions of the Backend, not the statements between them)",
        ratio(own, calls),
    ));
    Ok(told)
}

#[cfg(test)]
#[path = "postgres_functions_test.rs"]
mod postgres_functions_test;
