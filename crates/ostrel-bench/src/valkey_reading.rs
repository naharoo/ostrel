//! What the Backend's own `INFO` says it used over a row: its CPU and the commands it ran.

use crate::command_stats::{CommandStats, CommandStatsError};
use crate::decomposition::{CpuError, CpuMicros, RedisCpuError, parse_redis_cpu, section_of};
use crate::per_call::{PerCallError, tenths};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ReadingError {
    #[error("the INFO report of the Backend has no {0} section: the row is not measured")]
    NoSection(&'static str),
    #[error("the CPU of the Backend: {0}")]
    Cpu(CpuError),
    #[error("the CPU report of the Backend: {0}")]
    CpuReport(RedisCpuError),
    #[error("the command counters of the Backend: {0}")]
    Commands(CommandStatsError),
    #[error("the Backend url is not one: {0}")]
    Url(String),
    #[error("the Backend did not answer INFO: {0}")]
    Backend(String),
}

/// A connection to the Backend that reads its `INFO`, opened once so that what opening it ran is not counted in a
/// window it reads the edges of.
pub async fn connect(url: &str) -> Result<redis::aio::MultiplexedConnection, ReadingError> {
    ostrel_backend_redis::name_ring_as_process_default_provider();
    let client = redis::Client::open(url).map_err(|error| ReadingError::Url(error.to_string()))?;
    client
        .get_multiplexed_async_connection()
        .await
        .map_err(|error| ReadingError::Backend(error.to_string()))
}

/// The `INFO` report of `section` (`everything` for all of them), read over `connection`. A report that is empty is a
/// Backend that does not know the section, and fails.
pub async fn info_over(
    connection: &mut redis::aio::MultiplexedConnection,
    section: &'static str,
) -> Result<String, ReadingError> {
    let report: String = redis::cmd("INFO")
        .arg(section)
        .query_async(connection)
        .await
        .map_err(|error| ReadingError::Backend(error.to_string()))?;
    if report.trim().is_empty() {
        return Err(ReadingError::NoSection(section));
    }
    Ok(report)
}

/// The `INFO` report of `section` (`everything` for all of them), read over a connection of its own.
pub async fn info_of(url: &str, section: &'static str) -> Result<String, ReadingError> {
    info_over(&mut connect(url).await?, section).await
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    cpu: CpuMicros,
    commands: CommandStats,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delta {
    pub cpu: CpuMicros,
    pub calls: u64,
    pub usec: u64,
    /// How many scripts started.
    pub scripts: u64,
    /// How many commands ran besides the starts of scripts and the `INFO` that read the counters.
    pub commands: u64,
    /// The microseconds the scripts took in all.
    pub script_usec: u64,
}

impl Reading {
    /// The CPU and the command counters of an `INFO everything` report; a report that lacks either fails, so
    /// that no row is told with a zero for a Backend that could not be read.
    pub fn parse(report: &str) -> Result<Self, ReadingError> {
        let cpu = section_of(report, "CPU").ok_or(ReadingError::NoSection("CPU"))?;
        let commands =
            section_of(report, "Commandstats").ok_or(ReadingError::NoSection("Commandstats"))?;
        Ok(Self {
            cpu: parse_redis_cpu(&cpu).map_err(ReadingError::CpuReport)?,
            commands: CommandStats::parse(&commands).map_err(ReadingError::Commands)?,
        })
    }

    /// What the Backend used and ran after `earlier` was read.
    pub fn since(&self, earlier: &Self) -> Result<Delta, ReadingError> {
        let ran = self
            .commands
            .since(&earlier.commands)
            .map_err(ReadingError::Commands)?;
        let (calls, usec) = ran.iter().fold((0, 0), |(calls, usec), (_name, stat)| {
            (calls + stat.calls, usec + stat.usec)
        });
        let figures = ran.script_figures();
        Ok(Delta {
            cpu: self.cpu.since(earlier.cpu).map_err(ReadingError::Cpu)?,
            calls,
            usec,
            scripts: figures.scripts,
            commands: figures.commands,
            script_usec: figures.script_usec,
        })
    }
}

impl Delta {
    /// The CPU the Backend used, the commands and the scripts it ran and the time they took, for each of `calls` calls
    /// of the window `over`: the whole server's, whatever else ran in the window besides the calls, such as the nodes'
    /// background loops, divided by the calls.
    ///
    /// # Errors
    ///
    /// A window of no calls.
    pub fn per_call_line(&self, over: &str, calls: u64) -> Result<String, PerCallError> {
        Ok(format!(
            "valkey per call over {over} (server-wide, the nodes' background loops included): {} us engine CPU, {} commands, {} scripts, {} us of script time ({calls} calls)",
            tenths(self.cpu.total(), calls)?,
            tenths(self.commands, calls)?,
            tenths(self.scripts, calls)?,
            tenths(self.script_usec, calls)?,
        ))
    }

    pub fn line(&self, over: &str) -> String {
        format!(
            "valkey over {over}: CPU {} ms user, {} ms system; {} commands in {} us",
            self.cpu.user / 1_000,
            self.cpu.system / 1_000,
            self.calls,
            self.usec
        )
    }
}

#[cfg(test)]
#[path = "valkey_reading_test.rs"]
mod valkey_reading_test;
