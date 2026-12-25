//! What a local Postgres says it used and ran over a row, for the rows of the record that start their own server: its
//! own counters (`pg_stat_database`, `pg_stat_statements`) and the CPU its container's cgroup counted. The remote rig
//! starts no server and has no cgroup of its server to read, so it takes no reading and its rows say none.
//!
//! The counters of `pg_stat_database` are flushed by each backend lazily, so the last moments of a window may be
//! missing from them; `pg_stat_statements` and the cgroup are exact at the moment they are read.

use ostrel_e2e::postgres::{PostgresStack, PostgresUnavailable};

/// The columns of one reading, in the order [`Reading::parse`] takes them: the statements of this harness's own reads
/// are left out of the statement counters.
pub const READING_SQL: &str = "SELECT d.xact_commit, d.xact_rollback, d.tup_inserted, d.tup_updated, d.tup_deleted, \
     d.blks_read, d.blks_hit, \
     coalesce((SELECT sum(calls) FROM pg_stat_statements s WHERE s.dbid = d.datid AND s.query NOT LIKE '%pg_stat_%'), 0)::bigint, \
     (coalesce((SELECT sum(total_exec_time) FROM pg_stat_statements s WHERE s.dbid = d.datid AND s.query NOT LIKE '%pg_stat_%'), 0) * 1000)::bigint \
     FROM pg_stat_database d WHERE d.datname = current_database()";

const ENABLE_STATEMENTS: &str = "CREATE EXTENSION IF NOT EXISTS pg_stat_statements";

const COLUMNS: usize = 9;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReadingError {
    #[error("the reading of the server has {got} columns, not {COLUMNS}: the row is not measured")]
    Columns { got: usize },
    #[error("`{0}` is not a number in the reading of the server: the row is not measured")]
    NotANumber(String),
    #[error(
        "the `{0}` counter is lower than in the earlier reading: the server restarted or its statistics were reset"
    )]
    WentBack(&'static str),
    #[error("the server did not answer its reading: {0}")]
    Server(String),
}

impl From<PostgresUnavailable> for ReadingError {
    fn from(error: PostgresUnavailable) -> Self {
        Self::Server(error.to_string())
    }
}

/// What the server had counted at one moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    counters: [u64; COLUMNS],
    cpu_micros: u64,
}

/// What the server counted between two readings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delta {
    pub commits: u64,
    pub rollbacks: u64,
    pub inserted: u64,
    pub updated: u64,
    pub deleted: u64,
    pub blocks_read: u64,
    pub blocks_hit: u64,
    pub statements: u64,
    pub statement_micros: u64,
    pub cpu_micros: u64,
}

const COUNTERS: [&str; COLUMNS] = [
    "commits",
    "rollbacks",
    "inserted",
    "updated",
    "deleted",
    "blocks read",
    "blocks hit",
    "statements",
    "statement time",
];

impl Reading {
    /// The reading the row of [`READING_SQL`] and the CPU of the container make.
    ///
    /// # Errors
    ///
    /// When the row does not have the columns, or one is no number.
    pub fn parse(row: &str, cpu_micros: u64) -> Result<Self, ReadingError> {
        let row = row.trim();
        let columns: Vec<&str> = if row.is_empty() {
            Vec::new()
        } else {
            row.split('|').collect()
        };
        if columns.len() != COLUMNS {
            return Err(ReadingError::Columns { got: columns.len() });
        }
        let mut counters = [0; COLUMNS];
        for (counter, column) in counters.iter_mut().zip(columns) {
            *counter = column
                .trim()
                .parse()
                .map_err(|_not_a_number| ReadingError::NotANumber(column.to_owned()))?;
        }
        Ok(Self {
            counters,
            cpu_micros,
        })
    }

    /// What the server counted after `earlier` was read.
    ///
    /// # Errors
    ///
    /// When a counter is lower than it was: the server restarted or its statistics were reset.
    pub fn since(&self, earlier: &Self) -> Result<Delta, ReadingError> {
        let mut between = [0; COLUMNS];
        let counters = self.counters.iter().zip(&earlier.counters);
        for ((slot, (now, then)), name) in between.iter_mut().zip(counters).zip(COUNTERS) {
            *slot = now.checked_sub(*then).ok_or(ReadingError::WentBack(name))?;
        }
        let [
            commits,
            rollbacks,
            inserted,
            updated,
            deleted,
            blocks_read,
            blocks_hit,
            statements,
            statement_micros,
        ] = between;
        Ok(Delta {
            commits,
            rollbacks,
            inserted,
            updated,
            deleted,
            blocks_read,
            blocks_hit,
            statements,
            statement_micros,
            cpu_micros: self
                .cpu_micros
                .checked_sub(earlier.cpu_micros)
                .ok_or(ReadingError::WentBack("cpu"))?,
        })
    }
}

impl Delta {
    /// The line told beside the row `over` that the difference measured.
    #[must_use]
    pub fn line(&self, over: &str) -> String {
        format!(
            "postgres over {over}: CPU {} ms; {} commits, {} rollbacks; rows {} inserted, {} updated, {} deleted; blocks {} hit, {} read (pg_stat_database); {} statements in {} ms (pg_stat_statements)",
            self.cpu_micros / 1_000,
            self.commits,
            self.rollbacks,
            self.inserted,
            self.updated,
            self.deleted,
            self.blocks_hit,
            self.blocks_read,
            self.statements,
            self.statement_micros / 1_000,
        )
    }
}

/// What `stack`'s server has counted and its container has used so far.
///
/// # Errors
///
/// When the server or its container cannot be asked, or the answer is not a reading.
pub async fn read(stack: &PostgresStack) -> Result<Reading, ReadingError> {
    stack.sql(ENABLE_STATEMENTS).await?;
    let row = stack.sql(READING_SQL).await?;
    Reading::parse(&row, stack.cgroup_cpu_micros().await?)
}

#[cfg(test)]
#[path = "postgres_reading_test.rs"]
mod postgres_reading_test;
